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

/// Per-pixel alpha layered rendering surface (`WS_EX_LAYERED` + `UpdateLayeredWindow` +
/// Direct2D `ID2D1DCRenderTarget`).
///
/// Owns a top-down 32-bit premultiplied BGRA DIB section so we can paint mathematically
/// smooth analytic Gaussian drop shadows (zero stepped rings!) directly into the DIB
/// before Direct2D composites the crisp anti-aliased Dynamic Island surface on top.
pub struct LayeredD2dSurface {
    dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u8,
    pub rt: ID2D1DCRenderTarget,
    width: i32,
    height: i32,
    dpi_scale: f32,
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
        let w = width.max(1);
        let h = height.max(1);
        let (bitmap, old_obj, bits) = unsafe { alloc_dib(dc, w, h) };
        let mut s = Self {
            dc,
            bitmap,
            old_obj,
            bits,
            rt,
            width: w,
            height: h,
            dpi_scale: 1.0,
        };
        s.bind(1.0)?;
        Ok(s)
    }

    pub fn ensure_size(&mut self, width: i32, height: i32, dpi_scale: f32) -> windows::core::Result<()> {
        let w = width.max(1);
        let h = height.max(1);
        if w != self.width || h != self.height {
            unsafe {
                SelectObject(self.dc, self.old_obj);
                let _ = DeleteObject(self.bitmap);
                let (bmp, old, bits) = alloc_dib(self.dc, w, h);
                self.bitmap = bmp;
                self.old_obj = old;
                self.bits = bits;
                self.width = w;
                self.height = h;
            }
        }
        self.dpi_scale = dpi_scale.max(0.5);
        self.bind(self.dpi_scale)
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
        Ok(())
    }

    /// Zero-fills the entire premultiplied BGRA surface to transparent black `(0,0,0,0)`.
    /// Call before `paint_gaussian_shadow` and `rt.BeginDraw()` (then skip `rt.Clear()`).
    pub fn clear_transparent(&mut self) {
        if self.bits.is_null() {
            return;
        }
        let byte_len = (self.width as usize) * (self.height as usize) * 4;
        unsafe {
            std::ptr::write_bytes(self.bits, 0, byte_len);
        }
    }

    /// Paints a true C-infinity smooth macOS-grade Gaussian drop shadow (ambient + subtle contact)
    /// directly into the premultiplied BGRA DIB using an exact rounded-rectangle SDF + `erfc`
    /// analytical Gaussian falloff with 4x4 Bayer dithering. Zero concentric rings, zero banding.
    pub fn paint_gaussian_shadow(
        &mut self,
        x_dip: f32,
        y_dip: f32,
        w_dip: f32,
        h_dip: f32,
        radius_dip: f32,
        offset_y_dip: f32,
        sigma_dip: f32,
        max_alpha: f32,
    ) {
        if self.bits.is_null() || max_alpha <= 0.002 || sigma_dip <= 0.25 {
            return;
        }
        let s = self.dpi_scale;
        let x = x_dip * s;
        let y = y_dip * s;
        let w = w_dip * s;
        let h = h_dip * s;
        let r = (radius_dip * s).min(w * 0.5).min(h * 0.5);

        // Two natural macOS shadow components combined in one pass:
        // 1. Soft wide ambient shadow (offset_y_dip, sigma_dip)
        // 2. Subtle tight contact shadow right under the rim (offset_y * 0.25, sigma * 0.35)
        let amb_dy = offset_y_dip * s;
        let amb_sig = (sigma_dip * s).max(1.0);
        let amb_inv_s2 = 1.0 / (amb_sig * std::f32::consts::SQRT_2);
        let amb_alpha = max_alpha * 0.72;

        let con_dy = (offset_y_dip * 0.28) * s;
        let con_sig = (sigma_dip * 0.34 * s).max(0.8);
        let con_inv_s2 = 1.0 / (con_sig * std::f32::consts::SQRT_2);
        let con_alpha = max_alpha * 0.34;

        let margin = (amb_sig * 3.1).ceil();
        let min_x = ((x - margin).floor() as i32).clamp(0, self.width);
        let max_x = ((x + w + margin).ceil() as i32).clamp(0, self.width);
        let min_y = ((y + amb_dy.min(0.0) - margin).floor() as i32).clamp(0, self.height);
        let max_y = ((y + h + amb_dy.max(0.0) + margin).ceil() as i32).clamp(0, self.height);

        let cx = x + w * 0.5;
        let amb_cy = y + h * 0.5 + amb_dy;
        let con_cy = y + h * 0.5 + con_dy;
        let bx = (w * 0.5 - r).max(0.0);
        let by = (h * 0.5 - r).max(0.0);

        const BAYER4: [[f32; 4]; 4] = [
            [-0.46875, 0.03125, -0.34375, 0.15625],
            [0.28125, -0.21875, 0.40625, -0.09375],
            [-0.28125, 0.21875, -0.40625, 0.09375],
            [0.46875, -0.03125, 0.34375, -0.15625],
        ];

        let stride = self.width as usize;
        let total_bytes = stride * (self.height as usize) * 4;
        let buf = unsafe { std::slice::from_raw_parts_mut(self.bits, total_bytes) };

        for py in min_y..max_y {
            let py_f = py as f32 + 0.5;
            let qy_amb = (py_f - amb_cy).abs() - by;
            let qy_con = (py_f - con_cy).abs() - by;
            let bayer_row = &BAYER4[(py & 3) as usize];
            let row_off = (py as usize) * stride * 4;

            for px in min_x..max_x {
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

                // Porter-Duff over of ambient + contact black shadow layers
                let a_new = a_amb + a_con * (1.0 - a_amb);
                if a_new <= 0.0005 {
                    continue;
                }

                let idx = row_off + (px as usize) * 4;
                let old_a = buf[idx + 3] as f32 * (1.0 / 255.0);
                let out_a = (a_new + old_a * (1.0 - a_new)).clamp(0.0, 1.0);
                let q = (out_a * 255.0 + bayer_row[(px & 3) as usize]).round().clamp(0.0, 255.0) as u8;
                // Premultiplied black shadow: B=0, G=0, R=0, A=q
                buf[idx] = 0;
                buf[idx + 1] = 0;
                buf[idx + 2] = 0;
                buf[idx + 3] = q;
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
