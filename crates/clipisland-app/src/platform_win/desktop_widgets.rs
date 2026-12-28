//! Desktop widgets ("desktop tabs"): free-floating, per-pixel-alpha layered cards.
//!
//! Each widget is its own `WS_POPUP` layered window drawn with Direct2D through the shared
//! [`LayeredD2dSurface`] (premultiplied BGRA DIB + cached Gaussian shadow). Widgets never take
//! foreground focus. Configuration lives in `AppConfig::desktop_widgets`; this module only keeps
//! the runtime windows in sync with it.
//!
//! Interaction (when `click_through == false`):
//! - drag the card body to move it;
//! - drag any edge or corner to resize it (size is stored in DIPs);
//! - right-click opens a menu (edit, toggle click-through / layer, add, remove, settings).
//! Geometry is persisted by the owner via [`crate::platform_win::island_window`] helpers.

use crate::platform_win::island_window;
use crate::platform_win::layered_surface::{LayeredD2dSurface, ShadowSpec};
use clipisland_core::config::AppConfig;
use clipisland_core::widgets::{
    hex_to_rgba, DesktopWidgetConfig, WidgetLayer, WIDGET_MAX_HEIGHT, WIDGET_MAX_WIDTH,
    WIDGET_MIN_HEIGHT, WIDGET_MIN_WIDTH,
};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1RenderTarget, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    ScreenToClient,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    FindWindowExW, FindWindowW, GetCursorPos, GetWindowLongPtrW, HWND_BOTTOM,
    HWND_NOTOPMOST, HWND_TOPMOST, KillTimer, LoadCursorW, LoadIconW, MA_NOACTIVATE, MF_SEPARATOR,
    MF_STRING, IDC_ARROW, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE,
    RegisterClassW, SetCursor, SetForegroundWindow,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TrackPopupMenu, GWLP_USERDATA,
    GWL_EXSTYLE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SW_SHOWNOACTIVATE, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_CAPTURECHANGED, WM_DPICHANGED,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCDESTROY,
    WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

/// Logical DIPs of shadow margin around the card inside each layered window.
pub const SHADOW_PAD_X: f32 = 32.0;
pub const SHADOW_PAD_TOP: f32 = 14.0;
pub const SHADOW_PAD_BOTTOM: f32 = 44.0;

const WIDGET_CLASS: PCWSTR = w!("ClipIslandDesktopWidgetClass");
const TIMER_ZORDER: usize = 0x51;
const EDGE_DIP: f32 = 7.0;

const MENU_EDIT: usize = 0x101;
const MENU_TOGGLE_THROUGH: usize = 0x102;
const MENU_TOGGLE_LAYER: usize = 0x103;
const MENU_ADD: usize = 0x104;
const MENU_REMOVE: usize = 0x105;
const MENU_SETTINGS: usize = 0x106;

struct WidgetSurface {
    _factory: ID2D1Factory,
    dwrite: IDWriteFactory,
    surface: LayeredD2dSurface,
}

#[derive(Clone, Copy)]
enum DragKind {
    Move,
    Resize { left: bool, right: bool, top: bool, bottom: bool },
}

struct DragState {
    kind: DragKind,
    start_cursor: POINT,
    start_cfg: DesktopWidgetConfig,
}

struct WidgetCtx {
    id: String,
    hwnd: HWND,
    cfg: DesktopWidgetConfig,
    low_power: bool,
    dpi: f32,
    surface: Option<WidgetSurface>,
    drag: Option<DragState>,
    rendered: bool,
    shown: bool,
    zorder_applied: bool,
    timer_on: bool,
}

struct WidgetEntry {
    id: String,
    hwnd: HWND,
}

struct WidgetManager {
    owner: Option<HWND>,
    windows: Vec<WidgetEntry>,
}

thread_local! {
    static MANAGER: RefCell<WidgetManager> = const { RefCell::new(WidgetManager { owner: None, windows: Vec::new() }) };
}

/// Creates/destroys/updates widget windows so they match `app.desktop_widgets`.
/// Safe to call repeatedly; unchanged widgets are left untouched.
pub fn sync(app: &AppConfig) {
    let _ = MANAGER.try_with(|cell| {
        let Ok(mut mgr) = cell.try_borrow_mut() else {
            return;
        };
        let Some(_owner) = mgr.owner else {
            return;
        };
        let cfg = &app.desktop_widgets;
        if !cfg.enabled {
            let stale: Vec<HWND> = mgr.windows.drain(..).map(|e| e.hwnd).collect();
            for hwnd in stale {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            return;
        }
        let keep: Vec<&str> = cfg.widgets.iter().map(|w| w.id.as_str()).collect();
        let mut removed: Vec<HWND> = Vec::new();
        mgr.windows.retain(|entry| {
            if keep.iter().any(|id| *id == entry.id) {
                true
            } else {
                removed.push(entry.hwnd);
                false
            }
        });
        for hwnd in removed {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        for widget in &cfg.widgets {
            if let Some(entry) = mgr.windows.iter().find(|e| e.id == widget.id) {
                unsafe {
                    if let Some(ctx) = ctx_mut(entry.hwnd) {
                        ctx.apply(widget, app.performance.low_power);
                    }
                }
            } else {
                let created = unsafe { create_widget(widget, app.performance.low_power) };
                if let Some(hwnd) = created {
                    mgr.windows.push(WidgetEntry {
                        id: widget.id.clone(),
                        hwnd,
                    });
                }
            }
        }
    });
}

/// Registers the owner window (the main ClipIsland window) and creates configured widgets.
pub fn init(owner: HWND, app: &AppConfig) {
    MANAGER.with(|cell| {
        let mut mgr = cell.borrow_mut();
        mgr.owner = Some(owner);
    });
    sync(app);
}

/// Destroys every widget window (called before the application exits).
pub fn shutdown() {
    let _ = MANAGER.try_with(|cell| {
        if let Ok(mut mgr) = cell.try_borrow_mut() {
            mgr.owner = None;
            let stale: Vec<HWND> = mgr.windows.drain(..).map(|e| e.hwnd).collect();
            for hwnd in stale {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
    });
}

unsafe fn ctx_mut(hwnd: HWND) -> Option<&'static mut WidgetCtx> {
    if hwnd.is_invalid() {
        return None;
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WidgetCtx;
    if ptr.is_null() {
        None
    } else {
        Some(&mut *ptr)
    }
}

fn scale_of(hwnd: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        1.0
    } else {
        dpi as f32 / 96.0
    }
}

impl WidgetCtx {
    fn surface_dims_px(&self) -> (i32, i32) {
        let card_w = (self.cfg.width as f32 * self.dpi).round() as i32;
        let card_h = (self.cfg.height as f32 * self.dpi).round() as i32;
        let pad_x = (SHADOW_PAD_X * self.dpi).round() as i32;
        let pad_y = ((SHADOW_PAD_TOP + SHADOW_PAD_BOTTOM) * self.dpi).round() as i32;
        (card_w + pad_x * 2, card_h + pad_y)
    }

    fn dst_px(&self) -> (i32, i32) {
        let off_x = (SHADOW_PAD_X * self.dpi).round() as i32;
        let off_y = (SHADOW_PAD_TOP * self.dpi).round() as i32;
        (self.cfg.x - off_x, self.cfg.y - off_y)
    }

    fn ensure_surface(&mut self) {
        if self.surface.is_some() {
            return;
        }
        let (w, h) = self.surface_dims_px();
        let created = (|| -> windows::core::Result<WidgetSurface> {
            let factory: ID2D1Factory =
                unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }?;
            let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }?;
            let surface = LayeredD2dSurface::new(&factory, w.max(1), h.max(1))?;
            Ok(WidgetSurface {
                _factory: factory,
                dwrite,
                surface,
            })
        })();
        self.surface = created.ok();
    }

    fn apply(&mut self, cfg: &DesktopWidgetConfig, low_power: bool) {
        let old_low = self.low_power;
        let old_layer = self.cfg.layer;
        let old_through = self.cfg.click_through;
        let changed = &self.cfg != cfg;
        self.cfg = cfg.clone();
        self.low_power = low_power;
        let dpi = scale_of(self.hwnd);
        let dpi_changed = (dpi - self.dpi).abs() > 0.001;
        self.dpi = dpi;

        unsafe {
            let style = widget_ex_style(&self.cfg);
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, (style.0 as isize) as isize);
        }

        if changed || dpi_changed || old_low != low_power || !self.rendered {
            self.render();
        }
        if !self.shown {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            self.shown = true;
            self.zorder_applied = false;
        }
        if !self.zorder_applied || changed || old_layer != self.cfg.layer || old_through != self.cfg.click_through {
            self.apply_z_order();
            self.zorder_applied = true;
        }
        let want_timer = self.cfg.layer == WidgetLayer::Desktop;
        if want_timer != self.timer_on {
            unsafe {
                if want_timer {
                    let _ = SetTimer(self.hwnd, TIMER_ZORDER, 2500, None);
                } else {
                    let _ = KillTimer(self.hwnd, TIMER_ZORDER);
                }
            }
            self.timer_on = want_timer;
        }
    }

    fn apply_z_order(&self) {
        unsafe {
            match self.cfg.layer {
                WidgetLayer::TopMost => {
                    let _ = SetWindowPos(
                        self.hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
                WidgetLayer::Desktop => {
                    let _ = SetWindowPos(
                        self.hwnd,
                        HWND_NOTOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                    let anchor = desktop_anchor();
                    let _ = SetWindowPos(
                        self.hwnd,
                        anchor,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
            }
        }
    }

    fn render(&mut self) {
        self.ensure_surface();
        let dpi = self.dpi;
        let (w, h) = self.surface_dims_px();
        let Some(ref mut widget_surface) = self.surface else {
            return;
        };
        if widget_surface
            .surface
            .ensure_size(w.max(1), h.max(1), dpi)
            .is_err()
        {
            return;
        }
        let opacity = self.cfg.opacity;
        let shadow = if self.low_power {
            [None, None]
        } else {
            [
                Some(ShadowSpec {
                    x: SHADOW_PAD_X,
                    y: SHADOW_PAD_TOP,
                    w: self.cfg.width as f32,
                    h: self.cfg.height as f32,
                    radius: self.cfg.corner_radius as f32,
                    offset_y: 6.0,
                    sigma: 10.0,
                    max_alpha: 0.36 * opacity,
                }),
                None,
            ]
        };
        widget_surface.surface.prepare_frame_shadows(shadow);
        let rt: ID2D1RenderTarget = widget_surface.surface.rt.clone().into();
        let (dst_x, dst_y) = {
            let off_x = (SHADOW_PAD_X * dpi).round() as i32;
            let off_y = (SHADOW_PAD_TOP * dpi).round() as i32;
            (self.cfg.x - off_x, self.cfg.y - off_y)
        };

        let card_w = self.cfg.width as f32;
        let card_h = self.cfg.height as f32;
        let radius = (self.cfg.corner_radius as f32)
            .min(card_w * 0.5)
            .min(card_h * 0.5)
            .max(0.0);
        let panel = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: SHADOW_PAD_X,
                top: SHADOW_PAD_TOP,
                right: SHADOW_PAD_X + card_w,
                bottom: SHADOW_PAD_TOP + card_h,
            },
            radiusX: radius,
            radiusY: radius,
        };
        let pad_x = 26.0f32.min(card_w * 0.12);
        let content_left = SHADOW_PAD_X + pad_x;
        let content_right = SHADOW_PAD_X + card_w - pad_x;
        let title = self.cfg.title.trim();
        let title_color = hex_to_rgba(&self.cfg.title_color, [0.76, 0.78, 0.82], opacity);
        let text_color = hex_to_rgba(&self.cfg.text_color, [0.96, 0.96, 0.97], opacity);
        let accent_color = hex_to_rgba(&self.cfg.accent_color, [0.37, 0.89, 0.63], opacity);
        let bg_color = hex_to_rgba(&self.cfg.bg_color, [0.17, 0.18, 0.19], opacity);
        let border_color = [1.0f32, 1.0, 1.0, 0.08 * opacity];

        unsafe {
            rt.BeginDraw();
            if let Ok(b_bg) = rt.CreateSolidColorBrush(&solid(bg_color), None) {
                rt.FillRoundedRectangle(&panel, &b_bg);
            }
            if let Ok(b_border) = rt.CreateSolidColorBrush(&solid(border_color), None) {
                rt.DrawRoundedRectangle(&panel, &b_border, 1.0, None);
            }

            let mut text_top = SHADOW_PAD_TOP + 22.0;
            if !title.is_empty() {
                if let Ok(b_accent) = rt.CreateSolidColorBrush(&solid(accent_color), None) {
                    let bar = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: content_left,
                            top: SHADOW_PAD_TOP + 22.0,
                            right: content_left + 18.0,
                            bottom: SHADOW_PAD_TOP + 25.0,
                        },
                        radiusX: 1.5,
                        radiusY: 1.5,
                    };
                    rt.FillRoundedRectangle(&bar, &b_accent);
                }
                let title_top = SHADOW_PAD_TOP + 30.0;
                if let Ok(fmt) = widget_surface.dwrite.CreateTextFormat(
                    w!("Microsoft YaHei UI"),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    self.cfg.title_size,
                    w!("zh-CN"),
                ) {
                    let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                    let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                    let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                    if let Ok(b_title) = rt.CreateSolidColorBrush(&solid(title_color), None) {
                        let rect = D2D_RECT_F {
                            left: content_left,
                            top: title_top,
                            right: content_right,
                            bottom: title_top + self.cfg.title_size * 1.5,
                        };
                        draw_text(&rt, &fmt, title, rect, &b_title);
                    }
                }
                text_top = title_top + self.cfg.title_size * 1.55 + 8.0;
            }

            let body_bottom = SHADOW_PAD_TOP + card_h - 20.0;
            if body_bottom > text_top + 6.0 && !self.cfg.body.is_empty() {
                if let Ok(fmt) = widget_surface.dwrite.CreateTextFormat(
                    w!("Microsoft YaHei UI"),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    self.cfg.body_size,
                    w!("zh-CN"),
                ) {
                    let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
                    let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                    let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                    if let Ok(b_text) = rt.CreateSolidColorBrush(&solid(text_color), None) {
                        let rect = D2D_RECT_F {
                            left: content_left,
                            top: text_top,
                            right: content_right,
                            bottom: body_bottom,
                        };
                        draw_text(&rt, &fmt, &self.cfg.body, rect, &b_text);
                    }
                }
            }
            let _ = rt.EndDraw(None, None);
        }

        widget_surface.surface.present(self.hwnd, dst_x, dst_y);
        self.rendered = true;
    }
}

fn solid(rgba: [f32; 4]) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: rgba[0],
        g: rgba[1],
        b: rgba[2],
        a: rgba[3],
    }
}

fn widget_ex_style(cfg: &DesktopWidgetConfig) -> windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE {
    let mut style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    if cfg.click_through {
        style |= WS_EX_TRANSPARENT;
    }
    if cfg.layer == WidgetLayer::TopMost {
        style |= WS_EX_TOPMOST;
    }
    style
}

unsafe fn desktop_anchor() -> HWND {
    if let Ok(progman) = FindWindowW(w!("Progman"), PCWSTR::null()) {
        if FindWindowExW(Some(&progman), None, w!("SHELLDLL_DefView"), PCWSTR::null()).is_ok() {
            return progman;
        }
        // Wallpaper slideshow / third-party wallpaper hosts can move the icon view into a
        // WorkerW window: use that one when present.
        let mut worker = HWND::default();
        loop {
            match FindWindowExW(None, Some(&worker), w!("WorkerW"), PCWSTR::null()) {
                Ok(next) if !next.is_invalid() => {
                    worker = next;
                    if FindWindowExW(Some(&worker), None, w!("SHELLDLL_DefView"), PCWSTR::null()).is_ok() {
                        return worker;
                    }
                }
                _ => break,
            }
        }
        return progman;
    }
    HWND_BOTTOM
}

unsafe fn create_widget(cfg: &DesktopWidgetConfig, low_power: bool) -> Option<HWND> {
    let hinst = GetModuleHandleW(None).ok()?;
    let app_icon = LoadIconW(hinst, PCWSTR(1 as *const u16)).unwrap_or_default();
    let wc = WNDCLASSW {
        lpfnWndProc: Some(widget_wnd_proc),
        hInstance: hinst.into(),
        hIcon: app_icon,
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        lpszClassName: WIDGET_CLASS,
        ..Default::default()
    };
    let _ = RegisterClassW(&wc);

    let hwnd = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        WIDGET_CLASS,
        w!("布吉岛桌面页签"),
        WS_POPUP,
        0,
        0,
        10,
        10,
        None,
        None,
        hinst,
        None,
    )
    .ok()?;

    let dpi = scale_of(hwnd);
    let ctx = Box::new(WidgetCtx {
        id: cfg.id.clone(),
        hwnd,
        cfg: cfg.clone(),
        low_power,
        dpi,
        surface: None,
        drag: None,
        rendered: false,
        shown: false,
        zorder_applied: false,
        timer_on: false,
    });
    let raw = Box::into_raw(ctx);
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
    if let Some(ctx) = ctx_mut(hwnd) {
        ctx.apply(cfg, low_power);
    }
    Some(hwnd)
}

/// Converts a mouse client position (physical px from `lparam`) into card-local DIPs.
fn card_local_dip(ctx: &WidgetCtx, lparam: LPARAM) -> (f32, f32) {
    let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
    let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    (
        x_px / ctx.dpi - SHADOW_PAD_X,
        y_px / ctx.dpi - SHADOW_PAD_TOP,
    )
}

fn edge_flags(cfg: &DesktopWidgetConfig, lx: f32, ly: f32) -> (bool, bool, bool, bool) {
    if lx < 0.0 || ly < 0.0 || lx > cfg.width as f32 || ly > cfg.height as f32 {
        return (false, false, false, false);
    }
    (
        lx <= EDGE_DIP,
        lx >= cfg.width as f32 - EDGE_DIP,
        ly <= EDGE_DIP,
        ly >= cfg.height as f32 - EDGE_DIP,
    )
}

fn cursor_for_hit(lx: f32, ly: f32, cfg: &DesktopWidgetConfig) -> PCWSTR {
    let (left, right, top, bottom) = edge_flags(cfg, lx, ly);
    if (left && top) || (right && bottom) {
        IDC_SIZENWSE
    } else if (right && top) || (left && bottom) {
        IDC_SIZENESW
    } else if left || right {
        IDC_SIZEWE
    } else if top || bottom {
        IDC_SIZENS
    } else if lx >= 0.0 && ly >= 0.0 && lx <= cfg.width as f32 && ly <= cfg.height as f32 {
        IDC_SIZEALL
    } else {
        IDC_ARROW
    }
}

fn apply_cursor(ctx: &WidgetCtx) {
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            let _ = ScreenToClient(ctx.hwnd, &mut pt);
            let lx = pt.x as f32 / ctx.dpi - SHADOW_PAD_X;
            let ly = pt.y as f32 / ctx.dpi - SHADOW_PAD_TOP;
            let id = cursor_for_hit(lx, ly, &ctx.cfg);
            SetCursor(LoadCursorW(None, id).unwrap_or_default());
        }
    }
}

fn begin_drag(ctx: &mut WidgetCtx, lparam: LPARAM) {
    let (lx, ly) = card_local_dip(ctx, lparam);
    let (left, right, top, bottom) = edge_flags(&ctx.cfg, lx, ly);
    let kind = if left || right || top || bottom {
        DragKind::Resize {
            left,
            right,
            top,
            bottom,
        }
    } else if lx >= 0.0 && ly >= 0.0 && lx <= ctx.cfg.width as f32 && ly <= ctx.cfg.height as f32 {
        DragKind::Move
    } else {
        return;
    };
    let mut pt = POINT::default();
    let _ = unsafe { GetCursorPos(&mut pt) };
    ctx.drag = Some(DragState {
        kind,
        start_cursor: pt,
        start_cfg: ctx.cfg.clone(),
    });
    unsafe {
        SetCapture(ctx.hwnd);
    }
}

fn update_drag(ctx: &mut WidgetCtx) {
    let Some(drag) = ctx.drag.as_ref() else {
        return;
    };
    let kind = drag.kind;
    let start_cfg = drag.start_cfg.clone();
    let start_cursor = drag.start_cursor;
    let mut pt = POINT::default();
    unsafe {
        if GetCursorPos(&mut pt).is_err() {
            return;
        }
    }
    let dx = pt.x - start_cursor.x;
    let dy = pt.y - start_cursor.y;
    let dpi = ctx.dpi;

    match kind {
        DragKind::Move => {
            ctx.cfg.x = start_cfg.x + dx;
            ctx.cfg.y = start_cfg.y + dy;
            let (dst_x, dst_y) = ctx.dst_px();
            if let Some(ref surface) = ctx.surface {
                surface.surface.present(ctx.hwnd, dst_x, dst_y);
            }
        }
        DragKind::Resize {
            left,
            right,
            top,
            bottom,
        } => {
            let start_w_px = (start_cfg.width as f32 * dpi).round() as i32;
            let start_h_px = (start_cfg.height as f32 * dpi).round() as i32;
            let min_w_px = (WIDGET_MIN_WIDTH as f32 * dpi).round() as i32;
            let max_w_px = (WIDGET_MAX_WIDTH as f32 * dpi).round() as i32;
            let min_h_px = (WIDGET_MIN_HEIGHT as f32 * dpi).round() as i32;
            let max_h_px = (WIDGET_MAX_HEIGHT as f32 * dpi).round() as i32;

            let mut new_w_px = start_w_px;
            let mut new_h_px = start_h_px;
            if right {
                new_w_px = (start_w_px + dx).clamp(min_w_px, max_w_px);
            }
            if left {
                new_w_px = (start_w_px - dx).clamp(min_w_px, max_w_px);
            }
            if bottom {
                new_h_px = (start_h_px + dy).clamp(min_h_px, max_h_px);
            }
            if top {
                new_h_px = (start_h_px - dy).clamp(min_h_px, max_h_px);
            }
            let new_w_dip = ((new_w_px as f32 / dpi).round() as i32)
                .clamp(WIDGET_MIN_WIDTH, WIDGET_MAX_WIDTH);
            let new_h_dip = ((new_h_px as f32 / dpi).round() as i32)
                .clamp(WIDGET_MIN_HEIGHT, WIDGET_MAX_HEIGHT);
            let actual_w_px = (new_w_dip as f32 * dpi).round() as i32;
            let actual_h_px = (new_h_dip as f32 * dpi).round() as i32;
            let mut new_x = start_cfg.x;
            let mut new_y = start_cfg.y;
            if left {
                new_x = start_cfg.x + (start_w_px - actual_w_px);
            }
            if top {
                new_y = start_cfg.y + (start_h_px - actual_h_px);
            }
            ctx.cfg.x = new_x;
            ctx.cfg.y = new_y;
            ctx.cfg.width = new_w_dip;
            ctx.cfg.height = new_h_dip;
            ctx.render();
        }
    }
}

fn end_drag(ctx: &mut WidgetCtx) -> Option<(String, i32, i32, i32, i32)> {
    let drag = ctx.drag.take();
    unsafe {
        let _ = ReleaseCapture();
    }
    drag.map(|_| {
        (
            ctx.id.clone(),
            ctx.cfg.x,
            ctx.cfg.y,
            ctx.cfg.width,
            ctx.cfg.height,
        )
    })
}

unsafe fn append_menu(menu: windows::Win32::UI::WindowsAndMessaging::HMENU, id: usize, label: &str) {
    let wide: Vec<u16> = OsStr::new(label).encode_wide().chain(Some(0)).collect();
    let _ = AppendMenuW(menu, MF_STRING, id, PCWSTR(wide.as_ptr()));
}

fn show_context_menu(hwnd: HWND) {
    let Some(ctx) = (unsafe { ctx_mut(hwnd) }) else {
        return;
    };
    let id = ctx.id.clone();
    let through = ctx.cfg.click_through;
    let topmost = ctx.cfg.layer == WidgetLayer::TopMost;
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        append_menu(menu, MENU_EDIT, "编辑文字内容…");
        append_menu(
            menu,
            MENU_TOGGLE_THROUGH,
            if through {
                "鼠标穿透：开（点击关闭）"
            } else {
                "鼠标穿透：关（点击开启）"
            },
        );
        append_menu(
            menu,
            MENU_TOGGLE_LAYER,
            if topmost {
                "移到桌面层（被其他窗口遮挡）"
            } else {
                "置顶显示（浮于所有窗口之上）"
            },
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_menu(menu, MENU_ADD, "新增文本页签…");
        append_menu(menu, MENU_REMOVE, "删除此页签");
        append_menu(menu, MENU_SETTINGS, "打开桌面页签设置…");

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | windows::Win32::UI::WindowsAndMessaging::TPM_LEFTALIGN,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        )
        .0 as usize;
        let _ = DestroyMenu(menu);
        if cmd != 0 {
            handle_menu_command(&id, cmd);
        }
    }
}

fn handle_menu_command(id: &str, cmd: usize) {
    match cmd {
        MENU_EDIT => {
            island_window::open_widget_editor_by_id(id);
        }
        MENU_TOGGLE_THROUGH => {
            let _ = island_window::update_desktop_widget(id, |w| {
                w.click_through = !w.click_through;
            });
        }
        MENU_TOGGLE_LAYER => {
            let _ = island_window::update_desktop_widget(id, |w| {
                w.layer = match w.layer {
                    WidgetLayer::TopMost => WidgetLayer::Desktop,
                    WidgetLayer::Desktop => WidgetLayer::TopMost,
                };
            });
        }
        MENU_ADD => {
            island_window::open_widget_editor_by_id("");
        }
        MENU_REMOVE => {
            let _ = island_window::remove_desktop_widget(id);
        }
        MENU_SETTINGS => {
            island_window::open_desktop_settings_from_anywhere();
        }
        _ => {}
    }
}

fn draw_text(
    rt: &ID2D1RenderTarget,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: D2D_RECT_F,
    brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
) {
    let wide: Vec<u16> = OsStr::new(text).encode_wide().collect();
    unsafe {
        rt.DrawText(
            &wide,
            fmt,
            &rect,
            brush,
            windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
}

unsafe extern "system" fn widget_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_NCDESTROY => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WidgetCtx;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if !ptr.is_null() {
                drop(Box::from_raw(ptr));
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if let Some(ctx) = ctx_mut(hwnd) {
                apply_cursor(ctx);
            }
            LRESULT(1)
        }
        WM_LBUTTONDOWN => {
            if let Some(ctx) = ctx_mut(hwnd) {
                begin_drag(ctx, lparam);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some(ctx) = ctx_mut(hwnd) {
                if ctx.drag.is_some() {
                    update_drag(ctx);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let persisted = ctx_mut(hwnd).and_then(end_drag);
            if let Some((id, x, y, w, h)) = persisted {
                if !island_window::persist_widget_geometry(&id, x, y, w, h) {
                    island_window::resync_desktop_widgets();
                }
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            if let Some(ctx) = ctx_mut(hwnd) {
                ctx.drag = None;
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            show_context_menu(hwnd);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if let Some(ctx) = ctx_mut(hwnd) {
                ctx.dpi = scale_of(hwnd);
                ctx.render();
                ctx.apply_z_order();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_ZORDER {
                if let Some(ctx) = ctx_mut(hwnd) {
                    if ctx.cfg.layer == WidgetLayer::Desktop && ctx.shown {
                        ctx.apply_z_order();
                    }
                }
            }
            let _ = lparam;
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Pure geometry test helpers exposed for unit tests.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_hit_zones_cover_corners_edges_and_body() {
        let cfg = DesktopWidgetConfig {
            width: 300,
            height: 160,
            ..Default::default()
        };
        assert_eq!(edge_flags(&cfg, 150.0, 80.0), (false, false, false, false));
        assert_eq!(edge_flags(&cfg, 1.0, 1.0), (true, false, true, false));
        assert_eq!(edge_flags(&cfg, 299.0, 159.0), (false, true, false, true));
        assert_eq!(edge_flags(&cfg, 150.0, 3.0), (false, false, true, false));
        assert_eq!(edge_flags(&cfg, 299.0, 80.0), (false, true, false, false));
        // Shadow margin outside the card never starts a drag/resize.
        assert_eq!(edge_flags(&cfg, -1.0, 80.0), (false, false, false, false));
        assert_eq!(edge_flags(&cfg, 301.0, 80.0), (false, false, false, false));
    }

    #[test]
    fn resize_math_keeps_opposite_edge_anchored() {
        let dpi = 1.25f32;
        let start_w = 360i32;
        let start_x = 500i32;
        let start_w_px = (start_w as f32 * dpi).round() as i32;
        // Drag the left edge 40 px to the right: width shrinks and x moves right.
        let dx = 40i32;
        let new_w_px = (start_w_px - dx).clamp((WIDGET_MIN_WIDTH as f32 * dpi).round() as i32, (WIDGET_MAX_WIDTH as f32 * dpi).round() as i32);
        let new_w_dip = ((new_w_px as f32 / dpi).round() as i32).clamp(WIDGET_MIN_WIDTH, WIDGET_MAX_WIDTH);
        let actual_px = (new_w_dip as f32 * dpi).round() as i32;
        let new_x = start_x + (start_w_px - actual_px);
        let right_edge_before = start_x + start_w_px;
        let right_edge_after = new_x + actual_px;
        assert_eq!(right_edge_before, right_edge_after);
        assert!(new_w_dip < start_w);
    }

    #[test]
    fn widget_ex_style_toggles_click_through_and_topmost() {
        let mut cfg = DesktopWidgetConfig::default();
        let normal = widget_ex_style(&cfg);
        assert!(!normal.contains(WS_EX_TRANSPARENT));
        assert!(normal.contains(WS_EX_TOPMOST));
        cfg.click_through = true;
        cfg.layer = WidgetLayer::Desktop;
        let through = widget_ex_style(&cfg);
        assert!(through.contains(WS_EX_TRANSPARENT));
        assert!(!through.contains(WS_EX_TOPMOST));
        assert!(through.contains(WS_EX_LAYERED) && through.contains(WS_EX_NOACTIVATE));
    }
}
