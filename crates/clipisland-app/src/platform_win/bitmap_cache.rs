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
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub use crate::platform_win::messages::WM_PREVIEW_BMP_READY;

/// Decoded premultiplied BGRA bitmap ready for fast GPU upload on the UI thread.
pub struct DecodedBgra {
    pub key: String,
    pub bgra: Vec<u8>,
    /// Actual pixel size of `bgra` (may be downscaled for very large images).
    pub width: u32,
    pub height: u32,
    /// Original image size, reported to layout/labels so zoom & fit math is unchanged.
    pub logical_width: u32,
    pub logical_height: u32,
}

/// Preview decode pixel budget (= 3840x2160). Larger images (5K/8K, multi-monitor screenshots,
/// 12MP+ photos) are downscaled on the decode thread so each cached preview bitmap stays
/// <= ~32 MB instead of 60-130 MB.
const PREVIEW_MAX_PIXELS: u64 = 3840 * 2160;
const PREVIEW_MAX_SIDE: u32 = 4096;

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
            let lw = if decoded.logical_width > 0 { decoded.logical_width } else { decoded.width };
            let lh = if decoded.logical_height > 0 { decoded.logical_height } else { decoded.height };
            self.insert(decoded.key, bmp, lw, lh);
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
        let (bgra, w, h, _, _) = decode_png_to_bgra(&png, None)?;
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
                    let limit = Some((PREVIEW_MAX_PIXELS, PREVIEW_MAX_SIDE));
                    if let Some((bgra, width, height, logical_width, logical_height)) =
                        decode_png_to_bgra(&png, limit)
                    {
                        drop(png);
                        if res_tx
                            .send(DecodedBgra {
                                key,
                                bgra,
                                width,
                                height,
                                logical_width,
                                logical_height,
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

/// Target size fitting `(w, h)` within a pixel budget and max side, preserving aspect ratio.
fn fit_within_budget(w: u32, h: u32, max_pixels: u64, max_side: u32) -> (u32, u32) {
    let mut scale = 1.0f64;
    let px = w as u64 * h as u64;
    if px > max_pixels {
        scale = scale.min((max_pixels as f64 / px as f64).sqrt());
    }
    let longest = w.max(h);
    if longest > max_side {
        scale = scale.min(max_side as f64 / longest as f64);
    }
    if scale >= 1.0 {
        return (w, h);
    }
    (
        ((w as f64 * scale).floor() as u32).max(1),
        ((h as f64 * scale).floor() as u32).max(1),
    )
}

/// Decodes to premultiplied BGRA, optionally downscaling to `(max_pixels, max_side)`.
/// Returns `(bgra, width, height, original_width, original_height)`.
/// Converts in place (no second full-size buffer) to halve peak memory on big images.
fn decode_png_to_bgra(
    png_bytes: &[u8],
    limit: Option<(u64, u32)>,
) -> Option<(Vec<u8>, u32, u32, u32, u32)> {
    let mut img = image::load_from_memory(png_bytes).ok()?;
    let (ow, oh) = (img.width(), img.height());
    if ow == 0 || oh == 0 {
        return None;
    }
    if let Some((max_pixels, max_side)) = limit {
        let (tw, th) = fit_within_budget(ow, oh, max_pixels, max_side);
        if (tw, th) != (ow, oh) {
            img = img.thumbnail_exact(tw, th);
        }
    }
    let rgba = img.into_rgba8();
    let (w, h) = rgba.dimensions();
    let mut buf = rgba.into_raw();
    for px in buf.chunks_exact_mut(4) {
        let (r, g, b, a) = (px[0], px[1], px[2], px[3]);
        if a == 255 {
            px[0] = b;
            px[2] = r;
        } else {
            let a16 = a as u16;
            px[0] = ((b as u16 * a16) / 255) as u8;
            px[1] = ((g as u16 * a16) / 255) as u8;
            px[2] = ((r as u16 * a16) / 255) as u8;
        }
    }
    Some((buf, w, h, ow, oh))
}

#[cfg(test)]
mod tests {
    use super::fit_within_budget;

    #[test]
    fn preview_budget_keeps_4k_and_scales_larger() {
        assert_eq!(fit_within_budget(3840, 2160, 3840 * 2160, 4096), (3840, 2160));
        assert_eq!(fit_within_budget(800, 600, 3840 * 2160, 4096), (800, 600));
        let (w, h) = fit_within_budget(7680, 2160, 3840 * 2160, 4096);
        assert!(w <= 4096 && (w as u64 * h as u64) <= 3840 * 2160);
        assert!(((w as f64 / h as f64) - 7680.0 / 2160.0).abs() < 0.01);
        let (w, h) = fit_within_budget(4032, 3024, 3840 * 2160, 4096);
        assert!((w as u64 * h as u64) <= 3840 * 2160 && w > 3000);
    }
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
