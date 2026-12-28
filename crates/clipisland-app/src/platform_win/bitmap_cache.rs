use std::collections::{HashMap, VecDeque};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1RenderTarget, D2D1_BITMAP_PROPERTIES,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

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

    /// Decodes PNG bytes into a premultiplied BGRA Direct2D bitmap and caches it.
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
        let (bmp, w, h) = decode_png_to_d2d_bitmap(rt, &png)?;
        self.insert(key.to_string(), bmp, w, h);
        self.map.get(key).map(|(b, w, h)| (b, *w, *h))
    }

    fn insert(&mut self, key: String, bmp: ID2D1Bitmap, w: u32, h: u32) {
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

fn decode_png_to_d2d_bitmap(
    rt: &ID2D1RenderTarget,
    png_bytes: &[u8],
) -> Option<(ID2D1Bitmap, u32, u32)> {
    let img = image::load_from_memory(png_bytes).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }

    // Convert RGBA -> premultiplied BGRA required by D2D1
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

    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };

    unsafe {
        let bmp = rt
            .CreateBitmap(
                D2D_SIZE_U { width: w, height: h },
                Some(bgra.as_ptr() as *const _),
                w * 4,
                &props,
            )
            .ok()?;
        Some((bmp, w, h))
    }
}
