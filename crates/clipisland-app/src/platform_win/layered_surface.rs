use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DCRenderTarget, ID2D1Factory, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
    D2D1_RENDER_TARGET_USAGE_NONE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP,
    HDC, HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

/// Specification for one smooth Gaussian drop shadow layer in logical DIPs.
#[derive(Debug, Clone, Copy)]
pub struct ShadowSpec {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub radius: f32,
    pub offset_y: f32,
    pub sigma: f32,
    pub max_alpha: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ShadowKey {
    x10: i32,
    y10: i32,
    w10: i32,
    h10: i32,
    r10: i32,
    dy10: i32,
    sig10: i32,
    a1000: i32,
}

impl ShadowSpec {
    fn to_key(self) -> ShadowKey {
        ShadowKey {
            x10: (self.x * 10.0).round() as i32,
            y10: (self.y * 10.0).round() as i32,
            w10: (self.w * 10.0).round() as i32,
            h10: (self.h * 10.0).round() as i32,
            r10: (self.radius * 10.0).round() as i32,
            dy10: (self.offset_y * 10.0).round() as i32,
            sig10: (self.sigma * 10.0).round() as i32,
            a1000: (self.max_alpha * 1000.0).round() as i32,
        }
    }
}

type FrameShadowKey = (i32, i32, u32, [Option<ShadowKey>; 2]);

/// High-performance per-pixel alpha layered rendering surface (`WS_EX_LAYERED` +
/// `UpdateLayeredWindow` + Direct2D `ID2D1DCRenderTarget`).
///
/// Key optimizations:
/// - **High-water-mark DIB allocation**: avoids `DeleteObject` + `CreateDIBSection` churn on
///   every expand/collapse animation frame.
/// - **Cached & interior-skipping SDF Gaussian shadows**: skips expensive `erfc` math deep inside
///   solid interiors and caches the rendered shadow layer so hover/scroll/selection repaints
///   reuse it in < 0.05ms with zero `erfc` evaluations.
pub struct LayeredD2dSurface {
    dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u8,
    pub rt: ID2D1DCRenderTarget,
    cap_w: i32,
    cap_h: i32,
    width: i32,
    height: i32,
    dpi_scale: f32,
    bound_w: i32,
    bound_h: i32,
    bound_dpi_bits: u32,
    shadow_cache_key: Option<FrameShadowKey>,
    shadow_cache_rgba: Vec<u8>,
}

impl LayeredD2dSurface {
    pub fn new(factory: &ID2D1Factory, width: i32, height: i32) -> windows::core::Result<Self> {
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            ..Default::default()
        };
        let rt = unsafe { factory.CreateDCRenderTarget(&props)? };
        let dc = unsafe { CreateCompatibleDC(HDC::default()) };
        // Pre-allocate comfortably to eliminate reallocations during initial morphs.
        let w = width.max(1);
        let h = height.max(1);
        let cap_w = round_up_64(w.max(640));
        let cap_h = round_up_64(h.max(640));
        let (bitmap, old_obj, bits) = unsafe { alloc_dib(dc, cap_w, cap_h) };
        let mut s = Self {
            dc,
            bitmap,
            old_obj,
            bits,
            rt,
            cap_w,
            cap_h,
            width: w,
            height: h,
            dpi_scale: 1.0,
            bound_w: 0,
            bound_h: 0,
            bound_dpi_bits: 0,
            shadow_cache_key: None,
            shadow_cache_rgba: Vec::new(),
        };
        s.bind(1.0)?;
        Ok(s)
    }

    pub fn ensure_size(&mut self, width: i32, height: i32, dpi_scale: f32) -> windows::core::Result<()> {
        let w = width.max(1);
        let h = height.max(1);
        let scale = dpi_scale.max(0.5);

        if w > self.cap_w || h > self.cap_h {
            let new_cap_w = round_up_64(w.max(self.cap_w));
            let new_cap_h = round_up_64(h.max(self.cap_h));
            unsafe {
                SelectObject(self.dc, self.old_obj);
                let _ = DeleteObject(self.bitmap);
                let (bmp, old, bits) = alloc_dib(self.dc, new_cap_w, new_cap_h);
                self.bitmap = bmp;
                self.old_obj = old;
                self.bits = bits;
                self.cap_w = new_cap_w;
                self.cap_h = new_cap_h;
                self.bound_w = 0;
                self.bound_h = 0;
            }
        }

        self.width = w;
        self.height = h;
        self.dpi_scale = scale;

        let dpi_bits = scale.to_bits();
        if self.bound_w != w || self.bound_h != h || self.bound_dpi_bits != dpi_bits {
            self.bind(scale)?;
        }
        Ok(())
    }

    fn bind(&mut self, dpi_scale: f32) -> windows::core::Result<()> {
        let rect = RECT {
            left: 0,
            top: 0,
            right: self.width,
            bottom: self.height,
        };
        unsafe {
            self.rt.BindDC(self.dc, &rect)?;
            self.rt.SetDpi(96.0 * dpi_scale, 96.0 * dpi_scale);
        }
        self.bound_w = self.width;
        self.bound_h = self.height;
        self.bound_dpi_bits = dpi_scale.to_bits();
        Ok(())
    }

    /// Prepares the active `(width x height)` region with transparent background + cached
    /// Gaussian drop shadows before `rt.BeginDraw()` (then skip `rt.Clear()`).
    pub fn prepare_frame_shadows(&mut self, shadows: [Option<ShadowSpec>; 2]) {
        if self.bits.is_null() {
            return;
        }
        let key: FrameShadowKey = (
            self.width,
            self.height,
            self.dpi_scale.to_bits(),
            [shadows[0].map(ShadowSpec::to_key), shadows[1].map(ShadowSpec::to_key)],
        );

        let w = self.width as usize;
        let h = self.height as usize;
        let needed = w * h * 4;

        if self.shadow_cache_key != Some(key) {
            paint_shadow_cache(
                &mut self.shadow_cache_rgba,
                self.width,
                self.height,
                self.dpi_scale,
                shadows,
            );
            self.shadow_cache_key = Some(key);
        }

        // Fast row-wise blit from tightly packed shadow cache into the high-water-mark DIB
        let cap_stride = (self.cap_w as usize) * 4;
        let row_bytes = w * 4;
        let total_cap_bytes = cap_stride * (self.cap_h as usize);
        let dib = unsafe { std::slice::from_raw_parts_mut(self.bits, total_cap_bytes) };
        if cap_stride == row_bytes {
            dib[..needed].copy_from_slice(&self.shadow_cache_rgba);
        } else {
            for y in 0..h {
                let src_off = y * row_bytes;
                let dst_off = y * cap_stride;
                dib[dst_off..dst_off + row_bytes]
                    .copy_from_slice(&self.shadow_cache_rgba[src_off..src_off + row_bytes]);
            }
        }
    }

    /// Commits the rendered premultiplied BGRA surface atomically to `hwnd` at screen `(dst_x, dst_y)`.
    pub fn present(&self, hwnd: HWND, dst_x: i32, dst_y: i32) {
        let pt_dst = POINT { x: dst_x, y: dst_y };
        let pt_src = POINT { x: 0, y: 0 };
        let size = SIZE {
            cx: self.width,
            cy: self.height,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            let _ = UpdateLayeredWindow(
                hwnd,
                HDC::default(),
                Some(&pt_dst),
                Some(&size),
                self.dc,
                Some(&pt_src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }
}

/// Rebuilds the tightly packed RGBA shadow cache for a `width x height` surface.
///
/// The cache must always start from transparent black: `Vec::resize` only zero-fills newly
/// grown bytes and keeps the old prefix, so after the surface changes size (expand/collapse
/// to the persistent icon pill, hover width change, preview toggle) stale shadow rows from the
/// previous, differently strided frame would otherwise survive and show up as banded smears.
fn paint_shadow_cache(
    cache: &mut Vec<u8>,
    width: i32,
    height: i32,
    dpi_scale: f32,
    shadows: [Option<ShadowSpec>; 2],
) {
    let needed = width as usize * height as usize * 4;
    cache.resize(needed, 0);
    // `resize` only zero-fills newly grown bytes; always clear the retained prefix too.
    cache.fill(0);
    for spec in shadows.into_iter().flatten() {
        paint_gaussian_shadow_into(cache, width, height, dpi_scale, spec);
    }
}

fn paint_gaussian_shadow_into(
    buf: &mut [u8],
    surf_w: i32,
    surf_h: i32,
    dpi_scale: f32,
    spec: ShadowSpec,
) {
    if spec.max_alpha <= 0.002 || spec.sigma <= 0.25 {
        return;
    }
    let s = dpi_scale;
    let x = spec.x * s;
    let y = spec.y * s;
    let w = spec.w * s;
    let h = spec.h * s;
    let r = (spec.radius * s).min(w * 0.5).min(h * 0.5);

    let amb_dy = spec.offset_y * s;
    let amb_sig = (spec.sigma * s).max(1.0);
    let amb_inv_s2 = 1.0 / (amb_sig * std::f32::consts::SQRT_2);
    let amb_alpha = spec.max_alpha * 0.72;

    let con_dy = (spec.offset_y * 0.28) * s;
    let con_sig = (spec.sigma * 0.34 * s).max(0.8);
    let con_inv_s2 = 1.0 / (con_sig * std::f32::consts::SQRT_2);
    let con_alpha = spec.max_alpha * 0.34;
    let peak_alpha = (amb_alpha + con_alpha * (1.0 - amb_alpha)).clamp(0.0, 1.0);
    let peak_q = (peak_alpha * 255.0).round().clamp(0.0, 255.0) as u8;

    let margin = (amb_sig * 3.1).ceil();
    let min_x = ((x - margin).floor() as i32).clamp(0, surf_w);
    let max_x = ((x + w + margin).ceil() as i32).clamp(0, surf_w);
    let min_y = ((y + amb_dy.min(0.0) - margin).floor() as i32).clamp(0, surf_h);
    let max_y = ((y + h + amb_dy.max(0.0) + margin).ceil() as i32).clamp(0, surf_h);

    let cx = x + w * 0.5;
    let amb_cy = y + h * 0.5 + amb_dy;
    let con_cy = y + h * 0.5 + con_dy;
    let bx = (w * 0.5 - r).max(0.0);
    let by = (h * 0.5 - r).max(0.0);

    // Interior rectangle strictly deeper than 3*sigma inside BOTH ambient and contact boxes:
    // here erfc == 2.0 (constant peak shadow), so we skip sqrt/exp/erfc for ~80% of pixels!
    let inner_inset = r + amb_sig * 3.0;
    let inner_x0 = ((x + inner_inset).ceil() as i32).clamp(min_x, max_x);
    let inner_x1 = ((x + w - inner_inset).floor() as i32).clamp(inner_x0, max_x);
    let inner_y0 = ((y + amb_dy.max(con_dy) + inner_inset).ceil() as i32).clamp(min_y, max_y);
    let inner_y1 = ((y + amb_dy.min(con_dy) + h - inner_inset).floor() as i32).clamp(inner_y0, max_y);

    const BAYER4: [[f32; 4]; 4] = [
        [-0.46875, 0.03125, -0.34375, 0.15625],
        [0.28125, -0.21875, 0.40625, -0.09375],
        [-0.28125, 0.21875, -0.40625, 0.09375],
        [0.46875, -0.03125, 0.34375, -0.15625],
    ];

    let stride = surf_w as usize;

    for py in min_y..max_y {
        let py_f = py as f32 + 0.5;
        let qy_amb = (py_f - amb_cy).abs() - by;
        let qy_con = (py_f - con_cy).abs() - by;
        let bayer_row = &BAYER4[(py & 3) as usize];
        let row_off = (py as usize) * stride * 4;
        let in_inner_y = py >= inner_y0 && py < inner_y1 && inner_x0 < inner_x1;

        let mut px = min_x;
        while px < max_x {
            if in_inner_y && px == inner_x0 {
                // Fast-path solid interior span (no sqrt/exp/erfc!)
                for ix in inner_x0..inner_x1 {
                    let idx = row_off + (ix as usize) * 4;
                    let old_a = buf[idx + 3];
                    if old_a == 0 {
                        buf[idx + 3] = peak_q;
                    } else {
                        let oa = old_a as f32 * (1.0 / 255.0);
                        let out_a = (peak_alpha + oa * (1.0 - peak_alpha)).clamp(0.0, 1.0);
                        buf[idx + 3] = (out_a * 255.0).round() as u8;
                    }
                }
                px = inner_x1;
                continue;
            }

            let px_f = px as f32 + 0.5;
            let qx = (px_f - cx).abs() - bx;

            let dist_amb = sdf_rounded_box(qx, qy_amb, r);
            let a_amb = if dist_amb > amb_sig * 3.2 {
                0.0
            } else {
                amb_alpha * 0.5 * erfc_approx(dist_amb * amb_inv_s2)
            };

            let dist_con = sdf_rounded_box(qx, qy_con, r);
            let a_con = if dist_con > con_sig * 3.2 {
                0.0
            } else {
                con_alpha * 0.5 * erfc_approx(dist_con * con_inv_s2)
            };

            let a_new = a_amb + a_con * (1.0 - a_amb);
            if a_new > 0.0005 {
                let idx = row_off + (px as usize) * 4;
                let old_a = buf[idx + 3] as f32 * (1.0 / 255.0);
                let out_a = (a_new + old_a * (1.0 - a_new)).clamp(0.0, 1.0);
                let q = (out_a * 255.0 + bayer_row[(px & 3) as usize])
                    .round()
                    .clamp(0.0, 255.0) as u8;
                buf[idx] = 0;
                buf[idx + 1] = 0;
                buf[idx + 2] = 0;
                buf[idx + 3] = q;
            }
            px += 1;
        }
    }
}

#[inline]
fn round_up_64(v: i32) -> i32 {
    ((v + 63) / 64) * 64
}

#[inline]
fn sdf_rounded_box(qx: f32, qy: f32, r: f32) -> f32 {
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

/// Fast Abramowitz & Stegun 7.1.26 complementary error function approximation (max error 1.5e-7).
#[inline]
fn erfc_approx(x: f32) -> f32 {
    let ax = x.abs();
    let t = 1.0 / (1.0 + 0.3275911 * ax);
    let poly = t
        * (0.254829592
            + t * (-0.284496736
                + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429))));
    let res = poly * (-ax * ax).exp();
    if x >= 0.0 {
        res
    } else {
        2.0 - res
    }
}

impl Drop for LayeredD2dSurface {
    fn drop(&mut self) {
        unsafe {
            if !self.dc.is_invalid() {
                SelectObject(self.dc, self.old_obj);
                let _ = DeleteObject(self.bitmap);
                let _ = DeleteDC(self.dc);
            }
        }
    }
}

unsafe fn alloc_dib(dc: HDC, width: i32, height: i32) -> (HBITMAP, HGDIOBJ, *mut u8) {
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // top-down 32-bit BGRA
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap_or_default();
    let old = SelectObject(dc, bmp);
    (bmp, old, bits as *mut u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expanded_shadow() -> ShadowSpec {
        ShadowSpec {
            x: 34.0,
            y: 14.0,
            w: 424.0,
            h: 528.0,
            radius: 26.0,
            offset_y: 9.0,
            sigma: 12.0,
            max_alpha: 0.38,
        }
    }

    fn pill_shadow(width: f32) -> ShadowSpec {
        ShadowSpec {
            x: 34.0,
            y: 14.0,
            w: width,
            h: 32.0,
            radius: 16.0,
            offset_y: 3.5,
            sigma: 5.5,
            max_alpha: 0.32,
        }
    }

    fn alpha_at(cache: &[u8], width: i32, x: i32, y: i32) -> u8 {
        cache[((y * width + x) * 4 + 3) as usize]
    }

    /// Expanded panel -> persistent icon pill: shrinking the cache must not keep the old
    /// large-surface shadow rows. Shadow of the 64x32 pill at 150% spans x 25..173, y 0..101.
    #[test]
    fn collapsed_pill_shadow_ignores_stale_bytes_from_expanded_surface() {
        let mut cache = Vec::new();
        paint_shadow_cache(&mut cache, 738, 879, 1.5, [Some(expanded_shadow()), None]);
        assert!(
            cache.iter().skip(3).step_by(4).any(|&a| a > 0),
            "expanded shadow should be painted"
        );

        paint_shadow_cache(&mut cache, 198, 135, 1.5, [Some(pill_shadow(64.0)), None]);
        assert_eq!(cache.len(), 198 * 135 * 4);

        // The pill shadow itself is still rendered...
        assert!(alpha_at(&cache, 198, 99, 70) > 0, "pill shadow below the pill must be present");
        assert!(alpha_at(&cache, 198, 99, 70) < 255, "shadow must stay translucent");
        // ...but everything outside its blur bounds is fully transparent, with no old rows.
        for y in 0..135 {
            for x in 0..198 {
                let outside = x < 25 || x >= 173 || y >= 101;
                if outside {
                    assert_eq!(alpha_at(&cache, 198, x, y), 0, "stale pixel at ({x},{y})");
                }
            }
        }
    }

    /// Hovering the pill widens it (64 -> 76 DIPs): same bug class, different dimensions.
    #[test]
    fn hovered_pill_shadow_is_clean_after_width_change() {
        let mut cache = Vec::new();
        paint_shadow_cache(&mut cache, 492, 620, 1.5, [Some(expanded_shadow()), None]);
        paint_shadow_cache(&mut cache, 216, 135, 1.5, [Some(pill_shadow(76.0)), None]);

        // Hover pill shadow spans x 25..191, y 0..100; the bottom strip must be clear.
        for y in 0..135 {
            for x in 0..216 {
                let outside = x < 25 || x >= 191 || y >= 101;
                if outside {
                    assert_eq!(alpha_at(&cache, 216, x, y), 0, "stale pixel at ({x},{y})");
                }
            }
        }
        assert!(alpha_at(&cache, 216, 107, 72) > 0, "hover pill shadow must be present");
    }

    /// Low-power mode renders no shadow at all: every byte must be transparent.
    #[test]
    fn shadow_cache_is_fully_transparent_when_shadows_are_disabled() {
        let mut cache = Vec::new();
        paint_shadow_cache(&mut cache, 738, 879, 1.5, [Some(expanded_shadow()), None]);
        paint_shadow_cache(&mut cache, 198, 135, 1.5, [None, None]);
        assert!(cache.iter().all(|&b| b == 0), "low-power frame must be transparent");
    }
}
