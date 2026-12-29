use std::sync::OnceLock;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1DCRenderTarget, ID2D1Factory, ID2D1Layer, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_COMBINE_MODE_EXCLUDE,
    D2D1_LAYER_OPTIONS_NONE, D2D1_LAYER_PARAMETERS, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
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
    /// When true (translucent panel background), cuts out the panel interior from the shadow
    /// so dark shadow pixels never muddy a semi-transparent white or tinted surface.
    pub cutout_interior: bool,
    pub contact: bool,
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
    cutout: bool,
    contact: bool,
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
            cutout: self.cutout_interior,
            contact: self.contact,
        }
    }
}

type FrameShadowKey = (i32, i32, u32, [Option<ShadowKey>; 2]);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NineSliceKey {
    dpi_bits: u32,
    r_q: i32,
    dy_q: i32,
    sig_q: i32,
    cutout: bool,
    contact: bool,
}

struct NineSliceShadowEntry {
    key: NineSliceKey,
    bitmap: ID2D1Bitmap,
    pad_x: f32,
    pad_top: f32,
    pad_bot: f32,
    corner_x: f32,
    corner_y: f32,
    ref_box_w: f32,
    ref_box_h: f32,
}

/// Computes source `[sx; 4], [sy; 4]` and destination `[dx; 4], [dy; 4]` 9-slice split points
/// plus `(kx, ky)` scale factors for a target box `(x, y, w, h)`.
#[allow(clippy::too_many_arguments)]
fn compute_nine_slice_splits(
    pad_x: f32,
    pad_top: f32,
    pad_bot: f32,
    corner_x: f32,
    corner_y: f32,
    ref_box_w: f32,
    ref_box_h: f32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) -> ([f32; 4], [f32; 4], [f32; 4], [f32; 4], f32, f32) {
    let atlas_w = pad_x * 2.0 + ref_box_w;
    let atlas_h = pad_top + ref_box_h + pad_bot;
    let sx = [
        0.0,
        pad_x + corner_x,
        pad_x + ref_box_w - corner_x,
        atlas_w,
    ];
    let sy = [
        0.0,
        pad_top + corner_y,
        pad_top + ref_box_h - corner_y,
        atlas_h,
    ];
    let kx = (w.max(1.0) * 0.5 / corner_x.max(1.0)).clamp(0.05, 1.0);
    let ky = (h.max(1.0) * 0.5 / corner_y.max(1.0)).clamp(0.05, 1.0);
    let dx = [
        x - pad_x * kx,
        x + corner_x * kx,
        (x + w) - corner_x * kx,
        (x + w) + pad_x * kx,
    ];
    let dy = [
        y - pad_top * ky,
        y + corner_y * ky,
        (y + h) - corner_y * ky,
        (y + h) + pad_bot * ky,
    ];
    (sx, sy, dx, dy, kx, ky)
}

/// High-performance per-pixel alpha layered rendering surface (`WS_EX_LAYERED` +
/// `UpdateLayeredWindow` + Direct2D `ID2D1DCRenderTarget`).
///
/// Key optimizations:
/// - **High-water-mark DIB allocation**: avoids `DeleteObject` + `CreateDIBSection` churn on
///   every expand/collapse animation frame.
/// - **9-Slice Direct2D Shadow Atlas (`draw_d2d_shadows`)**: bakes a small canonical rounded-box
///   shadow `ID2D1Bitmap` once and composites 8-9 quads inside `BeginDraw()` with zero per-frame
///   CPU shadow rasterization or full-buffer memsets during 120Hz/144Hz morphing animations.
/// - **Cached & interior-skipping SDF Gaussian shadows**: for static multi-shadow surfaces.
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
    nine_slice_cache: Vec<NineSliceShadowEntry>,
    clip_layer: Option<ID2D1Layer>,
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
        let clip_layer = unsafe { rt.CreateLayer(None).ok() };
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
            nine_slice_cache: Vec::with_capacity(6),
            clip_layer,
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
        if self.bound_w != self.cap_w
            || self.bound_h != self.cap_h
            || self.bound_dpi_bits != dpi_bits
        {
            self.bind(scale)?;
        }
        Ok(())
    }

    fn bind(&mut self, dpi_scale: f32) -> windows::core::Result<()> {
        let rect = RECT {
            left: 0,
            top: 0,
            right: self.cap_w,
            bottom: self.cap_h,
        };
        unsafe {
            self.rt.BindDC(self.dc, &rect)?;
            self.rt.SetDpi(96.0 * dpi_scale, 96.0 * dpi_scale);
        }
        self.bound_w = self.cap_w;
        self.bound_h = self.cap_h;
        self.bound_dpi_bits = dpi_scale.to_bits();
        Ok(())
    }

    /// Prepares the active `(width x height)` region with transparent background + cached
    /// Gaussian drop shadows before `rt.BeginDraw()` (then skip `rt.Clear()`).
    pub fn prepare_frame_shadows(&mut self, shadows: [Option<ShadowSpec>; 2]) {
        if self.bits.is_null() {
            return;
        }
        let w = self.width as usize;
        let h = self.height as usize;
        let cap_stride = (self.cap_w as usize) * 4;
        let row_bytes = w * 4;
        let total_cap_bytes = cap_stride * (self.cap_h as usize);
        let dib = unsafe { std::slice::from_raw_parts_mut(self.bits, total_cap_bytes) };

        // Zero-overhead fast path when shadows are disabled (low-power or hidden blue-bar mode):
        // clear the active DIB region directly without allocating or blitting a shadow cache.
        if shadows[0].is_none() && shadows[1].is_none() {
            if cap_stride == row_bytes {
                dib[..w * h * 4].fill(0);
            } else {
                for y in 0..h {
                    let dst_off = y * cap_stride;
                    dib[dst_off..dst_off + row_bytes].fill(0);
                }
            }
            return;
        }

        let key: FrameShadowKey = (
            self.width,
            self.height,
            self.dpi_scale.to_bits(),
            [shadows[0].map(ShadowSpec::to_key), shadows[1].map(ShadowSpec::to_key)],
        );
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

    /// Renders up to two smooth Gaussian drop shadows directly inside an active `rt.BeginDraw()`
    /// frame using cached 9-slice `ID2D1Bitmap` atlases.
    ///
    /// Eliminates per-frame CPU SDF rasterization AND eliminates 5+ MB full-canvas CPU memsets/blits
    /// during 120Hz/144Hz Dynamic Island and Desktop Zone morphing animations!
    pub unsafe fn draw_d2d_shadows(
        &mut self,
        factory: &ID2D1Factory,
        shadows: [Option<ShadowSpec>; 2],
    ) {
        for spec in shadows.into_iter().flatten() {
            if spec.max_alpha <= 0.002 || spec.sigma <= 0.25 || spec.w <= 1.0 || spec.h <= 1.0 {
                continue;
            }
            let scale = self.dpi_scale.max(0.5);
            let r = spec.radius.max(1.0);
            let sig = spec.sigma.max(1.0);
            let dy = spec.offset_y;
            let snap = |dips: f32| (dips * scale).ceil() / scale;
            let corner_x = snap((r + sig * 3.1 + 1.0).ceil());
            let corner_y = snap((r + sig * 3.1 + dy.abs() + 1.0).ceil());
            let full_size_fit = spec.w >= corner_x * 2.0 && spec.h >= corner_y * 2.0;

            // When translucent (`cutout_interior == true`) and full-sized (`kx == 1, ky == 1`),
            // bake the interior cutout directly into the 9-slice bitmap (zero layer/geometry!).
            // When morphing through compact heights (`ky < 1`), bake without cutout and clip out
            // the exact animated rounded rect via `D2D1_COMBINE_MODE_EXCLUDE` on `self.clip_layer`.
            let bake_cutout = spec.cutout_interior && full_size_fit;
            let Some(idx) = self.ensure_nine_slice_entry(r, dy, sig, bake_cutout, spec.contact)
            else {
                continue;
            };
            let entry = &self.nine_slice_cache[idx];
            let (sx, sy, dx, dy_splits, _kx, _ky) = compute_nine_slice_splits(
                entry.pad_x,
                entry.pad_top,
                entry.pad_bot,
                entry.corner_x,
                entry.corner_y,
                entry.ref_box_w,
                entry.ref_box_h,
                spec.x,
                spec.y,
                spec.w,
                spec.h,
            );
            let bmp = entry.bitmap.clone();
            let opacity = spec.max_alpha.clamp(0.0, 1.0);

            let mut pushed_exclude_layer = false;
            if spec.cutout_interior && !bake_cutout {
                let outer_rect = D2D_RECT_F {
                    left: dx[0] - 2.0,
                    top: dy_splits[0] - 2.0,
                    right: dx[3] + 2.0,
                    bottom: dy_splits[3] + 2.0,
                };
                let panel_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: spec.x,
                        top: spec.y,
                        right: spec.x + spec.w,
                        bottom: spec.y + spec.h,
                    },
                    radiusX: r.min(spec.w * 0.5).min(spec.h * 0.5),
                    radiusY: r.min(spec.w * 0.5).min(spec.h * 0.5),
                };
                if let (Ok(outer_g), Ok(inner_g), Ok(path_g)) = (
                    factory.CreateRectangleGeometry(&outer_rect),
                    factory.CreateRoundedRectangleGeometry(&panel_rr),
                    factory.CreatePathGeometry(),
                ) {
                    if let Ok(sink) = path_g.Open() {
                        if outer_g
                            .CombineWithGeometry(&inner_g, D2D1_COMBINE_MODE_EXCLUDE, None, 0.25, &sink)
                            .is_ok()
                            && sink.Close().is_ok()
                        {
                            if self.clip_layer.is_none() {
                                self.clip_layer = self.rt.CreateLayer(None).ok();
                            }
                            let mut lp = D2D1_LAYER_PARAMETERS {
                                contentBounds: outer_rect,
                                geometricMask: std::mem::ManuallyDrop::new(Some(path_g.into())),
                                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                                maskTransform: Matrix3x2::identity(),
                                opacity: 1.0,
                                opacityBrush: std::mem::ManuallyDrop::new(None),
                                layerOptions: D2D1_LAYER_OPTIONS_NONE,
                            };
                            self.rt.PushLayer(&lp, self.clip_layer.as_ref());
                            std::mem::ManuallyDrop::drop(&mut lp.geometricMask);
                            pushed_exclude_layer = true;
                        }
                    }
                }
            }

            for row in 0..3 {
                let dt = dy_splits[row];
                let db = dy_splits[row + 1];
                if db - dt <= 0.01 {
                    continue;
                }
                for col in 0..3 {
                    if bake_cutout && row == 1 && col == 1 {
                        continue;
                    }
                    let dl = dx[col];
                    let dr = dx[col + 1];
                    if dr - dl <= 0.01 {
                        continue;
                    }
                    let dst = D2D_RECT_F {
                        left: dl,
                        top: dt,
                        right: dr,
                        bottom: db,
                    };
                    let src = D2D_RECT_F {
                        left: sx[col],
                        top: sy[row],
                        right: sx[col + 1],
                        bottom: sy[row + 1],
                    };
                    self.rt.DrawBitmap(
                        &bmp,
                        Some(&dst),
                        opacity,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        Some(&src),
                    );
                }
            }

            if pushed_exclude_layer {
                self.rt.PopLayer();
            }
        }
    }

    unsafe fn ensure_nine_slice_entry(
        &mut self,
        radius: f32,
        offset_y: f32,
        sigma: f32,
        cutout: bool,
        contact: bool,
    ) -> Option<usize> {
        let scale = self.dpi_scale.max(0.5);
        let key = NineSliceKey {
            dpi_bits: scale.to_bits(),
            r_q: (radius * 2.0).round() as i32,
            dy_q: (offset_y * 2.0).round() as i32,
            sig_q: (sigma * 2.0).round() as i32,
            cutout,
            contact,
        };
        if let Some(pos) = self.nine_slice_cache.iter().position(|e| e.key == key) {
            return Some(pos);
        }

        let r = key.r_q as f32 * 0.5;
        let dy = key.dy_q as f32 * 0.5;
        let sig = (key.sig_q as f32 * 0.5).max(1.0);
        let snap = |dips: f32| (dips * scale).ceil() / scale;

        let pad_x = snap((sig * 3.2 + 2.0).ceil());
        let pad_top = snap((sig * 3.2 - dy.min(0.0) + 2.0).ceil());
        let pad_bot = snap((sig * 3.2 + dy.max(0.0) + 2.0).ceil());
        let corner_x = snap((r + sig * 3.1 + 1.0).ceil());
        let corner_y = snap((r + sig * 3.1 + dy.abs() + 1.0).ceil());
        let mid_span = snap(8.0);
        let ref_box_w = corner_x * 2.0 + mid_span;
        let ref_box_h = corner_y * 2.0 + mid_span;

        let atlas_w_dip = pad_x * 2.0 + ref_box_w;
        let atlas_h_dip = pad_top + ref_box_h + pad_bot;
        let px_w = (atlas_w_dip * scale).round().max(4.0) as i32;
        let px_h = (atlas_h_dip * scale).round().max(4.0) as i32;

        let ref_spec = ShadowSpec {
            x: pad_x,
            y: pad_top,
            w: ref_box_w,
            h: ref_box_h,
            radius: r,
            offset_y: dy,
            sigma: sig,
            max_alpha: 1.0,
            cutout_interior: cutout,
            contact,
        };
        let mut rgba = Vec::new();
        paint_shadow_cache(&mut rgba, px_w, px_h, scale, [Some(ref_spec), None]);

        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0 * scale,
            dpiY: 96.0 * scale,
        };
        let bitmap = self
            .rt
            .CreateBitmap(
                D2D_SIZE_U {
                    width: px_w as u32,
                    height: px_h as u32,
                },
                Some(rgba.as_ptr() as *const _),
                (px_w as u32) * 4,
                &props,
            )
            .ok()?;

        if self.nine_slice_cache.len() >= 8 {
            self.nine_slice_cache.remove(0);
        }
        self.nine_slice_cache.push(NineSliceShadowEntry {
            key,
            bitmap,
            pad_x,
            pad_top,
            pad_bot,
            corner_x,
            corner_y,
            ref_box_w,
            ref_box_h,
        });
        Some(self.nine_slice_cache.len() - 1)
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
        paint_gaussian_shadow_into(cache, width, height, dpi_scale, spec, shadows[1].is_none());
    }
    for spec in shadows.into_iter().flatten() {
        if spec.cutout_interior {
            cutout_panel_interior(cache, width, height, dpi_scale, spec);
        }
    }
}

fn cutout_panel_interior(
    buf: &mut [u8],
    surf_w: i32,
    surf_h: i32,
    dpi_scale: f32,
    spec: ShadowSpec,
) {
    let s = dpi_scale;
    let x = spec.x * s;
    let y = spec.y * s;
    let w = spec.w * s;
    let h = spec.h * s;
    let r = (spec.radius * s).min(w * 0.5).min(h * 0.5);

    let min_x = ((x - 1.0).floor() as i32).clamp(0, surf_w);
    let max_x = ((x + w + 1.0).ceil() as i32).clamp(0, surf_w);
    let min_y = ((y - 1.0).floor() as i32).clamp(0, surf_h);
    let max_y = ((y + h + 1.0).ceil() as i32).clamp(0, surf_h);

    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let bx = (w * 0.5 - r).max(0.0);
    let by = (h * 0.5 - r).max(0.0);
    let stride = surf_w as usize;

    // Straight interior span where dist <= -0.5 is guaranteed without evaluating sqrt
    let fast_x0 = ((x + r + 1.0).ceil() as i32).clamp(min_x, max_x);
    let fast_x1 = ((x + w - r - 1.0).floor() as i32).clamp(fast_x0, max_x);
    let mid_y0 = ((y + r + 1.0).ceil() as i32).clamp(min_y, max_y);
    let mid_y1 = ((y + h - r - 1.0).floor() as i32).clamp(mid_y0, max_y);
    let body_x0 = ((x + 1.0).ceil() as i32).clamp(min_x, max_x);
    let body_x1 = ((x + w - 1.0).floor() as i32).clamp(body_x0, max_x);

    for py in min_y..max_y {
        let qy = (py as f32 + 0.5 - cy).abs() - by;
        let row_off = (py as usize) * stride * 4;
        let (skip_x0, skip_x1) = if py >= mid_y0 && py < mid_y1 {
            (body_x0, body_x1)
        } else if qy - r <= -0.5 {
            (fast_x0, fast_x1)
        } else {
            (max_x, max_x)
        };

        let mut px = min_x;
        while px < max_x {
            if px == skip_x0 && skip_x0 < skip_x1 {
                let start = row_off + (skip_x0 as usize) * 4;
                let end = row_off + (skip_x1 as usize) * 4;
                buf[start..end].fill(0);
                px = skip_x1;
                continue;
            }
            let idx = row_off + (px as usize) * 4;
            let a = buf[idx + 3];
            if a != 0 {
                let qx = (px as f32 + 0.5 - cx).abs() - bx;
                let dist = sdf_rounded_box(qx, qy, r);
                if dist <= -0.5 {
                    buf[idx + 3] = 0;
                } else if dist < 0.5 {
                    let cov = (dist + 0.5).clamp(0.0, 1.0);
                    buf[idx + 3] = (a as f32 * cov).round() as u8;
                }
            }
            px += 1;
        }
    }
}

fn paint_gaussian_shadow_into(
    buf: &mut [u8],
    surf_w: i32,
    surf_h: i32,
    dpi_scale: f32,
    spec: ShadowSpec,
    single_shadow: bool,
) {
    if spec.max_alpha <= 0.002 || spec.sigma <= 0.25 {
        return;
    }
    let lut = erfc_lut_table();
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
    let amb_cut = amb_sig * 3.2;

    let con_dy = (spec.offset_y * 0.28) * s;
    let con_sig = (spec.sigma * 0.34 * s).max(0.8);
    let con_inv_s2 = 1.0 / (con_sig * std::f32::consts::SQRT_2);
    let con_alpha = if spec.contact { spec.max_alpha * 0.34 } else { 0.0 };
    let con_cut = con_sig * 3.2;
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

    // Horizontal straight-edge span where qx <= 0.0: SDF depends ONLY on py (constant across span!).
    let mid_x0 = ((cx - bx).ceil() as i32).clamp(min_x, max_x);
    let mid_x1 = ((cx + bx).floor() as i32).clamp(mid_x0, max_x);

    // Interior rectangle strictly deeper than 3*sigma inside BOTH ambient and contact boxes:
    // here erfc == 2.0 (constant peak shadow), so we skip SDF/LUT for ~80% of pixels!
    let inner_inset = r + amb_sig * 3.0;
    let inner_x0 = ((x + inner_inset).ceil() as i32).clamp(min_x, max_x);
    let inner_x1 = ((x + w - inner_inset).floor() as i32).clamp(inner_x0, max_x);
    let inner_y0 = ((y + amb_dy.max(con_dy) + inner_inset).ceil() as i32).clamp(min_y, max_y);
    let inner_y1 = ((y + amb_dy.min(con_dy) + h - inner_inset).floor() as i32).clamp(inner_y0, max_y);

    // When cutout_interior is enabled, skip painting any pixel strictly inside the panel rect
    // (cutout_panel_interior would erase it immediately afterward anyway!).
    let skip_cut_x0 = ((x + r + 1.0).ceil() as i32).clamp(min_x, max_x);
    let skip_cut_x1 = ((x + w - r - 1.0).floor() as i32).clamp(skip_cut_x0, max_x);
    let skip_cut_y0 = ((y + r + 1.0).ceil() as i32).clamp(min_y, max_y);
    let skip_cut_y1 = ((y + h - r - 1.0).floor() as i32).clamp(skip_cut_y0, max_y);

    const BAYER4: [[f32; 4]; 4] = [
        [-0.46875, 0.03125, -0.34375, 0.15625],
        [0.28125, -0.21875, 0.40625, -0.09375],
        [-0.28125, 0.21875, -0.40625, 0.09375],
        [0.46875, -0.03125, 0.34375, -0.15625],
    ];

    let stride = surf_w as usize;

    // Straight side edges repeat every four physical rows (Bayer dithering).
    // Only reuse rows beyond both corner and blur extents, never for layered shadows.
    let repeat_from = ((y + amb_dy + r + amb_cut + 2.0).ceil() as i32).max(min_y);
    let repeat_until = ((y + h - r - amb_cut - 2.0).floor() as i32).min(max_y);
    for py in min_y..max_y {
        if single_shadow && !spec.contact && py >= repeat_from + 4 && py < repeat_until {
            let dst = py as usize * stride * 4;
            let src = dst - 4 * stride * 4;
            buf.copy_within(src..src + stride * 4, dst);
            continue;
        }
        let py_f = py as f32 + 0.5;
        let qy_amb = (py_f - amb_cy).abs() - by;
        let qy_con = (py_f - con_cy).abs() - by;
        let bayer_row = &BAYER4[(py & 3) as usize];
        let row_off = (py as usize) * stride * 4;
        let in_inner_y = py >= inner_y0 && py < inner_y1 && inner_x0 < inner_x1;
        let in_cut_y = spec.cutout_interior && py >= skip_cut_y0 && py < skip_cut_y1 && skip_cut_x0 < skip_cut_x1;

        let mut px = min_x;
        while px < max_x {
            // Fast path 1: skip interior cutout band entirely when translucent panel will erase it
            if in_cut_y && px == skip_cut_x0 {
                px = skip_cut_x1;
                continue;
            }

            // Fast path 2: solid peak interior span (opaque panels)
            if in_inner_y && px == inner_x0 {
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

            // Fast path 3: top/bottom straight-edge horizontal span where qx <= 0.0 and qy >= 0.0
            // (SDF == qy - r is exact & constant for the entire span -> evaluate erfc ONCE per row!)
            if !in_inner_y
                && !in_cut_y
                && qy_amb >= 0.0
                && qy_con >= 0.0
                && px == mid_x0
                && mid_x0 < mid_x1
            {
                let dist_amb = qy_amb - r;
                let a_amb = if dist_amb > amb_cut {
                    0.0
                } else {
                    amb_alpha * 0.5 * erfc_from_lut(lut, dist_amb * amb_inv_s2)
                };
                let dist_con = qy_con - r;
                let a_con = if !spec.contact || dist_con > con_cut {
                    0.0
                } else {
                    con_alpha * 0.5 * erfc_from_lut(lut, dist_con * con_inv_s2)
                };
                let a_new = a_amb + a_con * (1.0 - a_amb);
                if a_new > 0.0005 {
                    let base = a_new * 255.0;
                    let q4 = [
                        (base + bayer_row[0]).round().clamp(0.0, 255.0) as u8,
                        (base + bayer_row[1]).round().clamp(0.0, 255.0) as u8,
                        (base + bayer_row[2]).round().clamp(0.0, 255.0) as u8,
                        (base + bayer_row[3]).round().clamp(0.0, 255.0) as u8,
                    ];
                    for ix in mid_x0..mid_x1 {
                        let idx = row_off + (ix as usize) * 4;
                        let old_a = buf[idx + 3];
                        if old_a == 0 {
                            buf[idx + 3] = q4[(ix & 3) as usize];
                        } else {
                            let oa = old_a as f32 * (1.0 / 255.0);
                            let out_a = (a_new + oa * (1.0 - a_new)).clamp(0.0, 1.0);
                            buf[idx + 3] = (out_a * 255.0 + bayer_row[(ix & 3) as usize])
                                .round()
                                .clamp(0.0, 255.0) as u8;
                        }
                    }
                }
                px = mid_x1;
                continue;
            }

            let px_f = px as f32 + 0.5;
            let qx = (px_f - cx).abs() - bx;

            // Zero-sqrt fast path on vertical straight edges (qy <= 0.0)
            let dist_amb = if qy_amb <= 0.0 {
                qx.max(qy_amb) - r
            } else {
                sdf_rounded_box(qx, qy_amb, r)
            };
            let a_amb = if dist_amb > amb_cut {
                0.0
            } else {
                amb_alpha * 0.5 * erfc_from_lut(lut, dist_amb * amb_inv_s2)
            };

            let dist_con = if !spec.contact || qy_con <= 0.0 {
                qx.max(qy_con) - r
            } else {
                sdf_rounded_box(qx, qy_con, r)
            };
            let a_con = if !spec.contact || dist_con > con_cut {
                0.0
            } else {
                con_alpha * 0.5 * erfc_from_lut(lut, dist_con * con_inv_s2)
            };

            let a_new = a_amb + a_con * (1.0 - a_amb);
            if a_new > 0.0005 {
                let idx = row_off + (px as usize) * 4;
                let old_a = buf[idx + 3];
                let q = if old_a == 0 {
                    (a_new * 255.0 + bayer_row[(px & 3) as usize])
                        .round()
                        .clamp(0.0, 255.0) as u8
                } else {
                    let oa = old_a as f32 * (1.0 / 255.0);
                    let out_a = (a_new + oa * (1.0 - a_new)).clamp(0.0, 1.0);
                    (out_a * 255.0 + bayer_row[(px & 3) as usize])
                        .round()
                        .clamp(0.0, 255.0) as u8
                };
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

const ERFC_LUT_MAX: f32 = 3.6;
const ERFC_LUT_LEN: usize = 512;

fn erfc_lut_table() -> &'static [f32; ERFC_LUT_LEN + 1] {
    static LUT: OnceLock<[f32; ERFC_LUT_LEN + 1]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut table = [0.0f32; ERFC_LUT_LEN + 1];
        for (i, slot) in table.iter_mut().enumerate() {
            let x = -ERFC_LUT_MAX + (i as f32) * (2.0 * ERFC_LUT_MAX / ERFC_LUT_LEN as f32);
            *slot = erfc_approx(x);
        }
        table
    })
}

/// Branchless-friendly L1-cached linear-interpolated `erfc(x)` lookup (zero `exp()` in pixel loops).
#[inline]
fn erfc_from_lut(lut: &[f32; ERFC_LUT_LEN + 1], x: f32) -> f32 {
    if x >= ERFC_LUT_MAX {
        return 0.0;
    }
    if x <= -ERFC_LUT_MAX {
        return 2.0;
    }
    let pos = (x + ERFC_LUT_MAX) * (ERFC_LUT_LEN as f32 / (2.0 * ERFC_LUT_MAX));
    let idx = pos as usize;
    let frac = pos - idx as f32;
    let a = lut[idx];
    let b = lut[idx + 1];
    a + (b - a) * frac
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
            contact: true,
            cutout_interior: false,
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
            contact: true,
            cutout_interior: false,
        }
    }

    #[test]
    fn repeated_shadow_rows_match_full_rasterization() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let mut spec = expanded_shadow();
            spec.contact = false;
            spec.x += 0.35;
            spec.h -= 12.7;
            let w = (492.0_f32 * scale).ceil() as i32;
            let h = (586.0_f32 * scale).ceil() as i32;
            for cutout in [false, true] {
                spec.cutout_interior = cutout;
                let mut expected = vec![0; (w * h * 4) as usize];
                paint_gaussian_shadow_into(&mut expected, w, h, scale, spec, false);
                if cutout {
                    cutout_panel_interior(&mut expected, w, h, scale, spec);
                }
                let mut actual = Vec::new();
                paint_shadow_cache(&mut actual, w, h, scale, [Some(spec), None]);
                assert!(actual == expected, "scale={scale} cutout={cutout}");
            }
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

    /// Translucent panels request interior shadow cutout so drop shadow stays strictly outside.
    #[test]
    fn cutout_interior_clears_shadow_inside_translucent_panel() {
        let mut spec = expanded_shadow();
        spec.cutout_interior = true;
        let mut cache = Vec::new();
        paint_shadow_cache(&mut cache, 492, 586, 1.0, [Some(spec), None]);
        // Center of panel must be completely clear (0 alpha)
        assert_eq!(alpha_at(&cache, 492, 246, 280), 0);
        // Drop shadow directly below the bottom edge (y = 14 + 528 + 8 = 550) remains visible
        assert!(alpha_at(&cache, 492, 246, 550) > 0);
    }

    #[test]
    fn erfc_lut_matches_exact_approximation() {
        let lut = erfc_lut_table();
        for step in -360..=360 {
            let x = step as f32 * 0.01;
            let diff = (erfc_from_lut(lut, x) - erfc_approx(x)).abs();
            assert!(diff < 2e-4, "LUT diff too large at x={x}: {diff}");
        }
    }

    #[test]
    fn nine_slice_splits_preserve_box_edges_at_all_sizes() {
        let (pad_x, pad_top, pad_bot) = (41.0, 41.0, 50.0);
        let (corner_x, corner_y) = (53.0, 62.0);
        let (ref_w, ref_h) = (corner_x * 2.0 + 8.0, corner_y * 2.0 + 8.0);

        // Full horizontal expanded panel (868x284): unscaled 1:1 corners + stretched middle
        let (sx, sy, dx, dy, kx, ky) = compute_nine_slice_splits(
            pad_x, pad_top, pad_bot, corner_x, corner_y, ref_w, ref_h, 34.0, 14.0, 868.0, 284.0,
        );
        assert_eq!((kx, ky), (1.0, 1.0));
        assert!((dx[1] - dx[0] - (sx[1] - sx[0])).abs() < 1e-4);
        assert!((dy[1] - dy[0] - (sy[1] - sy[0])).abs() < 1e-4);
        assert!(dx[2] > dx[1] && dy[2] > dy[1]);

        // Compact morphing capsule (72x36): center collapses seamlessly with zero overlap, edges stay exact
        let (_sx2, _sy2, dx2, dy2, kx2, ky2) = compute_nine_slice_splits(
            pad_x, pad_top, pad_bot, corner_x, corner_y, ref_w, ref_h, 430.0, 14.0, 72.0, 36.0,
        );
        assert!(kx2 < 1.0 && ky2 < 1.0);
        assert!((dx2[1] - dx2[2]).abs() < 1e-4);
        assert!((dy2[1] - dy2[2]).abs() < 1e-4);
        // Top & left box edges inside top-left slice map strictly to (430.0, 14.0)
        let mapped_left = dx2[0] + (pad_x / (pad_x + corner_x)) * (dx2[1] - dx2[0]);
        let mapped_top = dy2[0] + (pad_top / (pad_top + corner_y)) * (dy2[1] - dy2[0]);
        assert!((mapped_left - 430.0).abs() < 1e-3);
        assert!((mapped_top - 14.0).abs() < 1e-3);
    }
}
