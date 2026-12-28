use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1RenderTarget, D2D1_BITMAP_PROPERTIES,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_PREVIEW_BMP_READY: u32 = WM_APP + 23;

/// Decoded premultiplied BGRA bitmap ready for fast GPU upload on the UI thread.
pub struct DecodedBgra {
    pub key: String,
    pub bgra: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Bounded in-memory LRU cache of Direct2D GPU bitmaps for list thumbnails and preview images.
/// Keeps GPU & working-set memory tightly capped even across hundreds of image entries.
pub struct D2dBitmapLru {
    max_entries: usize,
    map: HashMap<String, (ID2D1Bitmap, u32, u32)>,
    order: VecDeque<String>,
}

impl D2dBitmapLru {
    pub fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }

    pub fn get_cached(&mut self, key: &str) -> Option<(&ID2D1Bitmap, u32, u32)> {
        if self.map.contains_key(key) {
            self.touch(key);
            self.map.get(key).map(|(b, w, h)| (b, *w, *h))
        } else {
            None
        }
    }

    pub fn insert_decoded(&mut self, rt: &ID2D1RenderTarget, decoded: DecodedBgra) {
        if let Some(bmp) = upload_bgra_to_d2d(rt, &decoded.bgra, decoded.width, decoded.height) {
            self.insert(decoded.key, bmp, decoded.width, decoded.height);
        }
    }

    /// Decodes PNG bytes into a premultiplied BGRA Direct2D bitmap and caches it (used for tiny thumbnails).
    pub fn get_or_load(
        &mut self,
        rt: &ID2D1RenderTarget,
        key: &str,
        png_loader: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Option<(&ID2D1Bitmap, u32, u32)> {
        if self.map.contains_key(key) {
            self.touch(key);
            return self.map.get(key).map(|(b, w, h)| (b, *w, *h));
        }

        let png = png_loader()?;
        let (bgra, w, h) = decode_png_to_bgra(&png)?;
        let bmp = upload_bgra_to_d2d(rt, &bgra, w, h)?;
        self.insert(key.to_string(), bmp, w, h);
        self.map.get(key).map(|(b, w, h)| (b, *w, *h))
    }

    fn insert(&mut self, key: String, bmp: ID2D1Bitmap, w: u32, h: u32) {
        if self.map.contains_key(&key) {
            self.map.insert(key.clone(), (bmp, w, h));
            self.touch(&key);
            return;
        }
        if self.map.len() >= self.max_entries {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            }
        }
        self.order.push_back(key.clone());
        self.map.insert(key, (bmp, w, h));
    }

    fn touch(&mut self, key: &str) {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            if let Some(k) = self.order.remove(pos) {
                self.order.push_back(k);
            }
        }
    }
}

/// Off-thread full-resolution PNG decoder so hovering over 2K/4K screenshots never stalls the UI thread.
pub struct AsyncBitmapDecoder {
    tx: Sender<(String, Vec<u8>)>,
    rx: Receiver<DecodedBgra>,
    in_flight: HashSet<String>,
}

impl AsyncBitmapDecoder {
    pub fn start(hwnd: HWND) -> std::io::Result<Self> {
        let (tx, jobs) = mpsc::channel::<(String, Vec<u8>)>();
        let (res_tx, rx) = mpsc::channel::<DecodedBgra>();
        let target = hwnd.0 as isize;

        thread::Builder::new()
            .name("clipisland-img-decode".into())
            .spawn(move || {
                let hwnd = HWND(target as *mut _);
                while let Ok((key, png)) = jobs.recv() {
                    if let Some((bgra, width, height)) = decode_png_to_bgra(&png) {
                        if res_tx
                            .send(DecodedBgra {
                                key,
                                bgra,
                                width,
                                height,
                            })
                            .is_err()
                        {
                            break;
                        }
                        unsafe {
                            if PostMessageW(hwnd, WM_PREVIEW_BMP_READY, WPARAM(0), LPARAM(0))
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
            })?;

        Ok(Self {
            tx,
            rx,
            in_flight: HashSet::new(),
        })
    }

    pub fn request(&mut self, key: &str, png_loader: impl FnOnce() -> Option<Vec<u8>>) {
        if self.in_flight.contains(key) {
            return;
        }
        if let Some(png) = png_loader() {
            self.in_flight.insert(key.to_string());
            let _ = self.tx.send((key.to_string(), png));
        }
    }

    pub fn drain_ready(&mut self) -> Vec<DecodedBgra> {
        let mut out = Vec::new();
        while let Ok(decoded) = self.rx.try_recv() {
            self.in_flight.remove(&decoded.key);
            out.push(decoded);
        }
        out
    }

    pub fn clear_in_flight(&mut self) {
        self.in_flight.clear();
    }
}

fn decode_png_to_bgra(png_bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory(png_bytes).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }

    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    for px in img.pixels() {
        let a = px[3] as u16;
        let b = ((px[2] as u16 * a) / 255) as u8;
        let g = ((px[1] as u16 * a) / 255) as u8;
        let r = ((px[0] as u16 * a) / 255) as u8;
        bgra.push(b);
        bgra.push(g);
        bgra.push(r);
        bgra.push(px[3]);
    }
    Some((bgra, w, h))
}

fn upload_bgra_to_d2d(
    rt: &ID2D1RenderTarget,
    bgra: &[u8],
    w: u32,
    h: u32,
) -> Option<ID2D1Bitmap> {
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };

    unsafe {
        rt.CreateBitmap(
            D2D_SIZE_U {
                width: w,
                height: h,
            },
            Some(bgra.as_ptr() as *const _),
            w * 4,
            &props,
        )
        .ok()
    }
}
