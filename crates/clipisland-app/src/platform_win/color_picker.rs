//! Sleek native Direct2D HSV color picker modal replacing the legacy Win95 `ChooseColorW` dialog.
//!
//! Features:
//! - Matches ClipIsland's dark/light theme seamlessly (dark DWM titlebar + rounded D2D surface)
//! - Smooth 2D Saturation × Value gradient square with live crosshair dragging
//! - Rainbow Hue slider bar with smooth dragging
//! - 12 curated one-click preset color swatches
//! - Live color preview swatch, `#RRGGBB` readout, and Enter/Esc keyboard support

use crate::platform_win::d2d_kit;
use crate::platform_win::dwm::apply_window_material;
use crate::platform_win::typography::{with_wide_scratch, TypographyContext};
use crate::ui_model::{ThemePalette, UiRadius};
use clipisland_core::widgets::parse_hex_color;
use std::cell::RefCell;
use std::ffi::c_void;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
    D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
    ID2D1SolidColorBrush, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, ReleaseCapture, SetCapture, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    LoadCursorW, RegisterClassW, SetForegroundWindow, SetWindowPos, ShowWindow, TranslateMessage,
    CS_HREDRAW, CS_VREDRAW, IDC_ARROW, MSG, SWP_NOZORDER, SW_SHOW, WINDOW_EX_STYLE, WM_CLOSE,
    WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
    WNDCLASSW, WS_CAPTION, WS_OVERLAPPED, WS_SYSMENU,
};

const PICKER_W: f32 = 316.0;
const PICKER_H: f32 = 372.0;

const SV_L: f32 = 18.0;
const SV_T: f32 = 16.0;
const SV_W: f32 = 280.0;
const SV_H: f32 = 156.0;

const HUE_L: f32 = 18.0;
const HUE_T: f32 = 186.0;
const HUE_W: f32 = 280.0;
const HUE_H: f32 = 16.0;

const SWATCH_TOP: f32 = 218.0;
const SWATCH_SIZE: f32 = 26.0;
const SWATCH_GAP_X: f32 = 16.0;
const SWATCH_GAP_Y: f32 = 12.0;

const FOOTER_Y: f32 = 316.0;
const CANCEL_BTN: (f32, f32, f32, f32) = (154.0, FOOTER_Y, 222.0, FOOTER_Y + 34.0);
const OK_BTN: (f32, f32, f32, f32) = (230.0, FOOTER_Y, 298.0, FOOTER_Y + 34.0);

const PRESET_HEXES: [&str; 12] = [
    "#3B82F6", "#06B6D4", "#10B981", "#22C55E", "#F59E0B", "#F97316",
    "#EF4444", "#EC4899", "#A855F7", "#6366F1", "#64748B", "#F8FAFC",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragMode {
    None,
    Sv,
    Hue,
}

struct PickerD2d {
    rt: ID2D1HwndRenderTarget,
    typo: TypographyContext,
    font_hex: IDWriteTextFormat,
    font_btn: IDWriteTextFormat,
    sv_bmp: Option<ID2D1Bitmap>,
    sv_bmp_hue: f32,
    hue_bmp: Option<ID2D1Bitmap>,
}

struct PickerState {
    dark: bool,
    h: f32, // 0..360
    s: f32, // 0..1
    v: f32, // 0..1
    drag: DragMode,
    hover_ok: bool,
    hover_cancel: bool,
    hover_swatch: Option<usize>,
    done: bool,
    accepted: bool,
    d2d: Option<PickerD2d>,
}

thread_local! {
    static PICKER: RefCell<Option<PickerState>> = const { RefCell::new(None) };
}

/// Drops any open picker's Direct2D resources on the UI thread before process exit.
pub fn release_thread_state() {
    PICKER.with(|slot| {
        let _ = slot.borrow_mut().take();
    });
}

fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d < 1e-6 {
        0.0
    } else if (max - r).abs() < 1e-6 {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if (max - g).abs() < 1e-6 {
        60.0 * (((b - r) / d) + 2.0)
    } else {
        60.0 * (((r - g) / d) + 4.0)
    };
    let s = if max < 1e-6 { 0.0 } else { d / max };
    (h.clamp(0.0, 360.0), s.clamp(0.0, 1.0), max.clamp(0.0, 1.0))
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let h = h.rem_euclid(360.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    ((r1 + m).clamp(0.0, 1.0), (g1 + m).clamp(0.0, 1.0), (b1 + m).clamp(0.0, 1.0))
}

fn hsv_to_hex(h: f32, s: f32, v: f32) -> String {
    let (r, g, b) = hsv_to_rgb(h, s, v);
    format!(
        "#{:02X}{:02X}{:02X}",
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8
    )
}

fn swatch_rect(idx: usize) -> D2D_RECT_F {
    let col = (idx % 6) as f32;
    let row = (idx / 6) as f32;
    let total_w = 6.0 * SWATCH_SIZE + 5.0 * SWATCH_GAP_X;
    let start_x = (PICKER_W - total_w) * 0.5;
    let l = start_x + col * (SWATCH_SIZE + SWATCH_GAP_X);
    let t = SWATCH_TOP + row * (SWATCH_SIZE + SWATCH_GAP_Y);
    D2D_RECT_F {
        left: l,
        top: t,
        right: l + SWATCH_SIZE,
        bottom: t + SWATCH_SIZE,
    }
}

fn pt_in(r: (f32, f32, f32, f32), x: f32, y: f32) -> bool {
    x >= r.0 && x <= r.2 && y >= r.1 && y <= r.3
}

unsafe fn create_sv_bitmap(rt: &ID2D1HwndRenderTarget, hue: f32) -> Option<ID2D1Bitmap> {
    let w = 140u32;
    let h = 96u32;
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    for py in 0..h {
        let v = 1.0 - (py as f32 / (h - 1) as f32);
        for px in 0..w {
            let s = px as f32 / (w - 1) as f32;
            let (r, g, b) = hsv_to_rgb(hue, s, v);
            let idx = ((py * w + px) * 4) as usize;
            pixels[idx] = (b * 255.0).round() as u8;
            pixels[idx + 1] = (g * 255.0).round() as u8;
            pixels[idx + 2] = (r * 255.0).round() as u8;
            pixels[idx + 3] = 255;
        }
    }
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    rt.CreateBitmap(
        D2D_SIZE_U { width: w, height: h },
        Some(pixels.as_ptr() as *const c_void),
        w * 4,
        &props,
    )
    .ok()
}

unsafe fn create_hue_bitmap(rt: &ID2D1HwndRenderTarget) -> Option<ID2D1Bitmap> {
    let w = 180u32;
    let h = 4u32;
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    for px in 0..w {
        let hue = (px as f32 / (w - 1) as f32) * 360.0;
        let (r, g, b) = hsv_to_rgb(hue, 1.0, 1.0);
        for py in 0..h {
            let idx = ((py * w + px) * 4) as usize;
            pixels[idx] = (b * 255.0).round() as u8;
            pixels[idx + 1] = (g * 255.0).round() as u8;
            pixels[idx + 2] = (r * 255.0).round() as u8;
            pixels[idx + 3] = 255;
        }
    }
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    rt.CreateBitmap(
        D2D_SIZE_U { width: w, height: h },
        Some(pixels.as_ptr() as *const c_void),
        w * 4,
        &props,
    )
    .ok()
}

unsafe fn init_picker_d2d(hwnd: HWND, hue: f32) -> Option<PickerD2d> {
    let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
    let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
    let typo = TypographyContext::shared().ok()?;
    let dpi = {
        let d = GetDpiForWindow(hwnd);
        if d == 0 { 96 } else { d }
    };
    let scale = dpi as f32 / 96.0;
    let pw = (PICKER_W * scale).round() as u32;
    let ph = (PICKER_H * scale).round() as u32;
    let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
        dpiX: dpi as f32,
        dpiY: dpi as f32,
        ..Default::default()
    };
    let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
        hwnd,
        pixelSize: D2D_SIZE_U { width: pw, height: ph },
        presentOptions: D2D1_PRESENT_OPTIONS_NONE,
    };
    let rt = factory.CreateHwndRenderTarget(&rt_props, &hwnd_props).ok()?;
    let font_hex = dwrite
        .CreateTextFormat(
            w!("Consolas"),
            None,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            windows::Win32::Graphics::DirectWrite::DWRITE_FONT_STRETCH_NORMAL,
            13.0,
            w!("zh-CN"),
        )
        .ok()?;
    let _ = font_hex.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
    let _ = font_hex.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

    let font_btn = dwrite
        .CreateTextFormat(
            w!("Segoe UI"),
            None,
            DWRITE_FONT_WEIGHT_MEDIUM,
            DWRITE_FONT_STYLE_NORMAL,
            windows::Win32::Graphics::DirectWrite::DWRITE_FONT_STRETCH_NORMAL,
            12.5,
            w!("zh-CN"),
        )
        .ok()?;
    let _ = font_btn.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
    let _ = font_btn.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

    let sv_bmp = create_sv_bitmap(&rt, hue);
    let hue_bmp = create_hue_bitmap(&rt);
    Some(PickerD2d {
        rt,
        typo,
        font_hex,
        font_btn,
        sv_bmp,
        sv_bmp_hue: hue,
        hue_bmp,
    })
}

fn c(rgba: [f32; 4]) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: rgba[0],
        g: rgba[1],
        b: rgba[2],
        a: rgba[3],
    }
}

unsafe fn mk_brush(rt: &ID2D1HwndRenderTarget, rgba: [f32; 4]) -> Option<ID2D1SolidColorBrush> {
    let target: ID2D1RenderTarget = rt.clone().into();
    d2d_kit::cached_brush(&target, rgba)
}

fn paint_picker(st: &mut PickerState) {
    let Some(ref mut d2d) = st.d2d else {
        return;
    };
    let pal = if st.dark {
        ThemePalette::DARK
    } else {
        ThemePalette::LIGHT
    };
    unsafe {
        if (d2d.sv_bmp_hue - st.h).abs() > 0.25 || d2d.sv_bmp.is_none() {
            d2d.sv_bmp = create_sv_bitmap(&d2d.rt, st.h);
            d2d.sv_bmp_hue = st.h;
        }
        let rt = &d2d.rt;
        d2d.typo.apply_render_target_tuning(rt, st.dark);
        rt.BeginDraw();
        let bg = if st.dark {
            [0.090, 0.098, 0.116, 1.0]
        } else {
            [0.975, 0.980, 0.988, 1.0]
        };
        rt.Clear(Some(&c(bg)));

        let Some(b_ink1) = mk_brush(rt, pal.ink_primary) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_ink2) = mk_brush(rt, pal.ink_secondary) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_border) = mk_brush(rt, pal.island_border) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_hover) = mk_brush(rt, pal.row_hover) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_accent) = mk_brush(rt, pal.accent) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_white) = mk_brush(rt, [1.0, 1.0, 1.0, 1.0]) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_dark) = mk_brush(rt, [0.06, 0.07, 0.09, 0.85]) else {
            let _ = rt.EndDraw(None, None);
            return;
        };

        // 1. 2D Saturation × Value gradient square
        let sv_rect = D2D_RECT_F {
            left: SV_L,
            top: SV_T,
            right: SV_L + SV_W,
            bottom: SV_T + SV_H,
        };
        if let Some(ref bmp) = d2d.sv_bmp {
            rt.DrawBitmap(
                bmp,
                Some(&sv_rect),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: sv_rect,
                radiusX: 4.0,
                radiusY: 4.0,
            },
            &b_border,
            1.0,
            None,
        );
        // Draggable crosshair
        let cx = SV_L + st.s * SV_W;
        let cy = SV_T + (1.0 - st.v) * SV_H;
        rt.DrawEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: 7.5,
                radiusY: 7.5,
            },
            &b_dark,
            2.4,
            None,
        );
        rt.DrawEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: 6.0,
                radiusY: 6.0,
            },
            &b_white,
            2.0,
            None,
        );

        // 2. Hue rainbow slider bar
        let hue_rect = D2D_RECT_F {
            left: HUE_L,
            top: HUE_T,
            right: HUE_L + HUE_W,
            bottom: HUE_T + HUE_H,
        };
        if let Some(ref bmp) = d2d.hue_bmp {
            rt.DrawBitmap(
                bmp,
                Some(&hue_rect),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: hue_rect,
                radiusX: 4.0,
                radiusY: 4.0,
            },
            &b_border,
            0.8,
            None,
        );
        let hx = HUE_L + (st.h / 360.0) * HUE_W;
        let hy = HUE_T + HUE_H * 0.5;
        let (hr, hg, hb) = hsv_to_rgb(st.h, 1.0, 1.0);
        if let Some(b_hue) = mk_brush(rt, [hr, hg, hb, 1.0]) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: hx, y: hy },
                    radiusX: 8.5,
                    radiusY: 8.5,
                },
                &b_hue,
            );
        }
        rt.DrawEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: hx, y: hy },
                radiusX: 8.5,
                radiusY: 8.5,
            },
            &b_white,
            2.2,
            None,
        );

        // 3. 12 Curated preset swatches
        let current_hex = hsv_to_hex(st.h, st.s, st.v);
        for (i, hex) in PRESET_HEXES.iter().enumerate() {
            let sr = swatch_rect(i);
            let scx = (sr.left + sr.right) * 0.5;
            let scy = (sr.top + sr.bottom) * 0.5;
            if let Some(rgb) = parse_hex_color(hex) {
                if let Some(b_sw) = mk_brush(rt, [rgb[0], rgb[1], rgb[2], 1.0]) {
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: scx, y: scy },
                            radiusX: 11.5,
                            radiusY: 11.5,
                        },
                        &b_sw,
                    );
                }
            }
            let selected = current_hex.eq_ignore_ascii_case(hex);
            let hovered = st.hover_swatch == Some(i);
            if selected || hovered {
                rt.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: scx, y: scy },
                        radiusX: 13.5,
                        radiusY: 13.5,
                    },
                    if selected { &b_white } else { &b_border },
                    if selected { 2.0 } else { 1.2 },
                    None,
                );
            }
        }

        // 4. Footer: live preview swatch + HEX readout + Cancel / Confirm buttons
        let (cr, cg, cb) = hsv_to_rgb(st.h, st.s, st.v);
        let swatch_r = D2D_RECT_F {
            left: 18.0,
            top: FOOTER_Y + 2.0,
            right: 48.0,
            bottom: FOOTER_Y + 32.0,
        };
        if let Some(b_cur) = mk_brush(rt, [cr, cg, cb, 1.0]) {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: swatch_r,
                    radiusX: 8.0,
                    radiusY: 8.0,
                },
                &b_cur,
            );
        }
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: swatch_r,
                radiusX: 8.0,
                radiusY: 8.0,
            },
            &b_border,
            1.0,
            None,
        );

        let hex_r = D2D_RECT_F {
            left: 56.0,
            top: FOOTER_Y + 2.0,
            right: 142.0,
            bottom: FOOTER_Y + 32.0,
        };
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: hex_r,
                radiusX: UiRadius::CONTROL,
                radiusY: UiRadius::CONTROL,
            },
            &b_hover,
        );
        with_wide_scratch(&current_hex, |wide| {
            rt.DrawText(
                wide,
                &d2d.font_hex,
                &hex_r,
                &b_ink1,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        });

        let cancel_r = D2D_RECT_F {
            left: CANCEL_BTN.0,
            top: CANCEL_BTN.1,
            right: CANCEL_BTN.2,
            bottom: CANCEL_BTN.3,
        };
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: cancel_r,
                radiusX: UiRadius::CONTROL,
                radiusY: UiRadius::CONTROL,
            },
            &b_hover,
        );
        if st.hover_cancel {
            rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: cancel_r,
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                },
                &b_border,
                1.0,
                None,
            );
        }
        with_wide_scratch("取消", |wide| {
            rt.DrawText(
                wide,
                &d2d.font_btn,
                &cancel_r,
                &b_ink2,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        });

        let ok_r = D2D_RECT_F {
            left: OK_BTN.0,
            top: OK_BTN.1,
            right: OK_BTN.2,
            bottom: OK_BTN.3,
        };
        let ok_fill = if st.hover_ok {
            mk_brush(rt, [pal.accent[0], pal.accent[1], pal.accent[2], 0.88])
                .unwrap_or_else(|| b_accent.clone())
        } else {
            b_accent.clone()
        };
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: ok_r,
                radiusX: UiRadius::CONTROL,
                radiusY: UiRadius::CONTROL,
            },
            &ok_fill,
        );
        with_wide_scratch("确定", |wide| {
            rt.DrawText(
                wide,
                &d2d.font_btn,
                &ok_r,
                &b_white,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        });

        let _ = rt.EndDraw(None, None);
    }
}

fn update_from_drag(st: &mut PickerState, x: f32, y: f32) {
    match st.drag {
        DragMode::Sv => {
            st.s = ((x - SV_L) / SV_W).clamp(0.0, 1.0);
            st.v = (1.0 - (y - SV_T) / SV_H).clamp(0.0, 1.0);
        }
        DragMode::Hue => {
            st.h = (((x - HUE_L) / HUE_W).clamp(0.0, 1.0) * 359.5).clamp(0.0, 359.5);
        }
        DragMode::None => {}
    }
}

unsafe extern "system" fn picker_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            PICKER.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut st) = *guard {
                        paint_picker(st);
                    }
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let dpi = GetDpiForWindow(hwnd).max(96);
            let scale = dpi as f32 / 96.0;
            let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
            let mut close_now = false;
            PICKER.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut st) = *guard {
                        if x >= SV_L && x <= SV_L + SV_W && y >= SV_T && y <= SV_T + SV_H {
                            st.drag = DragMode::Sv;
                            update_from_drag(st, x, y);
                            SetCapture(hwnd);
                            let _ = InvalidateRect(hwnd, None, false);
                        } else if x >= HUE_L - 6.0
                            && x <= HUE_L + HUE_W + 6.0
                            && y >= HUE_T - 6.0
                            && y <= HUE_T + HUE_H + 6.0
                        {
                            st.drag = DragMode::Hue;
                            update_from_drag(st, x, y);
                            SetCapture(hwnd);
                            let _ = InvalidateRect(hwnd, None, false);
                        } else if pt_in(OK_BTN, x, y) {
                            st.accepted = true;
                            st.done = true;
                            close_now = true;
                        } else if pt_in(CANCEL_BTN, x, y) {
                            st.accepted = false;
                            st.done = true;
                            close_now = true;
                        } else {
                            for (i, hex) in PRESET_HEXES.iter().enumerate() {
                                let r = swatch_rect(i);
                                if x >= r.left - 2.0
                                    && x <= r.right + 2.0
                                    && y >= r.top - 2.0
                                    && y <= r.bottom + 2.0
                                {
                                    if let Some(rgba) = parse_hex_color(hex) {
                                        let (h, s, v) = rgb_to_hsv(rgba[0], rgba[1], rgba[2]);
                                        st.h = h;
                                        st.s = s;
                                        st.v = v;
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    break;
                                }
                            }
                        }
                    }
                }
            });
            if close_now {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let dpi = GetDpiForWindow(hwnd).max(96);
            let scale = dpi as f32 / 96.0;
            let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
            PICKER.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut st) = *guard {
                        if st.drag != DragMode::None {
                            update_from_drag(st, x, y);
                            let _ = InvalidateRect(hwnd, None, false);
                            return;
                        }
                        let next_ok = pt_in(OK_BTN, x, y);
                        let next_cancel = pt_in(CANCEL_BTN, x, y);
                        let mut next_sw = None;
                        for i in 0..PRESET_HEXES.len() {
                            let r = swatch_rect(i);
                            if x >= r.left - 2.0
                                && x <= r.right + 2.0
                                && y >= r.top - 2.0
                                && y <= r.bottom + 2.0
                            {
                                next_sw = Some(i);
                                break;
                            }
                        }
                        if next_ok != st.hover_ok
                            || next_cancel != st.hover_cancel
                            || next_sw != st.hover_swatch
                        {
                            st.hover_ok = next_ok;
                            st.hover_cancel = next_cancel;
                            st.hover_swatch = next_sw;
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            PICKER.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut st) = *guard {
                        if st.drag != DragMode::None {
                            st.drag = DragMode::None;
                            let _ = ReleaseCapture();
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let mut close_now = false;
            PICKER.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut st) = *guard {
                        if vk == VK_RETURN.0 {
                            st.accepted = true;
                            st.done = true;
                            close_now = true;
                        } else if vk == VK_ESCAPE.0 {
                            st.accepted = false;
                            st.done = true;
                            close_now = true;
                        }
                    }
                }
            });
            if close_now {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            PICKER.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut st) = *guard {
                        st.done = true;
                    }
                }
            });
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            PICKER.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut st) = *guard {
                        st.done = true;
                        if let Some(ref d2d) = st.d2d {
                            let target: ID2D1RenderTarget = d2d.rt.clone().into();
                            d2d_kit::release_render_target_brushes(&target);
                        }
                        st.d2d = None;
                    }
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Opens a modern dark/light Direct2D color picker modal centered near the cursor and returns
/// `Some("#RRGGBB")` when confirmed, or `None` when cancelled.
pub fn pick_color_modal(owner: HWND, initial_hex: &str, dark: bool) -> Option<String> {
    let (h, s, v) = parse_hex_color(initial_hex)
        .map(|rgba| rgb_to_hsv(rgba[0], rgba[1], rgba[2]))
        .unwrap_or((217.0, 0.76, 0.96));

    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else {
            return None;
        };
        let class_name = w!("ClipIslandColorPickerClass");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(picker_wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
        let ex_style = WINDOW_EX_STYLE(0);
        let Ok(hwnd) = CreateWindowExW(
            ex_style,
            class_name,
            w!("选择颜色"),
            style,
            200,
            200,
            PICKER_W as i32,
            PICKER_H as i32,
            owner,
            None,
            hinst,
            None,
        ) else {
            return None;
        };

        let dpi = {
            let d = GetDpiForWindow(hwnd);
            if d == 0 { 96 } else { d }
        };
        let scale = dpi as f32 / 96.0;
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: (PICKER_W * scale).round() as i32,
            bottom: (PICKER_H * scale).round() as i32,
        };
        let _ = AdjustWindowRectExForDpi(&mut rc, style, false, ex_style, dpi);
        let win_w = rc.right - rc.left;
        let win_h = rc.bottom - rc.top;

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut minfo = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (wx, wy) = if GetMonitorInfoW(hmon, &mut minfo).as_bool() {
            let wa = minfo.rcWork;
            (
                (pt.x - win_w / 2).clamp(wa.left + 12, (wa.right - win_w - 12).max(wa.left + 12)),
                (pt.y - win_h / 2).clamp(wa.top + 12, (wa.bottom - win_h - 12).max(wa.top + 12)),
            )
        } else {
            (pt.x - win_w / 2, pt.y - win_h / 2)
        };
        let _ = SetWindowPos(hwnd, HWND::default(), wx, wy, win_w, win_h, SWP_NOZORDER);
        apply_window_material(hwnd, dark, false);

        let d2d = init_picker_d2d(hwnd, h);
        PICKER.with(|slot| {
            *slot.borrow_mut() = Some(PickerState {
                dark,
                h,
                s,
                v,
                drag: DragMode::None,
                hover_ok: false,
                hover_cancel: false,
                hover_swatch: None,
                done: false,
                accepted: false,
                d2d,
            });
        });

        let has_owner = !owner.0.is_null();
        if has_owner {
            let _ = EnableWindow(owner, false);
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(hwnd, None, false);

        let mut msg = MSG::default();
        loop {
            let done = PICKER.with(|slot| slot.borrow().as_ref().is_none_or(|s| s.done));
            if done {
                break;
            }
            let r = GetMessageW(&mut msg, HWND::default(), 0, 0);
            if r.0 <= 0 {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        if has_owner {
            let _ = EnableWindow(owner, true);
            let _ = SetForegroundWindow(owner);
        }

        PICKER.with(|slot| {
            slot.borrow_mut().take().and_then(|st| {
                if st.accepted {
                    Some(hsv_to_hex(st.h, st.s, st.v))
                } else {
                    None
                }
            })
        })
    }
}
