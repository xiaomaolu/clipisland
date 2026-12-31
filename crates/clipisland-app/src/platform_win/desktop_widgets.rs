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

use crate::kubai_icons::KubaiIcon;
use crate::platform_win::d2d_kit;
use crate::platform_win::d2d_menu::{self, MenuChip, MenuEntry};
use crate::platform_win::desktop_widget_snap::{
    snap_edge, snap_move_axis, x_targets, y_targets, AxisTarget, SnapRect,
};
use crate::platform_win::drag_drop::open_url_in_browser;
use crate::platform_win::island_window;
use crate::platform_win::layered_surface::{LayeredD2dSurface, ShadowSpec};
use crate::platform_win::markdown_render::{MdHitTarget, MdRenderOutcome};
use crate::platform_win::sticky_editor;
use crate::platform_win::typography::TypographyContext;
use crate::platform_win::widget_card_view::{
    calendar_card_hit, card_close_hit, card_pin_hit, draw_alignment_guides, draw_card_sticky,
    live_data_for, sticky_action_hit, sticky_body_rect_local, sticky_color_swatch_hit,
    sticky_format_bar_hit, CalendarCardHit, CardLiveData, StickyCardAction, StickyFormatOp,
    StickyRenderOpts, STICKY_QUICK_THEMES,
};
use clipisland_core::calendar::{
    format_day_key, shift_month, today_local_ymd, PRESET_DAY_TAGS,
};
use clipisland_core::config::AppConfig;
use clipisland_core::widgets::element_hit_index;
use clipisland_core::widgets::{
    DesktopWidgetConfig, WidgetKind, WidgetLayer, WIDGET_MAX_HEIGHT, WIDGET_MAX_WIDTH,
    WIDGET_MIN_HEIGHT, WIDGET_MIN_WIDTH,
};
use std::cell::RefCell;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1RenderTarget, D2D1_FACTORY_TYPE_SINGLE_THREADED,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE,
    TRACKMOUSEEVENT, VK_LBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos,
    GetWindowLongPtrW, HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, IDC_HAND,
    IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, LoadCursorW, LoadIconW,
    PostMessageW, MA_NOACTIVATE, RegisterClassW, SetCursor, SetWindowLongPtrW, SetWindowPos,
    ShowWindow,
    CS_DBLCLKS, GWLP_USERDATA, GWL_EXSTYLE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SW_SHOWNOACTIVATE, WINDOWPOS, WM_APP, WM_CAPTURECHANGED, WM_DPICHANGED, WM_ERASEBKGND,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCDESTROY, WM_RBUTTONUP, WM_SETCURSOR, WM_WINDOWPOSCHANGING, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

/// Logical DIPs of shadow margin around the card inside each layered window.
pub const SHADOW_PAD_X: f32 = 32.0;
pub const SHADOW_PAD_TOP: f32 = 14.0;
pub const SHADOW_PAD_BOTTOM: f32 = 44.0;

const WIDGET_CLASS: PCWSTR = w!("ClipIslandDesktopWidgetClass");
const EDGE_DIP: f32 = 7.0;
/// Magnetic snapping threshold for desktop card move/resize, in DIPs.
const SNAP_DIP: f32 = 8.0;
/// Posted after `WM_RBUTTONUP` returns so the modal popup loop never runs inside the card's
/// right-button window procedure.
const WM_APP_WIDGET_CONTEXT_MENU: u32 = WM_APP + 0x21;

const MENU_EDIT: usize = 0x101;
const MENU_TOGGLE_THROUGH: usize = 0x102;
const MENU_TOGGLE_LAYER: usize = 0x103;
const MENU_ADD: usize = 0x104;
const MENU_REMOVE: usize = 0x105;
const MENU_SETTINGS: usize = 0x106;
const MENU_HIDE: usize = 0x107;
const MENU_ADD_STICKY: usize = 0x108;
const MENU_ADD_WEATHER: usize = 0x109;
const MENU_ADD_MONITOR: usize = 0x10A;
const MENU_REFRESH_WEATHER: usize = 0x10B;
const MENU_EDIT_CONTENT: usize = 0x10C;
const MENU_ADD_TODO: usize = 0x10D;
const MENU_ADD_CALENDAR: usize = 0x10E;
const MENU_MANAGE_NOTES: usize = 0x114;
const MENU_COPY_STICKY: usize = 0x115;

struct WidgetSurface {
    _factory: ID2D1Factory,
    typo: TypographyContext,
    surface: LayeredD2dSurface,
}

#[derive(Clone, Copy)]
enum DragKind {
    Move,
    Resize { left: bool, right: bool, top: bool, bottom: bool },
    MoveSticker(usize),
}

struct DragState {
    kind: DragKind,
    start_cursor: POINT,
    start_cfg: DesktopWidgetConfig,
    sticker_grab_offset: (f32, f32),
    moved: bool,
    click_opens_sticky: bool,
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
    /// Card-local DIP x of the active vertical alignment guide (None when not snapped).
    guide_x: Option<f32>,
    /// Card-local DIP y of the active horizontal alignment guide.
    guide_y: Option<f32>,
    cal_view_year: i32,
    cal_view_month: u32,
    cal_sel_y: i32,
    cal_sel_m: u32,
    cal_sel_d: u32,
    md_scroll_y: f32,
    md_outcome: MdRenderOutcome,
    hovered: bool,
    close_hovered: bool,
    pin_hovered: bool,
    fmt_hovered: Option<StickyFormatOp>,
    tracking_mouse: bool,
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
    if sticky_editor::sync_before_widgets(&app.desktop_widgets) {
        return;
    }
    let cfg = &app.desktop_widgets;
    let keep: Vec<&str> = cfg.all_cards().map(|w| w.id.as_str()).collect();
    let mut removed: Vec<HWND> = Vec::new();
    let mut existing: Vec<(String, HWND)> = Vec::new();
    let has_owner = MANAGER
        .try_with(|cell| {
            let Ok(mut mgr) = cell.try_borrow_mut() else {
                return false;
            };
            if mgr.owner.is_none() {
                return false;
            }
            mgr.windows.retain(|entry| {
                if keep.iter().any(|id| *id == entry.id) {
                    existing.push((entry.id.clone(), entry.hwnd));
                    true
                } else {
                    removed.push(entry.hwnd);
                    false
                }
            });
            true
        })
        .unwrap_or(false);
    if !has_owner {
        return;
    }
    for hwnd in removed {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
    let mut newly_created: Vec<WidgetEntry> = Vec::new();
    for widget in cfg.all_cards() {
        let visible = cfg.enabled && widget.visible;
        if let Some((_, hwnd)) = existing.iter().find(|(id, _)| id == &widget.id) {
            unsafe {
                if let Some(ctx) = ctx_mut(*hwnd) {
                    ctx.apply(widget, app.performance.low_power, visible);
                }
            }
        } else {
            let created = unsafe { create_widget(widget, app.performance.low_power, visible) };
            if let Some(hwnd) = created {
                newly_created.push(WidgetEntry {
                    id: widget.id.clone(),
                    hwnd,
                });
            }
        }
    }
    if !newly_created.is_empty() {
        let mut orphans: Vec<HWND> = Vec::new();
        let _ = MANAGER.try_with(|cell| {
            if let Ok(mut mgr) = cell.try_borrow_mut() {
                if mgr.owner.is_some() {
                    mgr.windows.extend(newly_created);
                } else {
                    orphans = newly_created.into_iter().map(|e| e.hwnd).collect();
                }
            } else {
                orphans = newly_created.into_iter().map(|e| e.hwnd).collect();
            }
        });
        for hwnd in orphans {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }
}

/// Re-renders visible network/traffic cards from the latest shared sample cache.
pub fn refresh_network_cards() {
    let _ = MANAGER.try_with(|cell| {
        let Ok(mgr) = cell.try_borrow() else {
            return;
        };
        for entry in &mgr.windows {
            unsafe {
                if let Some(ctx) = ctx_mut(entry.hwnd) {
                    if ctx.shown && ctx.cfg.kind.is_network() {
                        ctx.render();
                    }
                }
            }
        }
    });
}

/// Re-renders visible system monitor cards from the latest shared CPU/RAM/disk sample cache.
pub fn refresh_system_monitor_cards() {
    let _ = MANAGER.try_with(|cell| {
        let Ok(mgr) = cell.try_borrow() else {
            return;
        };
        for entry in &mgr.windows {
            unsafe {
                if let Some(ctx) = ctx_mut(entry.hwnd) {
                    if ctx.shown && ctx.cfg.kind.is_system_monitor() {
                        ctx.render();
                    }
                }
            }
        }
    });
}

/// Re-renders visible weather cards from the latest shared Open-Meteo cache.
pub fn refresh_weather_cards() {
    let _ = MANAGER.try_with(|cell| {
        let Ok(mgr) = cell.try_borrow() else {
            return;
        };
        for entry in &mgr.windows {
            unsafe {
                if let Some(ctx) = ctx_mut(entry.hwnd) {
                    if ctx.shown && ctx.cfg.kind.is_weather() {
                        ctx.render();
                    }
                }
            }
        }
    });
}

/// Re-renders visible desktop calendar cards after clipboard captures or day-tag updates.
pub fn refresh_calendar_cards() {
    let _ = MANAGER.try_with(|cell| {
        let Ok(mgr) = cell.try_borrow() else {
            return;
        };
        for entry in &mgr.windows {
            unsafe {
                if let Some(ctx) = ctx_mut(entry.hwnd) {
                    if ctx.shown && ctx.cfg.kind.is_calendar() {
                        ctx.render();
                    }
                }
            }
        }
    });
}

/// Registers the owner window (the main ClipIsland window) and creates configured widgets.
pub fn init(owner: HWND, app: &AppConfig) {
    let _ = MANAGER.try_with(|cell| {
        if let Ok(mut mgr) = cell.try_borrow_mut() {
            mgr.owner = Some(owner);
        }
    });
    sync(app);
}

/// Destroys every widget window (called before the application exits).
pub fn shutdown() {
    // Persist an open Sticky Note inline edit before tearing down the card windows.
    sticky_editor::finish_all();
    let mut stale: Vec<HWND> = Vec::new();
    let _ = MANAGER.try_with(|cell| {
        if let Ok(mut mgr) = cell.try_borrow_mut() {
            mgr.owner = None;
            stale = mgr.windows.drain(..).map(|e| e.hwnd).collect();
        }
    });
    for hwnd in stale {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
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

/// Immediately re-renders a desktop widget card (used when entering or exiting in-place edit mode).
pub fn redraw_card(hwnd: HWND) {
    unsafe {
        if let Some(ctx) = ctx_mut(hwnd) {
            ctx.render();
        }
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
            let typo = TypographyContext::shared()?;
            let surface = LayeredD2dSurface::new(&factory, w.max(1), h.max(1))?;
            Ok(WidgetSurface {
                _factory: factory,
                typo,
                surface,
            })
        })();
        self.surface = created.ok();
    }

    fn apply(&mut self, cfg: &DesktopWidgetConfig, low_power: bool, want_visible: bool) {
        let old_low = self.low_power;
        let old_layer = self.cfg.layer;
        let old_through = self.cfg.click_through;
        let changed = &self.cfg != cfg;
        self.cfg = cfg.clone();
        self.low_power = low_power;
        let dpi = scale_of(self.hwnd);
        let dpi_changed = (dpi - self.dpi).abs() > 0.001;
        self.dpi = dpi;
        let mut had_guides = false;
        if self.drag.is_none() {
            had_guides = self.guide_x.is_some() || self.guide_y.is_some();
            self.guide_x = None;
            self.guide_y = None;
        }

        unsafe {
            let style = widget_ex_style(&self.cfg);
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, (style.0 as isize) as isize);
        }

        if !want_visible {
            self.hovered = false;
            self.close_hovered = false;
            self.pin_hovered = false;
            self.fmt_hovered = None;
            self.tracking_mouse = false;
            sticky_editor::discard_for_card(self.hwnd);
            if self.shown {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                        self.hwnd,
                        windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                    );
                }
                self.shown = false;
            }
            return;
        }

        if changed || dpi_changed || old_low != low_power || !self.rendered || had_guides {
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
                    let _ = SetWindowPos(
                        self.hwnd,
                        HWND_BOTTOM,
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
                    contact: true,
                    cutout_interior: opacity < 0.995,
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

        let live = if self.cfg.kind.is_calendar() {
            CardLiveData {
                calendar: island_window::calendar_card_live_snapshot(
                    self.cal_view_year,
                    self.cal_view_month,
                    (self.cal_sel_y, self.cal_sel_m, self.cal_sel_d),
                ),
                ..Default::default()
            }
        } else {
            live_data_for(&self.cfg)
        };
        let editing_in_place =
            self.cfg.kind.is_sticky_note() && sticky_editor::is_editing_for(self.hwnd);
        let md_out = unsafe {
            rt.BeginDraw();
            let out = draw_card_sticky(
                &rt,
                &widget_surface.typo,
                &self.cfg,
                &live,
                SHADOW_PAD_X,
                SHADOW_PAD_TOP,
                StickyRenderOpts {
                    scroll_y: self.md_scroll_y,
                    editing_in_place,
                    card_hovered: self.hovered && self.drag.is_none(),
                    close_hovered: self.close_hovered && self.drag.is_none(),
                    pin_hovered: self.pin_hovered && self.drag.is_none(),
                    fmt_hovered: if editing_in_place { self.fmt_hovered } else { None },
                },
            );
            let (gx, gy) = if self.drag.is_some() {
                (self.guide_x, self.guide_y)
            } else {
                (None, None)
            };
            draw_alignment_guides(
                &rt,
                &self.cfg,
                SHADOW_PAD_X,
                SHADOW_PAD_TOP,
                gx,
                gy,
            );
            let _ = rt.EndDraw(None, None);
            out
        };
        if self.cfg.kind.is_sticky_note() {
            let (_, bt, _, bb) = sticky_body_rect_local(&self.cfg);
            let vp_h = (bb - bt).max(16.0);
            let max_scroll = (md_out.total_content_height - vp_h).max(0.0);
            if self.md_scroll_y > max_scroll {
                self.md_scroll_y = max_scroll;
            }
            self.md_outcome = md_out;
        }

        widget_surface.surface.present(self.hwnd, dst_x, dst_y);
        self.rendered = true;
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

unsafe fn create_widget(cfg: &DesktopWidgetConfig, low_power: bool, visible: bool) -> Option<HWND> {
    let hinst = GetModuleHandleW(None).ok()?;
    let app_icon = LoadIconW(hinst, PCWSTR(1 as *const u16)).unwrap_or_default();
    let wc = WNDCLASSW {
        style: CS_DBLCLKS,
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
        w!("布吉岛桌面卡"),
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
    let (ty, tm, td) = today_local_ymd();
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
        guide_x: None,
        guide_y: None,
        cal_view_year: ty,
        cal_view_month: tm,
        cal_sel_y: ty,
        cal_sel_m: tm,
        cal_sel_d: td,
        md_scroll_y: 0.0,
        md_outcome: MdRenderOutcome::default(),
        hovered: false,
        close_hovered: false,
        pin_hovered: false,
        fmt_hovered: None,
        tracking_mouse: false,
    });
    let raw = Box::into_raw(ctx);
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
    if let Some(ctx) = ctx_mut(hwnd) {
        ctx.apply(cfg, low_power, visible);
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

fn cursor_for_hit(lx: f32, ly: f32, ctx: &WidgetCtx) -> PCWSTR {
    let cfg = &ctx.cfg;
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
        let editing = cfg.kind.is_sticky_note() && sticky_editor::is_editing_for(ctx.hwnd);
        let interactive = if editing {
            sticky_format_bar_hit(cfg, lx, ly).is_some()
                || sticky_color_swatch_hit(cfg, lx, ly).is_some()
                || sticky_action_hit(cfg, lx, ly).is_some()
        } else {
            card_close_hit(cfg, lx, ly)
                || card_pin_hit(cfg, lx, ly)
                || (cfg.kind.is_sticky_note()
                    && (sticky_action_hit(cfg, lx, ly).is_some()
                        || ctx.md_outcome.hit_test(lx, ly).is_some()))
        };
        if interactive {
            IDC_HAND
        } else {
            IDC_SIZEALL
        }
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
            let id = if ctx.drag.as_ref().is_some_and(|d| d.moved) {
                IDC_SIZEALL
            } else {
                cursor_for_hit(lx, ly, ctx)
            };
            SetCursor(LoadCursorW(None, id).unwrap_or_default());
        }
    }
}

fn begin_drag(ctx: &mut WidgetCtx, lparam: LPARAM, _allow_sticky_open_on_click: bool) {
    let (lx, ly) = card_local_dip(ctx, lparam);
    let (left, right, top, bottom) = edge_flags(&ctx.cfg, lx, ly);
    let mut grab_offset = (0.0f32, 0.0f32);
    let kind = if left || right || top || bottom {
        DragKind::Resize { left, right, top, bottom }
    } else if ctx.cfg.kind == WidgetKind::Text {
        if let Some(idx) = element_hit_index(&ctx.cfg, lx, ly) {
            let el = &ctx.cfg.elements[idx];
            grab_offset = (el.x_ratio - lx / (ctx.cfg.width as f32), el.y_ratio - ly / (ctx.cfg.height as f32));
            DragKind::MoveSticker(idx)
        } else if lx >= 0.0 && ly >= 0.0 && lx <= ctx.cfg.width as f32 && ly <= ctx.cfg.height as f32 {
            DragKind::Move
        } else {
            return;
        }
    } else if lx >= 0.0 && ly >= 0.0 && lx <= ctx.cfg.width as f32 && ly <= ctx.cfg.height as f32 {
        DragKind::Move
    } else {
        return;
    };
    // Option B: single-clicking the sticky card body reads/drags smoothly; double-clicking or
    // clicking the bottom-right "编辑" button enters in-place edit mode.
    let click_opens_sticky = false;
    let mut pt = POINT::default();
    let _ = unsafe { GetCursorPos(&mut pt) };
    ctx.drag = Some(DragState {
        kind,
        start_cursor: pt,
        start_cfg: ctx.cfg.clone(),
        sticker_grab_offset: grab_offset,
        moved: false,
        click_opens_sticky,
    });
    unsafe {
        SetCapture(ctx.hwnd);
    }
}

/// Physical-pixel rectangles of every other visible desktop card.
///
/// Card `x`/`y` are screen pixels while `width`/`height` are DIPs, so each sibling is scaled by
/// its own DPI before being offered as a snap target.
fn other_card_rects(exclude_hwnd: HWND, exclude_id: &str) -> Vec<SnapRect> {
    MANAGER.with(|cell| {
        let Ok(mgr) = cell.try_borrow() else {
            return Vec::new();
        };
        let mut rects = Vec::new();
        for entry in &mgr.windows {
            if entry.hwnd == exclude_hwnd {
                continue;
            }
            let ptr = unsafe { GetWindowLongPtrW(entry.hwnd, GWLP_USERDATA) as *const WidgetCtx };
            if ptr.is_null() {
                continue;
            }
            let other = unsafe { &*ptr };
            if !other.shown || other.cfg.id == exclude_id {
                continue;
            }
            let w = (other.cfg.width as f32 * other.dpi).round() as i32;
            let h = (other.cfg.height as f32 * other.dpi).round() as i32;
            rects.push(SnapRect {
                x: other.cfg.x,
                y: other.cfg.y,
                w,
                h,
            });
        }
        rects
    })
}

fn work_area_for_point(center: POINT) -> Option<SnapRect> {
    unsafe {
        let monitor = MonitorFromPoint(center, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            Some(SnapRect {
                x: info.rcWork.left,
                y: info.rcWork.top,
                w: info.rcWork.right - info.rcWork.left,
                h: info.rcWork.bottom - info.rcWork.top,
            })
        } else {
            None
        }
    }
}

/// Collects alignment targets for the monitor under the proposed card center.
fn snap_targets(exclude_hwnd: HWND, exclude_id: &str, center: POINT) -> (Vec<AxisTarget>, Vec<AxisTarget>) {
    let others = other_card_rects(exclude_hwnd, exclude_id);
    let work = work_area_for_point(center);
    (x_targets(&others, work), y_targets(&others, work))
}

fn update_drag(ctx: &mut WidgetCtx) {
    let Some(drag_ref) = ctx.drag.as_ref() else {
        return;
    };
    let kind = drag_ref.kind;
    let start_cfg = drag_ref.start_cfg.clone();
    let start_cursor = drag_ref.start_cursor;
    let already_moved = drag_ref.moved;
    let mut pt = POINT::default();
    unsafe {
        if GetCursorPos(&mut pt).is_err() {
            return;
        }
    }
    let dx = pt.x - start_cursor.x;
    let dy = pt.y - start_cursor.y;
    let dpi = ctx.dpi;
    if !already_moved {
        if (dx as f32).hypot(dy as f32) < (5.0 * dpi).max(4.0) {
            return;
        }
        if let Some(d) = ctx.drag.as_mut() {
            d.moved = true;
        }
    }

    match kind {
        DragKind::Move => {
            let w_px = (start_cfg.width as f32 * dpi).round() as i32;
            let h_px = (start_cfg.height as f32 * dpi).round() as i32;
            let mut new_x = start_cfg.x + dx;
            let mut new_y = start_cfg.y + dy;
            let threshold = (SNAP_DIP * dpi).round().max(1.0) as i32;
            let center = POINT {
                x: new_x + w_px / 2,
                y: new_y + h_px / 2,
            };
            let (targets_x, targets_y) = snap_targets(ctx.hwnd, &ctx.id, center);
            let mut guide_x = None;
            let mut guide_y = None;
            if let Some(snap) = snap_move_axis(new_x, w_px, &targets_x, threshold) {
                new_x += snap.delta;
                guide_x = Some(snap.guide_local as f32 / dpi);
            }
            if let Some(snap) = snap_move_axis(new_y, h_px, &targets_y, threshold) {
                new_y += snap.delta;
                guide_y = Some(snap.guide_local as f32 / dpi);
            }
            ctx.cfg.x = new_x;
            ctx.cfg.y = new_y;
            let guides_changed = ctx.guide_x != guide_x || ctx.guide_y != guide_y;
            ctx.guide_x = guide_x;
            ctx.guide_y = guide_y;
            if guides_changed || guide_x.is_some() || guide_y.is_some() {
                // Repaint the card so the active alignment line travels with the snapped edge.
                ctx.render();
            } else {
                let (dst_x, dst_y) = ctx.dst_px();
                if let Some(ref surface) = ctx.surface {
                    surface.surface.present(ctx.hwnd, dst_x, dst_y);
                }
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
            let threshold = (SNAP_DIP * dpi).round().max(1.0) as i32;
            let center = POINT {
                x: start_cfg.x + start_w_px / 2,
                y: start_cfg.y + start_h_px / 2,
            };
            let (targets_x, targets_y) = snap_targets(ctx.hwnd, &ctx.id, center);
            let mut snap_right = false;
            let mut snap_left = false;
            let mut snap_bottom = false;
            let mut snap_top = false;
            if right {
                new_w_px = (start_w_px + dx).clamp(min_w_px, max_w_px);
                if let Some(snapped) =
                    snap_edge(start_cfg.x + start_w_px + dx, &targets_x, threshold)
                {
                    let candidate = snapped - start_cfg.x;
                    if (min_w_px..=max_w_px).contains(&candidate) {
                        new_w_px = candidate;
                        snap_right = true;
                    }
                }
            }
            if left {
                new_w_px = (start_w_px - dx).clamp(min_w_px, max_w_px);
                if let Some(snapped) = snap_edge(start_cfg.x + dx, &targets_x, threshold) {
                    let candidate = start_cfg.x + start_w_px - snapped;
                    if (min_w_px..=max_w_px).contains(&candidate) {
                        new_w_px = candidate;
                        snap_left = true;
                    }
                }
            }
            if bottom {
                new_h_px = (start_h_px + dy).clamp(min_h_px, max_h_px);
                if let Some(snapped) =
                    snap_edge(start_cfg.y + start_h_px + dy, &targets_y, threshold)
                {
                    let candidate = snapped - start_cfg.y;
                    if (min_h_px..=max_h_px).contains(&candidate) {
                        new_h_px = candidate;
                        snap_bottom = true;
                    }
                }
            }
            if top {
                new_h_px = (start_h_px - dy).clamp(min_h_px, max_h_px);
                if let Some(snapped) = snap_edge(start_cfg.y + dy, &targets_y, threshold) {
                    let candidate = start_cfg.y + start_h_px - snapped;
                    if (min_h_px..=max_h_px).contains(&candidate) {
                        new_h_px = candidate;
                        snap_top = true;
                    }
                }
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
            let guide_x = if snap_right {
                Some(new_w_dip as f32)
            } else if snap_left {
                Some(0.0)
            } else {
                None
            };
            let guide_y = if snap_bottom {
                Some(new_h_dip as f32)
            } else if snap_top {
                Some(0.0)
            } else {
                None
            };
            ctx.guide_x = guide_x;
            ctx.guide_y = guide_y;
            ctx.cfg.x = new_x;
            ctx.cfg.y = new_y;
            ctx.cfg.width = new_w_dip;
            ctx.cfg.height = new_h_dip;
            ctx.render();
        }
        DragKind::MoveSticker(idx) => {
            let grab_off = ctx
                .drag
                .as_ref()
                .map(|d| d.sticker_grab_offset)
                .unwrap_or((0.0, 0.0));
            // Convert current cursor screen position into card-local ratio and keep grab offset.
            let mut client_pt = pt;
            unsafe {
                let _ = ScreenToClient(ctx.hwnd, &mut client_pt);
            }
            let lx_dip = client_pt.x as f32 / dpi - SHADOW_PAD_X;
            let ly_dip = client_pt.y as f32 / dpi - SHADOW_PAD_TOP;
            let xr = lx_dip / (ctx.cfg.width.max(1) as f32) + grab_off.0;
            let yr = ly_dip / (ctx.cfg.height.max(1) as f32) + grab_off.1;
            if let Some(el) = ctx.cfg.elements.get_mut(idx) {
                el.x_ratio = xr.clamp(0.04, 0.96);
                el.y_ratio = yr.clamp(0.05, 0.95);
                ctx.render();
            }
        }
    }
}

enum DragOutcome {
    OpenSticky(DesktopWidgetConfig),
    PersistElements(String, Vec<clipisland_core::widgets::WidgetElement>),
    PersistGeometry(String, (i32, i32, i32, i32)),
}

fn end_drag(ctx: &mut WidgetCtx) -> Option<DragOutcome> {
    let drag = ctx.drag.take();
    let had_guides = ctx.guide_x.is_some() || ctx.guide_y.is_some();
    ctx.guide_x = None;
    ctx.guide_y = None;
    if had_guides {
        ctx.render();
    }
    unsafe {
        let _ = ReleaseCapture();
    }
    let d = drag?;
    if !d.moved {
        if d.click_opens_sticky {
            return Some(DragOutcome::OpenSticky(ctx.cfg.clone()));
        }
        return None;
    }
    Some(match d.kind {
        DragKind::MoveSticker(_) => {
            DragOutcome::PersistElements(ctx.id.clone(), ctx.cfg.elements.clone())
        }
        _ => DragOutcome::PersistGeometry(
            ctx.id.clone(),
            (ctx.cfg.x, ctx.cfg.y, ctx.cfg.width, ctx.cfg.height),
        ),
    })
}

fn show_context_menu(hwnd: HWND) {
    let snapshot = unsafe { ctx_mut(hwnd) }.map(|ctx| {
        (
            ctx.id.clone(),
            ctx.cfg.weather_city.clone(),
            ctx.cfg.kind.is_sticky_note(),
            ctx.cfg.kind.is_weather(),
            ctx.cfg.kind.is_network(),
            ctx.cfg.kind.label(),
            ctx.cfg.click_through,
            ctx.cfg.layer == WidgetLayer::TopMost,
        )
    });
    let Some((
        id,
        weather_city,
        is_sticky,
        is_weather,
        is_network,
        kind_label,
        through,
        topmost,
    )) = snapshot
    else {
        return;
    };

    let new_card_chips = [
        MenuChip {
            id: MENU_ADD_CALENDAR,
            label: "日历",
            active: false,
        },
        MenuChip {
            id: MENU_ADD_MONITOR,
            label: "监测",
            active: false,
        },
        MenuChip {
            id: MENU_ADD_WEATHER,
            label: "天气",
            active: false,
        },
        MenuChip {
            id: MENU_ADD_STICKY,
            label: "便签",
            active: false,
        },
        MenuChip {
            id: MENU_ADD,
            label: "文字",
            active: false,
        },
    ];
    let remove_label = if is_sticky {
        "从桌面移除（便签仍保留）".to_string()
    } else {
        format!("删除此{kind_label}")
    };
    let remove_confirm = if is_sticky {
        "再次点击移出桌面"
    } else {
        "再次点击确认删除"
    };

    let mut entries = Vec::with_capacity(14);
    if is_sticky {
        entries.push(
            MenuEntry::action(MENU_EDIT_CONTENT, "编辑便签内容")
                .with_icon(KubaiIcon::FileText)
                .with_meta("双击"),
        );
        entries.push(
            MenuEntry::action(MENU_ADD_TODO, "新建待办事项").with_icon(KubaiIcon::ListChecks),
        );
        entries.push(
            MenuEntry::action(MENU_COPY_STICKY, "复制便签内容").with_icon(KubaiIcon::Clipboard),
        );
        entries.push(
            MenuEntry::action(MENU_MANAGE_NOTES, "管理全部便签…").with_icon(KubaiIcon::FileText),
        );
        entries.push(MenuEntry::Separator);
    }
    entries.push(
        MenuEntry::action(
            MENU_EDIT,
            if is_sticky {
                "卡片外观与设置…"
            } else {
                "编辑此桌面卡…"
            },
        )
        .with_icon(KubaiIcon::Palette),
    );
    entries.push(MenuEntry::action(MENU_HIDE, "隐藏此桌面卡").with_icon(KubaiIcon::Eye));
    entries.push(
        MenuEntry::action(MENU_TOGGLE_THROUGH, "鼠标穿透")
            .with_icon(KubaiIcon::Lock)
            .with_checked(through)
            .with_meta(if through { "已开启" } else { "关闭" }),
    );
    entries.push(
        MenuEntry::action(MENU_TOGGLE_LAYER, "置顶浮于窗口之上")
            .with_icon(KubaiIcon::Pin)
            .with_checked(topmost),
    );
    if is_weather {
        entries.push(
            MenuEntry::action(MENU_REFRESH_WEATHER, "立即刷新天气").with_icon(KubaiIcon::RotateCw),
        );
    }
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::chips("新建卡片", &new_card_chips));
    entries.push(MenuEntry::action(MENU_SETTINGS, "桌面卡设置…").with_icon(KubaiIcon::Settings));
    if !is_network {
        entries.push(MenuEntry::Separator);
        entries.push(
            MenuEntry::action(MENU_REMOVE, &remove_label)
                .with_icon(KubaiIcon::Trash)
                .danger()
                .with_confirm(remove_confirm),
        );
    }

    let cmd =
        d2d_menu::show_popup_menu(hwnd, None, island_window::current_ui_dark_mode(), false, &entries);
    if cmd != 0 {
        if is_sticky
            && (cmd == MENU_EDIT_CONTENT || cmd == MENU_ADD_TODO || cmd == MENU_COPY_STICKY)
        {
            handle_inline_menu_command(hwnd, cmd);
        } else {
            handle_menu_command(&id, &weather_city, cmd);
        }
    }
}

fn show_calendar_tag_menu(hwnd: HWND, y: i32, m: u32, d: u32) {
    const CMD_TAG_BASE: usize = 0x300;
    const CMD_OPEN_TIMELINE: usize = 0x320;
    const CMD_TODAY: usize = 0x321;

    let day_key = format_day_key(y, m, d);
    let existing = island_window::calendar_day_tags_snapshot(&day_key);
    let open_lbl = format!("在灵动岛查看 {m}月{d}日 时间轴");

    let mut entries: Vec<MenuEntry<'_>> = Vec::with_capacity(PRESET_DAY_TAGS.len() + 4);
    for (i, tag) in PRESET_DAY_TAGS.iter().enumerate() {
        let active = existing.iter().any(|t| t == tag);
        entries.push(
            MenuEntry::action(CMD_TAG_BASE + i, tag)
                .with_checked(active)
                .with_meta(if active { "已标记" } else { "" }),
        );
    }
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::action(CMD_OPEN_TIMELINE, &open_lbl).with_icon(KubaiIcon::Calendar));
    entries.push(MenuEntry::action(CMD_TODAY, "回到今天").with_icon(KubaiIcon::RotateCw));

    let cmd =
        d2d_menu::show_popup_menu(hwnd, None, island_window::current_ui_dark_mode(), false, &entries);
    if cmd == CMD_OPEN_TIMELINE {
        island_window::open_calendar_day_from_external(y, m, d);
    } else if cmd == CMD_TODAY {
        let (ty, tm, td) = today_local_ymd();
        if let Some(ctx) = unsafe { ctx_mut(hwnd) } {
            ctx.cal_view_year = ty;
            ctx.cal_view_month = tm;
            ctx.cal_sel_y = ty;
            ctx.cal_sel_m = tm;
            ctx.cal_sel_d = td;
            ctx.render();
        }
    } else if cmd >= CMD_TAG_BASE && cmd < CMD_TAG_BASE + PRESET_DAY_TAGS.len() {
        let tag = PRESET_DAY_TAGS[cmd - CMD_TAG_BASE];
        island_window::toggle_calendar_day_tag_from_external(&day_key, tag);
        refresh_calendar_cards();
    }
}

fn handle_inline_menu_command(card_hwnd: HWND, cmd: usize) {
    match cmd {
        MENU_EDIT_CONTENT => {
            let cfg_snapshot = unsafe { ctx_mut(card_hwnd) }.map(|ctx| ctx.cfg.clone());
            if let Some(cfg_snapshot) = cfg_snapshot {
                sticky_editor::open_for_card(card_hwnd, &cfg_snapshot);
            }
        }
        MENU_ADD_TODO => {
            let prepared = unsafe { ctx_mut(card_hwnd) }.map(|ctx| {
                ctx.cfg.body = DesktopWidgetConfig::append_todo_line(&ctx.cfg.body);
                ctx.render();
                (ctx.id.clone(), ctx.cfg.clone())
            });
            if let Some((id, cfg_snapshot)) = prepared {
                if !sticky_editor::open_for_card(card_hwnd, &cfg_snapshot) {
                    let body = cfg_snapshot.body;
                    let _ = island_window::update_desktop_widget(&id, move |w| w.body = body);
                }
            }
        }
        MENU_COPY_STICKY => {
            let body = unsafe { ctx_mut(card_hwnd) }.map(|ctx| ctx.cfg.body.clone());
            if let Some(body) = body {
                let _ = island_window::copy_text_to_clipboard(&body);
            }
        }
        _ => {}
    }
}

fn handle_menu_command(id: &str, weather_city: &str, cmd: usize) {
    match cmd {
        MENU_EDIT => {
            island_window::open_widget_detail_by_id(id);
        }
        MENU_HIDE => {
            let _ = island_window::update_desktop_widget(id, |w| {
                w.visible = false;
            });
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
        MENU_REFRESH_WEATHER => {
            island_window::refresh_weather_city(weather_city);
        }
        MENU_ADD => {
            island_window::open_new_widget_detail_by_kind(WidgetKind::Text);
        }
        MENU_ADD_STICKY => {
            island_window::open_new_widget_detail_by_kind(WidgetKind::StickyNote);
        }
        MENU_ADD_WEATHER => {
            island_window::open_new_widget_detail_by_kind(WidgetKind::Weather);
        }
        MENU_ADD_MONITOR => {
            island_window::open_new_widget_detail_by_kind(WidgetKind::SystemMonitor);
        }
        MENU_ADD_CALENDAR => {
            island_window::open_new_widget_detail_by_kind(WidgetKind::Calendar);
        }
        MENU_REMOVE => {
            let _ = island_window::remove_desktop_widget(id);
        }
        MENU_SETTINGS => {
            island_window::open_desktop_settings_from_anywhere();
        }
        MENU_MANAGE_NOTES => {
            island_window::open_notes_settings_from_anywhere();
        }
        _ => {}
    }
}

enum LButtonAction {
    Handled,
    CalendarTagMenu(i32, u32, u32),
    CalendarOpenTimeline(i32, u32, u32),
    StickyAddTodo {
        id: String,
        cfg: DesktopWidgetConfig,
    },
    StickyEdit {
        id: String,
        cfg: DesktopWidgetConfig,
    },
    StickyToggleCheckbox {
        id: String,
        line_idx: usize,
    },
    StickyOpenUrl(String),
    CloseCard(String),
    TogglePinLayer(String),
}

enum DblClickAction {
    None,
    CalendarOpen(i32, u32, u32),
    StickyOpen(DesktopWidgetConfig),
    OpenDetail(String),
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
            sticky_editor::discard_for_card(hwnd);
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WidgetCtx;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if !ptr.is_null() {
                let ctx = Box::from_raw(ptr);
                if let Some(ref surface) = ctx.surface {
                    let target: ID2D1RenderTarget = surface.surface.rt.clone().into();
                    d2d_kit::release_render_target_brushes(&target);
                }
                drop(ctx);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if let Some(ctx) = ctx_mut(hwnd) {
                apply_cursor(ctx);
            }
            LRESULT(1)
        }
        WM_MOUSEWHEEL => {
            if let Some(ctx) = ctx_mut(hwnd) {
                if ctx.cfg.kind.is_sticky_note() && !sticky_editor::is_editing_for(hwnd) {
                    let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32;
                    let (_, bt, _, bb) = sticky_body_rect_local(&ctx.cfg);
                    let vp_h = (bb - bt).max(16.0);
                    let max_scroll = (ctx.md_outcome.total_content_height - vp_h).max(0.0);
                    if max_scroll > 0.5 {
                        let next = (ctx.md_scroll_y - (delta / 120.0) * 36.0).clamp(0.0, max_scroll);
                        if (next - ctx.md_scroll_y).abs() > 0.1 {
                            ctx.md_scroll_y = next;
                            ctx.render();
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let is_sticky = ctx_mut(hwnd).is_some_and(|ctx| ctx.cfg.kind.is_sticky_note());
            if is_sticky && sticky_editor::is_editing_for(hwnd) {
                enum EditBarHit {
                    Format(StickyFormatOp),
                    Color(usize),
                    Action(StickyCardAction),
                    Outside,
                }
                let hit = ctx_mut(hwnd)
                    .map(|ctx| {
                        let (lx, ly) = card_local_dip(ctx, lparam);
                        if let Some(op) = sticky_format_bar_hit(&ctx.cfg, lx, ly) {
                            EditBarHit::Format(op)
                        } else if let Some(idx) = sticky_color_swatch_hit(&ctx.cfg, lx, ly) {
                            EditBarHit::Color(idx)
                        } else if let Some(act) = sticky_action_hit(&ctx.cfg, lx, ly) {
                            EditBarHit::Action(act)
                        } else {
                            EditBarHit::Outside
                        }
                    })
                    .unwrap_or(EditBarHit::Outside);
                match hit {
                    EditBarHit::Format(op) => {
                        sticky_editor::apply_format_for_card(hwnd, op);
                        return LRESULT(0);
                    }
                    EditBarHit::Color(idx) => {
                        if let Some(&(_, bg_hex, text_hex, accent_hex)) =
                            STICKY_QUICK_THEMES.get(idx)
                        {
                            let card_id = ctx_mut(hwnd).map(|ctx| {
                                ctx.cfg.bg_color = bg_hex.to_string();
                                ctx.cfg.text_color = text_hex.to_string();
                                ctx.cfg.accent_color = accent_hex.to_string();
                                ctx.render();
                                ctx.id.clone()
                            });
                            sticky_editor::update_colors_for_card(hwnd, bg_hex, text_hex);
                            if let Some(cid) = card_id {
                                island_window::update_sticky_card_colors_live(
                                    &cid, bg_hex, text_hex, accent_hex,
                                );
                            }
                        }
                        return LRESULT(0);
                    }
                    EditBarHit::Action(StickyCardAction::AddTodo) => {
                        sticky_editor::append_todo_for_card(hwnd);
                        return LRESULT(0);
                    }
                    EditBarHit::Action(StickyCardAction::Edit) => {
                        // Bottom-right button shows "完成" during in-place edit: commit & close cleanly.
                        sticky_editor::finish_for_card(hwnd);
                        return LRESULT(0);
                    }
                    EditBarHit::Outside => {
                        // Commit before acquiring `ctx_mut(hwnd)` so nested `desktop_widgets::sync`
                        // can never alias `&mut WidgetCtx`.
                        sticky_editor::finish_for_card(hwnd);
                    }
                }
            }
            let action = if let Some(ctx) = ctx_mut(hwnd) {
                let (lx, ly) = card_local_dip(ctx, lparam);
                if card_close_hit(&ctx.cfg, lx, ly) {
                    LButtonAction::CloseCard(ctx.id.clone())
                } else if card_pin_hit(&ctx.cfg, lx, ly) {
                    LButtonAction::TogglePinLayer(ctx.id.clone())
                } else if ctx.cfg.kind.is_calendar() {
                    if let Some(hit) = calendar_card_hit(&ctx.cfg, ctx.cal_view_year, ctx.cal_view_month, lx, ly) {
                        match hit {
                            CalendarCardHit::PrevMonth => {
                                let (ny, nm) = shift_month(ctx.cal_view_year, ctx.cal_view_month, -1);
                                ctx.cal_view_year = ny;
                                ctx.cal_view_month = nm;
                                ctx.render();
                                LButtonAction::Handled
                            }
                            CalendarCardHit::NextMonth => {
                                let (ny, nm) = shift_month(ctx.cal_view_year, ctx.cal_view_month, 1);
                                ctx.cal_view_year = ny;
                                ctx.cal_view_month = nm;
                                ctx.render();
                                LButtonAction::Handled
                            }
                            CalendarCardHit::AddTag => {
                                LButtonAction::CalendarTagMenu(ctx.cal_sel_y, ctx.cal_sel_m, ctx.cal_sel_d)
                            }
                            CalendarCardHit::DayCell(y, m, d) => {
                                ctx.cal_sel_y = y;
                                ctx.cal_sel_m = m;
                                ctx.cal_sel_d = d;
                                ctx.cal_view_year = y;
                                ctx.cal_view_month = m;
                                ctx.render();
                                LButtonAction::Handled
                            }
                            CalendarCardHit::OpenTimeline => {
                                LButtonAction::CalendarOpenTimeline(ctx.cal_sel_y, ctx.cal_sel_m, ctx.cal_sel_d)
                            }
                        }
                    } else {
                        begin_drag(ctx, lparam, false);
                        LButtonAction::Handled
                    }
                } else if ctx.cfg.kind.is_sticky_note() {
                    if let Some(act) = sticky_action_hit(&ctx.cfg, lx, ly) {
                        match act {
                            StickyCardAction::AddTodo => {
                                ctx.cfg.body = DesktopWidgetConfig::append_todo_line(&ctx.cfg.body);
                                ctx.render();
                                LButtonAction::StickyAddTodo {
                                    id: ctx.id.clone(),
                                    cfg: ctx.cfg.clone(),
                                }
                            }
                            StickyCardAction::Edit => LButtonAction::StickyEdit {
                                id: ctx.id.clone(),
                                cfg: ctx.cfg.clone(),
                            },
                        }
                    } else if let Some(target) = ctx.md_outcome.hit_test(lx, ly).cloned() {
                        match target {
                            MdHitTarget::Checkbox(line_idx) => {
                                if ctx.cfg.toggle_checklist_line(line_idx) {
                                    let id = ctx.id.clone();
                                    ctx.render();
                                    LButtonAction::StickyToggleCheckbox { id, line_idx }
                                } else {
                                    begin_drag(ctx, lparam, false);
                                    LButtonAction::Handled
                                }
                            }
                            MdHitTarget::Link(url) => LButtonAction::StickyOpenUrl(url),
                        }
                    } else {
                        begin_drag(ctx, lparam, false);
                        LButtonAction::Handled
                    }
                } else {
                    begin_drag(ctx, lparam, false);
                    LButtonAction::Handled
                }
            } else {
                LButtonAction::Handled
            };
            match action {
                LButtonAction::Handled => {}
                LButtonAction::CalendarTagMenu(sy, sm, sd) => {
                    show_calendar_tag_menu(hwnd, sy, sm, sd);
                }
                LButtonAction::CalendarOpenTimeline(sy, sm, sd) => {
                    island_window::open_calendar_day_from_external(sy, sm, sd);
                }
                LButtonAction::StickyAddTodo { id, cfg } => {
                    if !sticky_editor::open_for_card(hwnd, &cfg) {
                        let body = cfg.body;
                        let _ = island_window::update_desktop_widget(&id, move |w| {
                            w.body = body;
                        });
                    }
                }
                LButtonAction::StickyEdit { id, cfg } => {
                    if !sticky_editor::open_for_card(hwnd, &cfg) {
                        island_window::open_widget_detail_by_id(&id);
                    }
                }
                LButtonAction::StickyToggleCheckbox { id, line_idx } => {
                    let _ = island_window::update_desktop_widget(&id, move |w| {
                        let _ = w.toggle_checklist_line(line_idx);
                    });
                }
                LButtonAction::StickyOpenUrl(url) => {
                    let _ = open_url_in_browser(&url);
                }
                LButtonAction::CloseCard(id) => {
                    sticky_editor::finish_for_card(hwnd);
                    let _ = island_window::update_desktop_widget(&id, |w| {
                        w.visible = false;
                    });
                }
                LButtonAction::TogglePinLayer(id) => {
                    let _ = island_window::update_desktop_widget(&id, |w| {
                        w.layer = match w.layer {
                            WidgetLayer::TopMost => WidgetLayer::Desktop,
                            WidgetLayer::Desktop => WidgetLayer::TopMost,
                        };
                    });
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let action = if let Some(ctx) = ctx_mut(hwnd) {
                let (lx, ly) = card_local_dip(ctx, lparam);
                if card_close_hit(&ctx.cfg, lx, ly) || card_pin_hit(&ctx.cfg, lx, ly) {
                    DblClickAction::None
                } else if ctx.cfg.kind.is_calendar() {
                    if let Some(CalendarCardHit::DayCell(y, m, d)) =
                        calendar_card_hit(&ctx.cfg, ctx.cal_view_year, ctx.cal_view_month, lx, ly)
                    {
                        ctx.cal_sel_y = y;
                        ctx.cal_sel_m = m;
                        ctx.cal_sel_d = d;
                        ctx.render();
                        DblClickAction::CalendarOpen(y, m, d)
                    } else {
                        DblClickAction::CalendarOpen(ctx.cal_sel_y, ctx.cal_sel_m, ctx.cal_sel_d)
                    }
                } else if ctx.cfg.kind.is_sticky_note() {
                    // Don't hijack rapid double-clicking on a checkbox or link.
                    if ctx.md_outcome.hit_test(lx, ly).is_some()
                        || sticky_action_hit(&ctx.cfg, lx, ly).is_some()
                    {
                        DblClickAction::None
                    } else {
                        DblClickAction::StickyOpen(ctx.cfg.clone())
                    }
                } else if ctx.cfg.kind == WidgetKind::Text {
                    DblClickAction::OpenDetail(ctx.id.clone())
                } else {
                    DblClickAction::None
                }
            } else {
                DblClickAction::None
            };
            match action {
                DblClickAction::None => {}
                DblClickAction::CalendarOpen(y, m, d) => {
                    island_window::open_calendar_day_from_external(y, m, d);
                }
                DblClickAction::StickyOpen(cfg_snapshot) => {
                    sticky_editor::open_for_card(hwnd, &cfg_snapshot);
                }
                DblClickAction::OpenDetail(id) => {
                    island_window::open_widget_detail_by_id(&id);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut need_track = false;
            if let Some(ctx) = ctx_mut(hwnd) {
                if ctx.drag.is_some() {
                    let lbtn_down = (GetKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0;
                    if !lbtn_down {
                        // Guard against a missed WM_LBUTTONUP / abandoned capture leaving guides stuck.
                        let _ = end_drag(ctx);
                    } else {
                        update_drag(ctx);
                    }
                } else {
                    if !ctx.tracking_mouse {
                        ctx.tracking_mouse = true;
                        need_track = true;
                    }
                    let (lx, ly) = card_local_dip(ctx, lparam);
                    let in_card = lx >= 0.0
                        && ly >= 0.0
                        && lx <= ctx.cfg.width as f32
                        && ly <= ctx.cfg.height as f32;
                    let editing =
                        ctx.cfg.kind.is_sticky_note() && sticky_editor::is_editing_for(hwnd);
                    let in_close = in_card && !editing && card_close_hit(&ctx.cfg, lx, ly);
                    let in_pin = in_card && !editing && card_pin_hit(&ctx.cfg, lx, ly);
                    let next_fmt = if in_card && editing {
                        sticky_format_bar_hit(&ctx.cfg, lx, ly)
                    } else {
                        None
                    };
                    if ctx.hovered != in_card
                        || ctx.close_hovered != in_close
                        || ctx.pin_hovered != in_pin
                        || ctx.fmt_hovered != next_fmt
                    {
                        ctx.hovered = in_card;
                        ctx.close_hovered = in_close;
                        ctx.pin_hovered = in_pin;
                        ctx.fmt_hovered = next_fmt;
                        ctx.render();
                    }
                }
            }
            if need_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if let Some(ctx) = ctx_mut(hwnd) {
                ctx.tracking_mouse = false;
                if ctx.hovered || ctx.close_hovered || ctx.pin_hovered || ctx.fmt_hovered.is_some()
                {
                    ctx.hovered = false;
                    ctx.close_hovered = false;
                    ctx.pin_hovered = false;
                    ctx.fmt_hovered = None;
                    ctx.render();
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let outcome = ctx_mut(hwnd).and_then(end_drag);
            match outcome {
                Some(DragOutcome::OpenSticky(cfg_snapshot)) => {
                    if !sticky_editor::open_for_card(hwnd, &cfg_snapshot) {
                        island_window::open_widget_detail_by_id(&cfg_snapshot.id);
                    }
                }
                Some(DragOutcome::PersistElements(id, els)) => {
                    if !island_window::persist_widget_elements(&id, els) {
                        island_window::resync_desktop_widgets();
                    }
                }
                Some(DragOutcome::PersistGeometry(id, (x, y, w, h))) => {
                    if !island_window::persist_widget_geometry(&id, x, y, w, h) {
                        island_window::resync_desktop_widgets();
                    }
                }
                None => {}
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            // A stale CAPTURECHANGED notification from a previous drag can arrive after the next
            // drag already called SetCapture again (notably with synthetic input). If we still
            // own capture, ignore it so the new drag is not cancelled.
            let still_captured = unsafe { GetCapture() } == hwnd;
            if !still_captured {
                if let Some(ctx) = ctx_mut(hwnd) {
                    let had_guides = ctx.guide_x.is_some() || ctx.guide_y.is_some();
                    ctx.drag = None;
                    ctx.guide_x = None;
                    ctx.guide_y = None;
                    if had_guides {
                        ctx.render();
                    }
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            sticky_editor::finish_for_card(hwnd);
            // Defer the popup: `show_popup_menu` runs its own message loop and performs a
            // foreground handshake. Entering that synchronously from this callback re-enters the
            // card's window procedure with activation/focus messages.
            let _ = PostMessageW(hwnd, WM_APP_WIDGET_CONTEXT_MENU, WPARAM(0), LPARAM(0));
            LRESULT(0)
        }
        WM_APP_WIDGET_CONTEXT_MENU => {
            show_context_menu(hwnd);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            sticky_editor::finish_for_card(hwnd);
            if let Some(ctx) = ctx_mut(hwnd) {
                ctx.dpi = scale_of(hwnd);
                ctx.render();
                ctx.apply_z_order();
            }
            LRESULT(0)
        }
        WM_WINDOWPOSCHANGING => {
            if lparam.0 != 0 {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WidgetCtx;
                if !ptr.is_null() && (*ptr).cfg.layer == WidgetLayer::Desktop {
                    let wp = &mut *(lparam.0 as *mut WINDOWPOS);
                    if (wp.flags & SWP_NOZORDER).0 == 0 {
                        wp.hwndInsertAfter = HWND_BOTTOM;
                    }
                }
            }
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
