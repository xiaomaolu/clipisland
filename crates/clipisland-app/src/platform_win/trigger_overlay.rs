use crate::platform_win::icons::{self, create_round_stroke_style};
use crate::platform_win::layered_surface::{LayeredD2dSurface, ShadowSpec};
use crate::platform_win::typography::TypographyContext;
use crate::ui_model::{ThemePalette, UiRadius};
use clipisland_core::config::TriggerConfig;
use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, LoadCursorW, PostMessageW, RegisterClassW,
    SetCursor, SetForegroundWindow, ShowWindow, CS_HREDRAW, CS_VREDRAW, IDC_ARROW, IDC_HAND,
    IDC_SIZEALL, IDC_SIZENS, IDC_SIZEWE, SW_SHOW, WM_APP, WM_CLOSE, WM_DESTROY, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_SETCURSOR, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub const WM_TRIGGER_OVERLAY_CHANGED: u32 = WM_APP + 45;
pub const WM_TRIGGER_OVERLAY_CLOSED: u32 = WM_APP + 46;

const OVERLAY_H_DIP: f32 = 176.0;
const HUD_H: f32 = 86.0;
const HUD_Y: f32 = 66.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragMode {
    None,
    MoveAnchor,
    ResizeWidth,
    ResizeHeight,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OverlayHit {
    None,
    ZoneBody,
    ResizeLeft,
    ResizeRight,
    ResizeHeight,
    ModeBtn(usize),
    ToggleBarOrIconOnly,
    ToggleFullWidth,
    CenterReset,
    DoneBtn,
}

struct OverlayD2d {
    d2d_factory: ID2D1Factory,
    surface: LayeredD2dSurface,
    typo: TypographyContext,
    round_stroke: Option<ID2D1StrokeStyle>,
    font_seg: IDWriteTextFormat,
    font_small: IDWriteTextFormat,
}

struct OverlayState {
    hwnd: HWND,
    owner_hwnd: HWND,
    monitor: RECT,
    config: TriggerConfig,
    dark_mode: bool,
    drag: DragMode,
    hover: OverlayHit,
    d2d: Option<OverlayD2d>,
}

thread_local! {
    static OVERLAY_WIN: RefCell<Option<OverlayState>> = const { RefCell::new(None) };
    static PENDING_TRIGGER_CFG: RefCell<Option<TriggerConfig>> = const { RefCell::new(None) };
}

pub fn take_overlay_trigger_config() -> Option<TriggerConfig> {
    PENDING_TRIGGER_CFG.with(|slot| slot.borrow_mut().take())
}

pub fn sync_trigger_overlay(config: TriggerConfig, dark_mode: bool) {
    OVERLAY_WIN.with(|slot| {
        if let Some(ref mut st) = *slot.borrow_mut() {
            st.config = config;
            st.dark_mode = dark_mode;
            render_overlay(st);
        }
    });
}

pub fn close_trigger_overlay() {
    let existing = OVERLAY_WIN.with(|slot| slot.borrow().as_ref().map(|s| s.hwnd));
    if let Some(hwnd) = existing {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

/// Opens the 1:1 real-desktop top-edge visual trigger configurator on `monitor`.
pub fn open_trigger_overlay(
    owner_hwnd: HWND,
    monitor: RECT,
    config: TriggerConfig,
    dark_mode: bool,
) {
    if let Some(hwnd) = OVERLAY_WIN.with(|slot| slot.borrow().as_ref().map(|s| s.hwnd)) {
        OVERLAY_WIN.with(|slot| {
            if let Some(ref mut st) = *slot.borrow_mut() {
                st.monitor = monitor;
                st.config = config;
                st.dark_mode = dark_mode;
                render_overlay(st);
            }
        });
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
        return;
    }

    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let class_name = w!("ClipIslandTriggerOverlayClass");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class_name,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let mon_w = (monitor.right - monitor.left).max(640);
        let init_h = (OVERLAY_H_DIP * 1.5).round() as i32;
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            class_name,
            w!("布吉岛 顶部触发可视化调整"),
            WS_POPUP,
            monitor.left,
            monitor.top,
            mon_w,
            init_h,
            owner_hwnd,
            None,
            hinst,
            None,
        ) else {
            return;
        };

        let d2d = init_overlay_d2d(mon_w, init_h).ok();
        let mut st = OverlayState {
            hwnd,
            owner_hwnd,
            monitor,
            config,
            dark_mode,
            drag: DragMode::None,
            hover: OverlayHit::None,
            d2d,
        };
        render_overlay(&mut st);
        OVERLAY_WIN.with(|slot| *slot.borrow_mut() = Some(st));

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn init_overlay_d2d(width: i32, height: i32) -> windows::core::Result<OverlayD2d> {
    unsafe {
        let d2d_factory: ID2D1Factory =
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let surface = LayeredD2dSurface::new(&d2d_factory, width, height)?;
        let round_stroke = create_round_stroke_style(&d2d_factory);
        let typo = TypographyContext::shared()?;

        let font_seg = typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 12.0)?;
        let _ = font_seg.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = font_seg.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = font_seg.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

        let font_small = typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 11.5)?;
        let _ = font_small.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let _ = font_small.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

        Ok(OverlayD2d {
            d2d_factory,
            surface,
            typo,
            round_stroke,
            font_seg,
            font_small,
        })
    }
}

fn overlay_dpi_scale(hwnd: HWND) -> f32 {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        if dpi == 0 {
            1.0
        } else {
            dpi as f32 / 96.0
        }
    }
}

fn edge_available(cfg: &TriggerConfig) -> bool {
    cfg.enabled && !(cfg.show_icon && cfg.icon_only)
}

fn hud_rect(mon_w_dip: f32, anchor_dip: f32) -> (f32, f32, f32, f32) {
    let w = 572.0f32.min((mon_w_dip - 24.0).max(360.0));
    let x = (anchor_dip - w * 0.5).clamp(12.0, (mon_w_dip - w - 12.0).max(12.0));
    (x, HUD_Y, w, HUD_H)
}

fn mode_index(cfg: &TriggerConfig) -> usize {
    match (cfg.show_icon, cfg.enabled) {
        (false, true) => 0,
        (true, true) => 1,
        (true, false) => 2,
        (false, false) => 3,
    }
}

fn apply_mode(cfg: &mut TriggerConfig, idx: usize) {
    cfg.show_icon = matches!(idx, 1 | 2);
    cfg.enabled = idx < 2;
    if !cfg.show_icon {
        cfg.icon_only = false;
    }
}

fn hit_test_overlay(st: &OverlayState, x: f32, y: f32, scale: f32) -> OverlayHit {
    let mon_w_px = (st.monitor.right - st.monitor.left).max(1);
    let mon_w_dip = mon_w_px as f32 / scale;
    let anchor_dip = st.config.anchor(mon_w_px) as f32 / scale;
    let (hx, hy, hw, hh) = hud_rect(mon_w_dip, anchor_dip);

    // 1. Floating HUD controls take priority when pointer is inside HUD
    if (hx..=hx + hw).contains(&x) && (hy..=hy + hh).contains(&y) {
        // Row 1: 4 mode pills + Done button
        let r1_top = hy + 10.0;
        let r1_bot = hy + 40.0;
        if (r1_top..=r1_bot).contains(&y) {
            let done_l = hx + hw - 92.0;
            let done_r = hx + hw - 12.0;
            if (done_l..=done_r).contains(&x) {
                return OverlayHit::DoneBtn;
            }
            let seg_l = hx + 12.0;
            let seg_w = (done_l - seg_l - 12.0).max(240.0);
            if (seg_l..=seg_l + seg_w).contains(&x) {
                let cell = seg_w / 4.0;
                let idx = ((x - seg_l) / cell).floor().clamp(0.0, 3.0) as usize;
                return OverlayHit::ModeBtn(idx);
            }
        }

        // Row 2: Right-aligned contextual action chips
        let r2_top = hy + 48.0;
        let r2_bot = hy + 76.0;
        if (r2_top..=r2_bot).contains(&y) {
            let center_r = hx + hw - 12.0;
            let center_l = center_r - 58.0;
            if (center_l..=center_r).contains(&x) {
                return OverlayHit::CenterReset;
            }
            let mut cursor_r = center_l - 8.0;
            if edge_available(&st.config) {
                let fw_l = cursor_r - 68.0;
                if (fw_l..=cursor_r).contains(&x) {
                    return OverlayHit::ToggleFullWidth;
                }
                cursor_r = fw_l - 8.0;
            }
            if !st.config.show_icon || st.config.enabled {
                let chip_w = if !st.config.show_icon { 96.0 } else { 72.0 };
                let chip_l = cursor_r - chip_w;
                if (chip_l..=cursor_r).contains(&x) {
                    return OverlayHit::ToggleBarOrIconOnly;
                }
            }
        }
        return OverlayHit::None;
    }

    // 2. Real-desktop top-edge hotzone & live preview handles
    let (zone_l_px, zone_span_px) = st.config.edge_bounds(mon_w_px);
    let zone_l = zone_l_px as f32 / scale;
    let zone_w = zone_span_px as f32 / scale;
    let zone_r = zone_l + zone_w;
    let zone_cx = zone_l + zone_w * 0.5;
    let zone_h_vis = (st.config.edge_height_px as f32 / scale).max(16.0);

    if edge_available(&st.config) {
        // Bottom height resize pill
        if (zone_cx - 28.0..=zone_cx + 28.0).contains(&x)
            && (zone_h_vis - 4.0..=zone_h_vis + 14.0).contains(&y)
        {
            return OverlayHit::ResizeHeight;
        }
        // Left / right resize handles (inset slightly if full-width so handles stay grabbable!)
        let handle_l = zone_l.max(6.0);
        let handle_r = zone_r.min(mon_w_dip - 6.0);
        if (0.0..=zone_h_vis + 12.0).contains(&y) {
            if (handle_l - 12.0..=handle_l + 12.0).contains(&x) {
                return OverlayHit::ResizeLeft;
            }
            if (handle_r - 12.0..=handle_r + 12.0).contains(&x) {
                return OverlayHit::ResizeRight;
            }
        }
    }

    // Collapsed pill / blue indicator bar / hotzone body -> drag anchor horizontally
    let pill_l = (anchor_dip - 46.0).max(0.0);
    let pill_r = (anchor_dip + 46.0).min(mon_w_dip);
    let on_preview = (pill_l..=pill_r).contains(&x) && (0.0..=54.0).contains(&y);
    let on_zone = edge_available(&st.config)
        && (zone_l..=zone_r).contains(&x)
        && (0.0..=zone_h_vis + 8.0).contains(&y);
    if on_preview || on_zone {
        return OverlayHit::ZoneBody;
    }

    OverlayHit::None
}

fn push_overlay_config(st: &OverlayState) {
    PENDING_TRIGGER_CFG.with(|slot| *slot.borrow_mut() = Some(st.config.clone()));
    unsafe {
        let _ = PostMessageW(
            st.owner_hwnd,
            WM_TRIGGER_OVERLAY_CHANGED,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SETCURSOR => {
            let cursor_id = OVERLAY_WIN.with(|slot| {
                let borrow = slot.borrow();
                let Some(ref st) = *borrow else {
                    return IDC_ARROW;
                };
                match st.drag {
                    DragMode::MoveAnchor => IDC_SIZEALL,
                    DragMode::ResizeWidth => IDC_SIZEWE,
                    DragMode::ResizeHeight => IDC_SIZENS,
                    DragMode::None => match st.hover {
                        OverlayHit::ResizeLeft | OverlayHit::ResizeRight => IDC_SIZEWE,
                        OverlayHit::ResizeHeight => IDC_SIZENS,
                        OverlayHit::ZoneBody => IDC_SIZEALL,
                        OverlayHit::ModeBtn(_)
                        | OverlayHit::ToggleBarOrIconOnly
                        | OverlayHit::ToggleFullWidth
                        | OverlayHit::CenterReset
                        | OverlayHit::DoneBtn => IDC_HAND,
                        OverlayHit::None => IDC_ARROW,
                    },
                }
            });
            if let Ok(cur) = LoadCursorW(None, cursor_id) {
                SetCursor(cur);
            }
            LRESULT(1)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 || vk == VK_RETURN.0 {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            if vk == VK_LEFT.0 || vk == VK_RIGHT.0 {
                OVERLAY_WIN.with(|slot| {
                    if let Some(ref mut st) = *slot.borrow_mut() {
                        let delta = if vk == VK_LEFT.0 { -2 } else { 2 };
                        st.config.anchor_percent = (st.config.anchor_percent + delta).clamp(5, 95);
                        push_overlay_config(st);
                        render_overlay(st);
                    }
                });
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let scale = overlay_dpi_scale(hwnd);
            let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
            let mut should_close = false;
            OVERLAY_WIN.with(|slot| {
                if let Some(ref mut st) = *slot.borrow_mut() {
                    let hit = hit_test_overlay(st, x, y, scale);
                    st.hover = hit;
                    match hit {
                        OverlayHit::DoneBtn => {
                            should_close = true;
                        }
                        OverlayHit::ModeBtn(idx) => {
                            apply_mode(&mut st.config, idx);
                            push_overlay_config(st);
                            render_overlay(st);
                        }
                        OverlayHit::ToggleBarOrIconOnly => {
                            if !st.config.show_icon {
                                st.config.show_edge_bar = !st.config.show_edge_bar;
                            } else {
                                st.config.icon_only = !st.config.icon_only;
                            }
                            push_overlay_config(st);
                            render_overlay(st);
                        }
                        OverlayHit::ToggleFullWidth => {
                            st.config.edge_width_px = if st.config.edge_width_px == 0 { 240 } else { 0 };
                            push_overlay_config(st);
                            render_overlay(st);
                        }
                        OverlayHit::CenterReset => {
                            st.config.anchor_percent = 50;
                            push_overlay_config(st);
                            render_overlay(st);
                        }
                        OverlayHit::ZoneBody => {
                            st.drag = DragMode::MoveAnchor;
                            SetCapture(hwnd);
                            render_overlay(st);
                        }
                        OverlayHit::ResizeLeft | OverlayHit::ResizeRight => {
                            st.drag = DragMode::ResizeWidth;
                            SetCapture(hwnd);
                            render_overlay(st);
                        }
                        OverlayHit::ResizeHeight => {
                            st.drag = DragMode::ResizeHeight;
                            SetCapture(hwnd);
                            render_overlay(st);
                        }
                        OverlayHit::None => {}
                    }
                }
            });
            if should_close {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let scale = overlay_dpi_scale(hwnd);
            let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
            OVERLAY_WIN.with(|slot| {
                if let Some(ref mut st) = *slot.borrow_mut() {
                    let mon_w_px = (st.monitor.right - st.monitor.left).max(1);
                    let mon_w_dip = mon_w_px as f32 / scale;
                    match st.drag {
                        DragMode::MoveAnchor => {
                            let mut pct = ((x / mon_w_dip) * 100.0).round() as i32;
                            pct = pct.clamp(5, 95);
                            if (pct - 50).abs() <= 2 {
                                pct = 50;
                            }
                            if st.config.anchor_percent != pct {
                                st.config.anchor_percent = pct;
                                push_overlay_config(st);
                                render_overlay(st);
                            }
                        }
                        DragMode::ResizeWidth => {
                            let anchor_px = st.config.anchor(mon_w_px) as f32;
                            let cursor_px = x * scale;
                            let raw_span = ((cursor_px - anchor_px).abs() * 2.0).round() as i32;
                            let next_w = if raw_span >= mon_w_px - 32 {
                                0
                            } else {
                                ((raw_span.clamp(80, mon_w_px) + 5) / 10) * 10
                            };
                            if st.config.edge_width_px != next_w {
                                st.config.edge_width_px = next_w;
                                push_overlay_config(st);
                                render_overlay(st);
                            }
                        }
                        DragMode::ResizeHeight => {
                            let next_h = (y * scale).round().clamp(2.0, 24.0) as i32;
                            if st.config.edge_height_px != next_h {
                                st.config.edge_height_px = next_h;
                                push_overlay_config(st);
                                render_overlay(st);
                            }
                        }
                        DragMode::None => {
                            let next_hover = hit_test_overlay(st, x, y, scale);
                            if next_hover != st.hover {
                                st.hover = next_hover;
                                render_overlay(st);
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            OVERLAY_WIN.with(|slot| {
                if let Some(ref mut st) = *slot.borrow_mut() {
                    if st.drag != DragMode::None {
                        st.drag = DragMode::None;
                        let _ = ReleaseCapture();
                        push_overlay_config(st);
                        render_overlay(st);
                    }
                }
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let mut owner = HWND::default();
            OVERLAY_WIN.with(|slot| {
                if let Some(st) = slot.borrow_mut().take() {
                    owner = st.owner_hwnd;
                    if let Some(ref d2d) = st.d2d {
                        icons::release_factory_cache(&d2d.d2d_factory);
                    }
                }
            });
            if !owner.0.is_null() {
                let _ = PostMessageW(owner, WM_TRIGGER_OVERLAY_CLOSED, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn c(rgba: [f32; 4]) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: rgba[0],
        g: rgba[1],
        b: rgba[2],
        a: rgba[3],
    }
}

unsafe fn mk_brush(rt: &ID2D1RenderTarget, rgba: [f32; 4]) -> Option<ID2D1SolidColorBrush> {
    rt.CreateSolidColorBrush(&c(rgba), None).ok()
}

unsafe fn draw_str(
    rt: &ID2D1RenderTarget,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: D2D_RECT_F,
    brush: &ID2D1SolidColorBrush,
) {
    let w: Vec<u16> = OsStr::new(text).encode_wide().collect();
    rt.DrawText(
        &w,
        fmt,
        &rect,
        brush,
        windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
    );
}

fn render_overlay(st: &mut OverlayState) {
    let scale = overlay_dpi_scale(st.hwnd);
    let mon_w_px = (st.monitor.right - st.monitor.left).max(640);
    let mon_w_dip = mon_w_px as f32 / scale;
    let ph_px = (OVERLAY_H_DIP * scale).round() as i32;

    let anchor_px = st.config.anchor(mon_w_px);
    let anchor_dip = anchor_px as f32 / scale;
    let (hx, hy, hw, hh) = hud_rect(mon_w_dip, anchor_dip);

    let Some(ref mut d2d) = st.d2d else {
        return;
    };
    if d2d.surface.ensure_size(mon_w_px, ph_px, scale).is_err() {
        return;
    }

    let hud_shadow = ShadowSpec {
        x: hx,
        y: hy,
        w: hw,
        h: hh,
        radius: UiRadius::PANEL,
        offset_y: 8.0,
        sigma: 11.0,
        max_alpha: if st.dark_mode { 0.42 } else { 0.22 },
        contact: true,
        cutout_interior: false,
    };
    let pill_shadow = if st.config.show_icon {
        let px = (anchor_dip - 32.0).clamp(8.0, (mon_w_dip - 72.0).max(8.0));
        Some(ShadowSpec {
            x: px,
            y: 14.0,
            w: 64.0,
            h: 32.0,
            radius: UiRadius::pill(32.0),
            offset_y: 3.5,
            sigma: 5.5,
            max_alpha: if st.dark_mode { 0.34 } else { 0.18 },
            contact: true,
            cutout_interior: false,
        })
    } else {
        None
    };
    d2d.surface.prepare_frame_shadows([Some(hud_shadow), pill_shadow]);

    let pal = if st.dark_mode {
        ThemePalette::OBSIDIAN
    } else {
        ThemePalette::LIGHT
    };
    let rt: ID2D1RenderTarget = d2d.surface.rt.clone().into();
    d2d.typo.apply_render_target_tuning(&rt, st.dark_mode);
    let stroke = d2d.round_stroke.as_ref();

    unsafe {
        rt.BeginDraw();

        let Some(b_bg) = mk_brush(&rt, pal.island_bg) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_border) = mk_brush(&rt, pal.island_border) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_ink1) = mk_brush(&rt, pal.ink_primary) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_ink2) = mk_brush(&rt, pal.ink_secondary) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_sel) = mk_brush(&rt, pal.row_selected) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_hov) = mk_brush(&rt, pal.btn_hover) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_accent) = mk_brush(&rt, pal.accent) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_white) = mk_brush(&rt, [1.0, 1.0, 1.0, 1.0]) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let b_zone_fill = mk_brush(&rt, [pal.accent[0], pal.accent[1], pal.accent[2], 0.22])
            .unwrap_or_else(|| b_accent.clone());
        let b_zone_strong = mk_brush(&rt, [pal.accent[0], pal.accent[1], pal.accent[2], 0.42])
            .unwrap_or_else(|| b_accent.clone());
        let b_zone_stroke = mk_brush(&rt, [pal.accent[0], pal.accent[1], pal.accent[2], 0.90])
            .unwrap_or_else(|| b_accent.clone());
        let b_guide = mk_brush(&rt, [pal.accent[0], pal.accent[1], pal.accent[2], 0.45])
            .unwrap_or_else(|| b_accent.clone());

        // Subtle center snap guide tick while dragging anchor
        if st.drag == DragMode::MoveAnchor {
            let mid = mon_w_dip * 0.5;
            rt.DrawLine(
                D2D_POINT_2F { x: mid, y: 0.0 },
                D2D_POINT_2F { x: mid, y: 58.0 },
                &b_guide,
                1.0,
                None,
            );
        }

        // 1. Real 1:1 Desktop Top-Edge Trigger Zone Box
        if edge_available(&st.config) {
            let (zone_l_px, zone_span_px) = st.config.edge_bounds(mon_w_px);
            let zl = zone_l_px as f32 / scale;
            let zw = zone_span_px as f32 / scale;
            let zr = zl + zw;
            let zcx = zl + zw * 0.5;
            let actual_h = (st.config.edge_height_px as f32 / scale).max(2.0);
            let vis_h = actual_h.max(14.0);

            // Soft translucent bounding halo for easy grabbing
            let vis_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: zl + 0.5,
                    top: 0.0,
                    right: (zr - 0.5).max(zl + 4.0),
                    bottom: vis_h,
                },
                radiusX: 6.0,
                radiusY: 6.0,
            };
            rt.FillRoundedRectangle(&vis_rr, &b_zone_fill);
            rt.DrawRoundedRectangle(&vis_rr, &b_zone_stroke, 1.5, stroke);

            // Exact pixel-accurate top-edge trigger strip
            let exact_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: zl + 1.0,
                    top: 0.0,
                    right: (zr - 1.0).max(zl + 3.0),
                    bottom: actual_h,
                },
                radiusX: 2.0,
                radiusY: 2.0,
            };
            rt.FillRoundedRectangle(&exact_rr, &b_zone_strong);

            // Left & Right draggable width handles
            let handle_l = zl.max(6.0);
            let handle_r = zr.min(mon_w_dip - 6.0);
            for (hx_pos, is_hot) in [
                (
                    handle_l,
                    matches!(st.hover, OverlayHit::ResizeLeft) || st.drag == DragMode::ResizeWidth,
                ),
                (
                    handle_r,
                    matches!(st.hover, OverlayHit::ResizeRight) || st.drag == DragMode::ResizeWidth,
                ),
            ] {
                let h_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: hx_pos - 3.5,
                        top: 3.0,
                        right: hx_pos + 3.5,
                        bottom: (vis_h - 1.0).max(16.0),
                    },
                    radiusX: 3.5,
                    radiusY: 3.5,
                };
                rt.FillRoundedRectangle(&h_rr, if is_hot { &b_white } else { &b_accent });
                rt.DrawRoundedRectangle(&h_rr, &b_accent, 1.2, stroke);
            }

            // Bottom draggable height grip pill
            let h_hot =
                matches!(st.hover, OverlayHit::ResizeHeight) || st.drag == DragMode::ResizeHeight;
            let grip_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: zcx - 18.0,
                    top: vis_h - 2.5,
                    right: zcx + 18.0,
                    bottom: vis_h + 4.5,
                },
                radiusX: 3.5,
                radiusY: 3.5,
            };
            rt.FillRoundedRectangle(&grip_rr, if h_hot { &b_white } else { &b_accent });
            rt.DrawRoundedRectangle(&grip_rr, &b_accent, 1.2, stroke);
        }

        // 2. Live Collapsed State Preview right at anchor position
        if st.config.show_icon {
            let px = (anchor_dip - 32.0).clamp(8.0, (mon_w_dip - 72.0).max(8.0));
            let pill_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: px,
                    top: 14.0,
                    right: px + 64.0,
                    bottom: 46.0,
                },
                radiusX: 16.0,
                radiusY: 16.0,
            };
            rt.FillRoundedRectangle(&pill_rr, &b_bg);
            rt.DrawRoundedRectangle(&pill_rr, &b_border, 1.0, stroke);
            icons::draw_brand_mark(&rt, px + 24.0, 22.0, &b_ink1, &b_accent, &b_ink2, stroke);
        } else if st.config.show_edge_bar {
            let base_w = if st.config.edge_width_px <= 0 {
                68.0
            } else {
                ((st.config.edge_width_px as f32 / scale) * 0.52).clamp(44.0, 82.0)
            };
            let bx = (anchor_dip - base_w * 0.5).clamp(8.0, (mon_w_dip - base_w - 8.0).max(8.0));
            // Glow halo + luminous blue top indicator bar
            if let Some(b_glow) = mk_brush(&rt, [pal.accent[0], pal.accent[1], pal.accent[2], 0.30])
            {
                let g_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: bx - 5.0,
                        top: 0.5,
                        right: bx + base_w + 5.0,
                        bottom: 8.5,
                    },
                    radiusX: 4.0,
                    radiusY: 4.0,
                };
                rt.FillRoundedRectangle(&g_rr, &b_glow);
            }
            let bar_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: bx,
                    top: 2.0,
                    right: bx + base_w,
                    bottom: 6.2,
                },
                radiusX: 2.1,
                radiusY: 2.1,
            };
            rt.FillRoundedRectangle(&bar_rr, &b_accent);
        }

        // 3. Floating Glass Control HUD
        let hud_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: hx,
                top: hy,
                right: hx + hw,
                bottom: hy + hh,
            },
            radiusX: UiRadius::PANEL,
            radiusY: UiRadius::PANEL,
        };
        rt.FillRoundedRectangle(&hud_rr, &b_bg);
        rt.DrawRoundedRectangle(&hud_rr, &b_border, 1.0, stroke);

        // Row 1: Mode segmented control + Done primary button
        let done_l = hx + hw - 92.0;
        let done_r = hx + hw - 12.0;
        let seg_l = hx + 12.0;
        let seg_w = (done_l - seg_l - 12.0).max(240.0);
        let seg_bg = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: seg_l,
                top: hy + 10.0,
                right: seg_l + seg_w,
                bottom: hy + 40.0,
            },
            radiusX: UiRadius::CONTROL,
            radiusY: UiRadius::CONTROL,
        };
        rt.FillRoundedRectangle(&seg_bg, &b_sel);

        let cur_mode = mode_index(&st.config);
        let labels = ["隐藏悬停", "显示悬停", "显示点击", "仅快捷键"];
        let cell_w = seg_w / 4.0;
        for (i, label) in labels.iter().enumerate() {
            let cl = seg_l + i as f32 * cell_w + 2.0;
            let cr = seg_l + (i + 1) as f32 * cell_w - 2.0;
            let is_sel = i == cur_mode;
            let is_hov = st.hover == OverlayHit::ModeBtn(i);
            if is_sel || is_hov {
                let pill = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cl,
                        top: hy + 12.0,
                        right: cr,
                        bottom: hy + 38.0,
                    },
                    radiusX: UiRadius::CONTROL_INNER,
                    radiusY: UiRadius::CONTROL_INNER,
                };
                rt.FillRoundedRectangle(&pill, if is_sel { &b_accent } else { &b_hov });
            }
            draw_str(
                &rt,
                &d2d.font_seg,
                label,
                D2D_RECT_F {
                    left: cl,
                    top: hy + 10.0,
                    right: cr,
                    bottom: hy + 40.0,
                },
                if is_sel { &b_white } else { &b_ink1 },
            );
        }

        // Done button
        let done_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: done_l,
                top: hy + 10.0,
                right: done_r,
                bottom: hy + 40.0,
            },
            radiusX: UiRadius::CONTROL,
            radiusY: UiRadius::CONTROL,
        };
        rt.FillRoundedRectangle(&done_rr, &b_accent);
        draw_str(
            &rt,
            &d2d.font_seg,
            "完成 (Esc)",
            done_rr.rect,
            &b_white,
        );

        // Row 2: Live readout on left + contextual chips on right
        let width_desc = if !st.config.enabled {
            "边缘关闭".to_string()
        } else if st.config.show_icon && st.config.icon_only {
            "仅图标".to_string()
        } else if st.config.edge_width_px <= 0 {
            "全宽".to_string()
        } else {
            format!("宽 {}px", st.config.edge_width_px)
        };
        let readout = if edge_available(&st.config) {
            format!(
                "拖动顶边蓝框调整 · 位置 {}% · {} · 高 {}px",
                st.config.anchor_percent, width_desc, st.config.edge_height_px
            )
        } else {
            format!("拖动顶部预览定位 · 位置 {}% · {}", st.config.anchor_percent, width_desc)
        };
        draw_str(
            &rt,
            &d2d.font_small,
            &readout,
            D2D_RECT_F {
                left: hx + 14.0,
                top: hy + 48.0,
                right: hx + hw - 244.0,
                bottom: hy + 76.0,
            },
            &b_ink2,
        );

        let draw_chip = |l: f32, r: f32, label: &str, active: bool, hovered: bool| {
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: l,
                    top: hy + 50.0,
                    right: r,
                    bottom: hy + 74.0,
                },
                radiusX: UiRadius::CONTROL,
                radiusY: UiRadius::CONTROL,
            };
            rt.FillRoundedRectangle(
                &rr,
                if active {
                    &b_accent
                } else if hovered {
                    &b_hov
                } else {
                    &b_sel
                },
            );
            draw_str(
                &rt,
                &d2d.font_seg,
                label,
                rr.rect,
                if active { &b_white } else { &b_ink1 },
            );
        };

        let center_r = hx + hw - 12.0;
        let center_l = center_r - 58.0;
        draw_chip(
            center_l,
            center_r,
            "居中",
            false,
            st.hover == OverlayHit::CenterReset,
        );

        let mut cursor_r = center_l - 8.0;
        if edge_available(&st.config) {
            let fw_l = cursor_r - 68.0;
            draw_chip(
                fw_l,
                cursor_r,
                "全宽",
                st.config.edge_width_px <= 0,
                st.hover == OverlayHit::ToggleFullWidth,
            );
            cursor_r = fw_l - 8.0;
        }
        if !st.config.show_icon {
            let chip_l = cursor_r - 96.0;
            draw_chip(
                chip_l,
                cursor_r,
                if st.config.show_edge_bar {
                    "蓝条提示: 开"
                } else {
                    "蓝条提示: 关"
                },
                st.config.show_edge_bar,
                st.hover == OverlayHit::ToggleBarOrIconOnly,
            );
        } else if st.config.enabled {
            let chip_l = cursor_r - 72.0;
            draw_chip(
                chip_l,
                cursor_r,
                "仅图标",
                st.config.icon_only,
                st.hover == OverlayHit::ToggleBarOrIconOnly,
            );
        }

        let _ = rt.EndDraw(None, None);
    }

    let _ = d2d
        .surface
        .present(st.hwnd, st.monitor.left, st.monitor.top);
}
