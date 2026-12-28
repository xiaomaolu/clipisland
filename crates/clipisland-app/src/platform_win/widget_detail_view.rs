//! In-window "detail layer" of the desktop-card manager (inside the settings window).
//!
//! Hosted as a child HWND covering the settings content area (`x >= SIDEBAR_W`). All controls
//! except text input fields are Direct2D self-drawn using `ThemePalette` and `TypographyContext`.
//! Native `EDIT` child controls sit inside rounded fields so IME/clipboard remain native.

use crate::platform_win::element_art::draw_element_art;
use crate::platform_win::island_window;
use crate::platform_win::net_monitor::{self, AdapterInfo};
use crate::platform_win::typography::TypographyContext;
use crate::platform_win::widget_card_view::{
    chart_window_label, draw_card_ex, live_data_for_preview, traffic_mode_badge,
};
use crate::ui_model::{ThemePalette, UiRadius};
use clipisland_core::widgets::{
    legacy_recommended_network_size, normalize_hex_color, parse_hex_color, recommended_network_size, DesktopWidgetConfig,
    ElementArt, LatencyDisplay, LossDisplay, SpeedUnit, TrafficMode, WidgetKind, WidgetLayer, NETWORK_CARD_ID,
    WIDGET_MAX_BODY_CHARS, WIDGET_MAX_TITLE_CHARS,
};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::core::{w, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush, D2D1_ELLIPSE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, InvalidateRect, ScreenToClient,
    SetBkColor, SetTextColor, HBRUSH, HDC, HFONT, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{SetWindowTheme, EM_SETLIMITTEXT};
use windows::Win32::UI::Controls::Dialogs::{ChooseColorW, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos, GetDlgItem,
    GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, LoadCursorW, MoveWindow, PostMessageW,
    RegisterClassW, SendMessageW, SetCursor, SetTimer, KillTimer, SetWindowLongPtrW, SetWindowTextW,
    ShowWindow, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE, ES_WANTRETURN, GWLP_USERDATA, HMENU,
    IDC_ARROW, IDC_HAND, SW_HIDE, SW_SHOW, WM_APP, WM_COMMAND, WM_CTLCOLOREDIT, WM_DESTROY,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT, WM_SETCURSOR, WM_SETFONT,
    WM_SIZE, WM_TIMER, WNDCLASSW, WS_CHILD, WS_CLIPSIBLINGS, WS_CLIPCHILDREN, WS_TABSTOP, WS_VISIBLE,
    WS_VSCROLL, WINDOW_EX_STYLE, WINDOW_STYLE,
};

/// WM_APP offset 52 (net sampler uses +50; settings actions use +30..=+37).
pub const WM_WIDGET_DETAIL_ACTION: u32 = WM_APP + 52;

const DETAIL_CLASS: PCWSTR = w!("ClipIslandWidgetDetailClass");
const TIMER_PREVIEW_REFRESH: usize = 0x61;

const ID_TITLE: i32 = 201;
const ID_BODY: i32 = 202;
const ID_HEX_BASE: i32 = 210;
const ID_WIDTH: i32 = 220;
const ID_HEIGHT: i32 = 221;
const ID_RADIUS: i32 = 222;
const ID_OPACITY: i32 = 223;
const ID_BODY_SIZE: i32 = 224;
const ID_CITY: i32 = 225;

const EN_SETFOCUS: u32 = 0x0100;
const EN_KILLFOCUS: u32 = 0x0200;
const EN_CHANGE: u32 = 0x0300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailTarget {
    NewCard(WidgetKind),
    FixedNetwork,
    UserCard(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropKind {
    Adapter,
    ChartWindow,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxD {
    pub l: f32,
    pub t: f32,
    pub r: f32,
    pub b: f32,
}

impl BoxD {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.l && x <= self.r && y >= self.t && y <= self.b
    }
    fn w(&self) -> f32 {
        self.r - self.l
    }
    fn h(&self) -> f32 {
        self.b - self.t
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.l, top: self.t, right: self.r, bottom: self.b }
    }
}

fn b(l: f32, t: f32, r: f32, bot: f32) -> BoxD {
    BoxD { l, t, r, b: bot }
}

const PALETTE_TILE_COLS: usize = 4;
const PALETTE_TILE_W: f32 = 42.0;
const PALETTE_TILE_H: f32 = 44.0;
const PALETTE_TILE_GAP_X: f32 = 4.0;
const PALETTE_TILE_GAP_Y: f32 = 4.0;
const PALETTE_TILE_START_X: f32 = 333.0;
const PALETTE_TILE_START_Y: f32 = 292.0;

pub fn sticker_tile_rect(index: usize) -> BoxD {
    let col = index % PALETTE_TILE_COLS;
    let row = index / PALETTE_TILE_COLS;
    let l = PALETTE_TILE_START_X + col as f32 * (PALETTE_TILE_W + PALETTE_TILE_GAP_X);
    let t = PALETTE_TILE_START_Y + row as f32 * (PALETTE_TILE_H + PALETTE_TILE_GAP_Y);
    b(l, t, l + PALETTE_TILE_W, t + PALETTE_TILE_H)
}

#[cfg(test)]
pub fn sticker_tile_at(x: f32, y: f32) -> Option<usize> {
    (0..ElementArt::ALL.len()).find(|&i| sticker_tile_rect(i).contains(x, y))
}

/// Horizontal offset of the right preview column so it tracks window content width
/// while staying aligned beside the left form (min content width 534 keeps dx = 0).
pub fn right_col_dx(content_w: f32) -> f32 {
    ((content_w - 202.0).max(332.0) - 332.0).clamp(0.0, 240.0)
}

pub fn shift_box(r: BoxD, dx: f32) -> BoxD {
    b(r.l + dx, r.t, r.r + dx, r.b)
}

fn shift_rect(r: D2D_RECT_F, dx: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: r.left + dx, top: r.top, right: r.right + dx, bottom: r.bottom }
}

pub fn detail_content_w_dip(hwnd: HWND) -> f32 {
    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        ((rc.right - rc.left) as f32 / scale).max(1.0)
    }
}

pub fn detail_content_h_dip(hwnd: HWND) -> f32 {
    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        ((rc.bottom - rc.top) as f32 / scale).max(1.0)
    }
}

pub fn sticker_tile_rect_w(index: usize, content_w: f32) -> BoxD {
    shift_box(sticker_tile_rect(index), right_col_dx(content_w))
}

pub fn sticker_tile_at_w(x: f32, y: f32, content_w: f32) -> Option<usize> {
    (0..ElementArt::ALL.len()).find(|&i| sticker_tile_rect_w(i, content_w).contains(x, y))
}

pub struct DetailLayout {
    pub back: BoxD,
    pub title: BoxD,
    pub vis_switch: BoxD,
    pub through_switch: BoxD,
    pub width: BoxD,
    pub height: BoxD,
    pub radius: BoxD,
    pub swatches: [BoxD; 4],
    pub hex: [BoxD; 4],
    pub opacity: BoxD,
    pub body_size: BoxD,
    pub layer: BoxD,

    // Text & StickyNote
    pub body: Option<BoxD>,
    pub size_preset: Option<BoxD>,
    pub delete_sticker: Option<BoxD>,
    pub sticky_presets: [Option<BoxD>; 6],

    // Weather
    pub weather_city: Option<BoxD>,
    pub weather_unit: Option<BoxD>,
    pub weather_details: Option<BoxD>,
    pub weather_forecast: Option<BoxD>,
    pub weather_refresh: Option<BoxD>,

    // SystemMonitor
    pub sys_switches: [Option<BoxD>; 5],

    // Network-only (element toggles): down, up, chart, traffic, IP, MAC, gateway, latency, loss
    pub elem_switches: [Option<BoxD>; 9],
    pub latency_display: Option<BoxD>,
    pub loss_display: Option<BoxD>,
    pub adapter: Option<BoxD>,
    pub interval: Option<BoxD>,
    pub unit: Option<BoxD>,
    pub chart_win: Option<BoxD>,
    pub traffic_mode: Option<BoxD>,
    pub cycle_hours: Option<BoxD>,
    pub reset_now: Option<BoxD>,

    // Shared bottom & right
    pub cancel: BoxD,
    pub save: BoxD,
    pub reco_size: BoxD,
    pub reset_pos: BoxD,
}

/// Pure layout for current module and enabled display elements (fits `534 x 620` content area).
pub fn detail_layout(cfg: &DesktopWidgetConfig) -> DetailLayout {
    let kind = cfg.kind;
    let traffic_mode = cfg.traffic_mode;
    let show_chart = cfg.show_chart;
    let show_traffic = cfg.show_traffic;
    let sw = |i: usize| -> BoxD {
        let col = i % 2;
        let row = i / 2;
        let x = 20.0 + col as f32 * 152.0;
        b(x + 28.0, 145.0 + row as f32 * 24.0, x + 46.0, 162.0 + row as f32 * 24.0)
    };
    let hx = |i: usize| -> BoxD {
        let col = i % 2;
        let row = i / 2;
        let x = 20.0 + col as f32 * 152.0;
        b(x + 50.0, 142.0 + row as f32 * 24.0, x + 146.0, 166.0 + row as f32 * 24.0)
    };
    let is_net = kind.is_network();
    let mut elem_switches: [Option<BoxD>; 9] = [None; 9];
    if is_net {
        let cols = [20.0f32, 118.0, 216.0];
        let rows = [272.0f32, 296.0, 320.0];
        for (i, slot) in elem_switches.iter_mut().enumerate() {
            let x = cols[i % 3];
            let y = rows[i / 3];
            *slot = Some(b(x, y, x + 90.0, y + 20.0));
        }
    }

    let mut sticky_presets: [Option<BoxD>; 6] = [None; 6];
    if kind.is_sticky_note() {
        for (i, slot) in sticky_presets.iter_mut().enumerate() {
            let col = (i % 3) as f32;
            let row = (i / 3) as f32;
            let l = 332.0 + col * 62.0;
            let t = 288.0 + row * 28.0;
            *slot = Some(b(l, t, l + 56.0, t + 23.0));
        }
    }

    let mut sys_switches: [Option<BoxD>; 5] = [None; 5];
    if kind.is_system_monitor() {
        for (i, slot) in sys_switches.iter_mut().enumerate() {
            let y = 282.0 + i as f32 * 34.0;
            *slot = Some(b(20.0, y, 316.0, y + 24.0));
        }
    }

    let (weather_city, weather_unit, weather_details, weather_forecast, weather_refresh) =
        if kind.is_weather() {
            (
                Some(b(76.0, 282.0, 316.0, 306.0)),
                Some(b(92.0, 336.0, 316.0, 360.0)),
                Some(b(20.0, 374.0, 316.0, 398.0)),
                Some(b(20.0, 410.0, 316.0, 434.0)),
                Some(b(20.0, 452.0, 152.0, 480.0)),
            )
        } else {
            (None, None, None, None, None)
        };

    let mut cur = 344.0f32;
    let latency_display = if is_net && cfg.show_latency {
        let r = Some(b(110.0, cur, 318.0, cur + 22.0));
        cur += 26.0;
        r
    } else {
        None
    };
    let loss_display = if is_net && cfg.show_packet_loss {
        let r = Some(b(110.0, cur, 318.0, cur + 22.0));
        cur += 26.0;
        r
    } else {
        None
    };
    if latency_display.is_some() || loss_display.is_some() {
        cur += 2.0;
    }
    let adapter = if is_net {
        let r = Some(b(76.0, cur, 318.0, cur + 22.0));
        cur += 27.0;
        r
    } else {
        None
    };
    let interval = if is_net { Some(b(46.0, cur, 216.0, cur + 22.0)) } else { None };
    let unit = if is_net { Some(b(248.0, cur, 318.0, cur + 22.0)) } else { None };
    if is_net {
        cur += 27.0;
    }
    let chart_win = if is_net && show_chart {
        let r = Some(b(76.0, cur, 318.0, cur + 22.0));
        cur += 27.0;
        r
    } else {
        None
    };
    let traffic_mode_box = if is_net && show_traffic {
        let r = Some(b(76.0, cur, 318.0, cur + 22.0));
        cur += 27.0;
        r
    } else {
        None
    };
    let cycle_hours_box = if is_net && show_traffic && traffic_mode == TrafficMode::Cycle {
        let r = Some(b(76.0, cur, 318.0, cur + 22.0));
        cur += 27.0;
        r
    } else {
        None
    };
    let reset_now_box = if is_net && show_traffic {
        Some(b(20.0, cur, 142.0, cur + 26.0))
    } else {
        None
    };
    DetailLayout {
        back: b(20.0, 10.0, 112.0, 36.0),
        title: b(76.0, 58.0, 318.0, 82.0),
        vis_switch: b(20.0, 88.0, 164.0, 110.0),
        through_switch: b(176.0, 88.0, 318.0, 110.0),
        width: b(38.0, 116.0, 114.0, 138.0),
        height: b(140.0, 116.0, 216.0, 138.0),
        radius: b(248.0, 116.0, 318.0, 138.0),
        swatches: [sw(0), sw(1), sw(2), sw(3)],
        hex: [hx(0), hx(1), hx(2), hx(3)],
        opacity: b(74.0, 194.0, 166.0, 214.0),
        body_size: b(226.0, 194.0, 318.0, 214.0),
        layer: b(76.0, 220.0, 318.0, 240.0),
        body: if kind == WidgetKind::Text || kind.is_sticky_note() {
            Some(b(20.0, 274.0, 318.0, 546.0))
        } else {
            None
        },
        size_preset: if kind == WidgetKind::Text { Some(b(332.0, 464.0, 516.0, 486.0)) } else { None },
        delete_sticker: if kind == WidgetKind::Text { Some(b(332.0, 494.0, 516.0, 520.0)) } else { None },
        sticky_presets,
        weather_city,
        weather_unit,
        weather_details,
        weather_forecast,
        weather_refresh,
        sys_switches,
        elem_switches,
        latency_display,
        loss_display,
        adapter,
        interval,
        unit,
        chart_win,
        traffic_mode: traffic_mode_box,
        cycle_hours: cycle_hours_box,
        reset_now: reset_now_box,
        cancel: b(346.0, 574.0, 426.0, 604.0),
        save: b(436.0, 574.0, 516.0, 604.0),
        reco_size: b(332.0, 290.0, 516.0, 316.0),
        reset_pos: b(332.0, 350.0, 516.0, 376.0),
    }
}

/// Extra downward offset for footer buttons so they stay near the bottom on tall windows.
pub fn footer_dy(content_h: f32) -> f32 {
    (content_h - 620.0).max(0.0)
}

fn shift_box_y(r: BoxD, dy: f32) -> BoxD {
    b(r.l, r.t + dy, r.r, r.b + dy)
}

/// Layout adjusted for actual detail child size (`content_w`, `content_h`) in DIP.
pub fn detail_layout_w(cfg: &DesktopWidgetConfig, content_w: f32, content_h: f32) -> DetailLayout {
    let mut l = detail_layout(cfg);
    let dx = right_col_dx(content_w);
    let dy = footer_dy(content_h);
    l.reco_size = shift_box(l.reco_size, dx);
    l.reset_pos = shift_box(l.reset_pos, dx);
    l.size_preset = l.size_preset.map(|r| shift_box(r, dx));
    l.delete_sticker = l.delete_sticker.map(|r| shift_box(r, dx));
    for slot in &mut l.sticky_presets {
        *slot = slot.map(|r| shift_box(r, dx));
    }
    l.cancel = shift_box_y(shift_box(l.cancel, dx), dy);
    l.save = shift_box_y(shift_box(l.save, dx), dy);
    l
}

struct DetailD2d {
    _factory: ID2D1Factory,
    typo: TypographyContext,
    rt: ID2D1HwndRenderTarget,
    font_body: IDWriteTextFormat,
    font_bold: IDWriteTextFormat,
    font_small: IDWriteTextFormat,
    font_seg: IDWriteTextFormat,
    font_wrap: IDWriteTextFormat,
}

struct DetailState {
    hwnd: HWND,
    parent: HWND,
    target: DetailTarget,
    draft: DesktopWidgetConfig,
    dark: bool,
    scale: f32,
    font: HFONT,
    field_brush: HBRUSH,
    focused: Option<i32>,
    selected_sticker: Option<usize>,
    open_dropdown: Option<DropKind>,
    dropdown_scroll: usize,
    adapters: Vec<AdapterInfo>,
    d2d: Option<DetailD2d>,
}

thread_local! {
    static DETAIL_HWND: RefCell<Option<HWND>> = const { RefCell::new(None) };
    static SAVE_SLOT: RefCell<Option<(DetailTarget, DesktopWidgetConfig)>> = const { RefCell::new(None) };
    static PARENT_SIDEBAR_W: RefCell<f32> = const { RefCell::new(166.0) };
}

pub fn is_open() -> bool {
    DETAIL_HWND.with(|s| {
        s.borrow()
            .map(|h| unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(h).as_bool() })
            .unwrap_or(false)
    })
}

pub fn take_save_request() -> Option<(DetailTarget, DesktopWidgetConfig)> {
    SAVE_SLOT.with(|s| s.borrow_mut().take())
}

pub fn invalidate_preview() {
    if let Some(hwnd) = DETAIL_HWND.with(|s| *s.borrow()) {
        unsafe {
            if windows::Win32::UI::WindowsAndMessaging::IsWindow(hwnd).as_bool() {
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
    }
}

pub fn open(settings_hwnd: HWND, target: DetailTarget, draft: DesktopWidgetConfig, dark: bool, sidebar_w: f32) {
    close(settings_hwnd);
    SAVE_SLOT.with(|s| *s.borrow_mut() = None);
    PARENT_SIDEBAR_W.with(|s| *s.borrow_mut() = sidebar_w);

    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else {
            return;
        };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(detail_wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: DETAIL_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let dpi = GetDpiForWindow(settings_hwnd).max(96);
        let scale = dpi as f32 / 96.0;
        let mut crc = RECT::default();
        let _ = GetClientRect(settings_hwnd, &mut crc);
        let child_x_px = (sidebar_w * scale).round() as i32;
        let child_w_px = ((crc.right - crc.left) - child_x_px).max(1);
        let child_h_px = (crc.bottom - crc.top).max(1);

        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            DETAIL_CLASS,
            w!("布吉岛桌面卡详情"),
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
            child_x_px,
            0,
            child_w_px,
            child_h_px,
            settings_hwnd,
            None,
            hinst,
            None,
        ) else {
            return;
        };

        let font = CreateFontW(-(13.0 * scale).round() as i32, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, w!("Microsoft YaHei UI"));
        let field_brush = CreateSolidBrush(rgb_to_colorref(field_rgb(dark)));
        let mut draft_norm = draft;
        draft_norm.normalize();
        let is_net = draft_norm.kind.is_network();
        let adapters = net_monitor::list_adapters();

        let st = Box::new(DetailState {
            hwnd,
            parent: settings_hwnd,
            target,
            draft: draft_norm,
            dark,
            scale,
            font,
            field_brush,
            focused: None,
            selected_sticker: None,
            open_dropdown: None,
            dropdown_scroll: 0,
            adapters,
            d2d: init_detail_d2d(hwnd).ok(),
        });
        let ptr = Box::into_raw(st);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        DETAIL_HWND.with(|s| *s.borrow_mut() = Some(hwnd));

        create_native_edits(hwnd, &(*ptr).draft, font);
        position_native_edits(hwnd, &(*ptr).draft);
        let _ = SetTimer(hwnd, TIMER_PREVIEW_REFRESH, 1000, None);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = InvalidateRect(hwnd, None, false);
        let _ = InvalidateRect(settings_hwnd, None, false);

        if is_net {
            island_window::set_widget_preview_net_demand(Some((*ptr).draft.net_if_index));
        }
        if (*ptr).draft.kind.is_system_monitor() {
            island_window::set_widget_preview_sys_demand(true);
        }
        if (*ptr).draft.kind.is_weather() {
            island_window::refresh_weather_city(&(*ptr).draft.weather_city);
        }
        if let Ok(first) = GetDlgItem(hwnd, ID_TITLE) {
            let _ = SetFocus(first);
        }
    }
}

pub fn close(settings_hwnd: HWND) {
    let hwnd = DETAIL_HWND.with(|s| s.borrow_mut().take());
    island_window::set_widget_preview_net_demand(None);
    island_window::set_widget_preview_sys_demand(false);
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = DestroyWindow(hwnd);
            let _ = InvalidateRect(settings_hwnd, None, false);
        }
    }
}

pub fn sync_bounds(settings_hwnd: HWND) {
    if let Some(hwnd) = DETAIL_HWND.with(|s| *s.borrow()) {
        unsafe {
            if windows::Win32::UI::WindowsAndMessaging::IsWindow(hwnd).as_bool() {
                let sidebar_w = PARENT_SIDEBAR_W.with(|s| *s.borrow());
                let scale = GetDpiForWindow(settings_hwnd).max(96) as f32 / 96.0;
                let mut crc = RECT::default();
                let _ = GetClientRect(settings_hwnd, &mut crc);
                let x = (sidebar_w * scale).round() as i32;
                let w = ((crc.right - crc.left) - x).max(1);
                let h = (crc.bottom - crc.top).max(1);
                let _ = MoveWindow(hwnd, x, 0, w, h, false);
            } else {
                DETAIL_HWND.with(|s| *s.borrow_mut() = None);
            }
        }
    }
}

fn field_rgb(dark: bool) -> [f32; 3] {
    if dark { [0.116, 0.124, 0.144] } else { [1.0, 1.0, 1.0] }
}

fn field_rgba(dark: bool) -> [f32; 4] {
    let [r, g, b] = field_rgb(dark);
    [r, g, b, 1.0]
}

fn input_border(dark: bool) -> [f32; 4] {
    if dark { [1.0, 1.0, 1.0, 0.12] } else { [0.059, 0.090, 0.165, 0.16] }
}

fn rgb_to_colorref(rgb: [f32; 3]) -> COLORREF {
    let r = (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u32;
    COLORREF(r | (g << 8) | (b << 16))
}

fn solid(rgba: [f32; 4]) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: rgba[0], g: rgba[1], b: rgba[2], a: rgba[3] }
}

unsafe fn init_detail_d2d(hwnd: HWND) -> windows::core::Result<DetailD2d> {
    let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
    let typo = TypographyContext::shared()?;
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let rt = factory.CreateHwndRenderTarget(
        &D2D1_RENDER_TARGET_PROPERTIES::default(),
        &D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U {
                width: (rc.right - rc.left).max(1) as u32,
                height: (rc.bottom - rc.top).max(1) as u32,
            },
            ..Default::default()
        },
    )?;
    let dpi = GetDpiForWindow(hwnd);
    if dpi > 0 {
        rt.SetDpi(dpi as f32, dpi as f32);
    }
    let mk = |size: f32, weight: DWRITE_FONT_WEIGHT| -> windows::core::Result<IDWriteTextFormat> {
        let f = typo.create_ui_format(weight, size)?;
        let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        Ok(f)
    };
    let font_body = mk(12.0, DWRITE_FONT_WEIGHT_NORMAL)?;
    let font_bold = mk(12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
    let font_small = mk(11.0, DWRITE_FONT_WEIGHT_NORMAL)?;
    let font_seg = mk(11.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
    let _ = font_seg.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
    let font_wrap = mk(11.0, DWRITE_FONT_WEIGHT_NORMAL)?;
    let _ = font_wrap.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
    let _ = font_wrap.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
    Ok(DetailD2d { _factory: factory, typo, rt, font_body, font_bold, font_small, font_seg, font_wrap })
}

unsafe fn add_edit(parent: HWND, id: i32, text: &str, multiline: bool, limit: usize, font: HFONT) -> HWND {
    let wide: Vec<u16> = OsStr::new(text).encode_wide().chain(Some(0)).collect();
    let mut style = WS_CHILD.0 | WS_TABSTOP.0;
    if multiline {
        style |= ((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32) | WS_VSCROLL.0;
    } else {
        style |= ES_AUTOHSCROLL as u32;
    }
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("EDIT"),
        PCWSTR(wide.as_ptr()),
        WINDOW_STYLE(style),
        0,
        0,
        10,
        10,
        parent,
        HMENU(id as isize as *mut core::ffi::c_void),
        GetModuleHandleW(None).unwrap_or_default(),
        None,
    )
    .unwrap_or_default();
    if !hwnd.is_invalid() {
        let _ = SendMessageW(hwnd, WM_SETFONT, WPARAM(font.0 as isize as usize), LPARAM(1));
        let _ = SendMessageW(hwnd, EM_SETLIMITTEXT, WPARAM(limit), LPARAM(0));
        let _ = SetWindowTheme(hwnd, w!("DarkMode_Explorer"), PCWSTR::null());
    }
    hwnd
}

unsafe fn create_native_edits(parent: HWND, cfg: &DesktopWidgetConfig, font: HFONT) {
    add_edit(parent, ID_TITLE, &cfg.title, false, WIDGET_MAX_TITLE_CHARS, font);
    add_edit(parent, ID_BODY, &cfg.body, true, WIDGET_MAX_BODY_CHARS, font);
    for (i, val) in [&cfg.bg_color, &cfg.title_color, &cfg.text_color, &cfg.accent_color].iter().enumerate() {
        add_edit(parent, ID_HEX_BASE + i as i32, val, false, 16, font);
    }
    add_edit(parent, ID_WIDTH, &cfg.width.to_string(), false, 8, font);
    add_edit(parent, ID_HEIGHT, &cfg.height.to_string(), false, 8, font);
    add_edit(parent, ID_RADIUS, &cfg.corner_radius.to_string(), false, 8, font);
    add_edit(parent, ID_OPACITY, &format!("{:.0}", cfg.opacity * 100.0), false, 8, font);
    add_edit(parent, ID_BODY_SIZE, &fmt_num(cfg.body_size), false, 8, font);
    add_edit(parent, ID_CITY, &cfg.weather_city, false, 48, font);
}

unsafe fn position_native_edits(hwnd: HWND, cfg: &DesktopWidgetConfig) {
    let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
    let l = detail_layout_w(cfg, detail_content_w_dip(hwnd), detail_content_h_dip(hwnd));
    let place = |id: i32, r: BoxD, multiline: bool, visible: bool| {
        if let Ok(ctl) = GetDlgItem(hwnd, id) {
            let (il, it, iw, ih) = if multiline {
                (r.l + 8.0, r.t + 6.0, r.w() - 24.0, r.h() - 12.0)
            } else {
                (r.l + 6.0, r.t + 2.0, r.w() - 12.0, r.h() - 4.0)
            };
            let _ = MoveWindow(
                ctl,
                (il * scale).round() as i32,
                (it * scale).round() as i32,
                (iw.max(4.0) * scale).round() as i32,
                (ih.max(4.0) * scale).round() as i32,
                true,
            );
            let _ = ShowWindow(ctl, if visible { SW_SHOW } else { SW_HIDE });
        }
    };
    place(ID_TITLE, l.title, false, true);
    if let Some(br) = l.body {
        place(ID_BODY, br, true, true);
    } else if let Ok(ctl) = GetDlgItem(hwnd, ID_BODY) {
        let _ = ShowWindow(ctl, SW_HIDE);
    }
    if let Some(cr) = l.weather_city {
        place(ID_CITY, cr, false, true);
    } else if let Ok(ctl) = GetDlgItem(hwnd, ID_CITY) {
        let _ = ShowWindow(ctl, SW_HIDE);
    }
    for i in 0..4 {
        place(ID_HEX_BASE + i as i32, l.hex[i], false, true);
    }
    place(ID_WIDTH, l.width, false, true);
    place(ID_HEIGHT, l.height, false, true);
    place(ID_RADIUS, l.radius, false, true);
    place(ID_OPACITY, l.opacity, false, true);
    place(ID_BODY_SIZE, l.body_size, false, true);
}

fn fmt_num(v: f32) -> String {
    if (v - v.round()).abs() < 0.05 {
        format!("{:.0}", v)
    } else {
        format!("{:.1}", v)
    }
}

fn get_text(hwnd: HWND, id: i32) -> String {
    unsafe {
        let Ok(ctl) = GetDlgItem(hwnd, id) else {
            return String::new();
        };
        let len = GetWindowTextLengthW(ctl);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 2];
        let n = GetWindowTextW(ctl, &mut buf);
        if n <= 0 {
            String::new()
        } else {
            String::from_utf16_lossy(&buf[..n as usize])
        }
    }
}

fn set_edit_text(hwnd: HWND, id: i32, text: &str) {
    unsafe {
        if let Ok(ctl) = GetDlgItem(hwnd, id) {
            let wide: Vec<u16> = OsStr::new(text).encode_wide().chain(Some(0)).collect();
            let _ = SetWindowTextW(ctl, PCWSTR(wide.as_ptr()));
        }
    }
}

fn get_num(hwnd: HWND, id: i32, default: f32) -> f32 {
    get_text(hwnd, id).trim().parse::<f32>().ok().filter(|v| v.is_finite()).unwrap_or(default)
}

fn hex_ids() -> [i32; 4] {
    [ID_HEX_BASE, ID_HEX_BASE + 1, ID_HEX_BASE + 2, ID_HEX_BASE + 3]
}

fn draft_with_inputs(hwnd: HWND, base: &DesktopWidgetConfig) -> DesktopWidgetConfig {
    let mut cfg = base.clone();
    cfg.title = get_text(hwnd, ID_TITLE);
    cfg.body = get_text(hwnd, ID_BODY);
    cfg.weather_city = get_text(hwnd, ID_CITY);
    let fields = [cfg.bg_color.clone(), cfg.title_color.clone(), cfg.text_color.clone(), cfg.accent_color.clone()];
    for (i, id) in hex_ids().iter().enumerate() {
        let norm = normalize_hex_color(&get_text(hwnd, *id), &fields[i]);
        match i {
            0 => cfg.bg_color = norm,
            1 => cfg.title_color = norm,
            2 => cfg.text_color = norm,
            _ => cfg.accent_color = norm,
        }
    }
    cfg.width = get_num(hwnd, ID_WIDTH, cfg.width as f32).round() as i32;
    cfg.height = get_num(hwnd, ID_HEIGHT, cfg.height as f32).round() as i32;
    cfg.corner_radius = get_num(hwnd, ID_RADIUS, cfg.corner_radius as f32).round() as i32;
    cfg.opacity = get_num(hwnd, ID_OPACITY, cfg.opacity * 100.0) / 100.0;
    cfg.body_size = get_num(hwnd, ID_BODY_SIZE, cfg.body_size);
    cfg.normalize();
    cfg
}

fn sync_size_inputs(hwnd: HWND, cfg: &DesktopWidgetConfig) {
    set_edit_text(hwnd, ID_WIDTH, &cfg.width.to_string());
    set_edit_text(hwnd, ID_HEIGHT, &cfg.height.to_string());
}

fn state(hwnd: HWND) -> Option<&'static DetailState> {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const DetailState;
        if ptr.is_null() { None } else { Some(&*ptr) }
    }
}

fn state_mut(hwnd: HWND) -> Option<&'static mut DetailState> {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DetailState;
        if ptr.is_null() { None } else { Some(&mut *ptr) }
    }
}

/// Pure toggle of one of the 9 network element switches (0..=8):
/// down, up, chart, traffic, local IP, MAC, gateway, latency, packet loss.
/// Returns `true` if toggled (false when rejected because all elements would be off).
/// Auto-follows the recommended size only if size currently matches previous combination's default.
pub fn toggle_element_flag(draft: &mut DesktopWidgetConfig, which: usize) -> bool {
    let prev_reco = recommended_network_size(draft);
    let prev_size = (draft.width, draft.height);
    let prev_is_default = prev_size == prev_reco
        || (!draft.show_info() && !draft.show_probe() && prev_size == legacy_recommended_network_size(draft));
    match which {
        0 => draft.show_down_speed = !draft.show_down_speed,
        1 => draft.show_up_speed = !draft.show_up_speed,
        2 => draft.show_chart = !draft.show_chart,
        3 => draft.show_traffic = !draft.show_traffic,
        4 => draft.show_local_ip = !draft.show_local_ip,
        5 => draft.show_mac_address = !draft.show_mac_address,
        6 => draft.show_gateway = !draft.show_gateway,
        7 => draft.show_latency = !draft.show_latency,
        8 => draft.show_packet_loss = !draft.show_packet_loss,
        _ => return false,
    }
    if !draft.any_display_enabled() {
        // Restore so at least one element stays on
        match which {
            0 => draft.show_down_speed = true,
            1 => draft.show_up_speed = true,
            2 => draft.show_chart = true,
            3 => draft.show_traffic = true,
            4 => draft.show_local_ip = true,
            5 => draft.show_mac_address = true,
            6 => draft.show_gateway = true,
            7 => draft.show_latency = true,
            _ => draft.show_packet_loss = true,
        }
        return false;
    }
    if prev_is_default {
        let next = recommended_network_size(draft);
        draft.width = next.0;
        draft.height = next.1;
    }
    true
}

unsafe fn mk_brush(rt: &ID2D1HwndRenderTarget, rgba: [f32; 4]) -> Option<ID2D1SolidColorBrush> {
    rt.CreateSolidColorBrush(&solid(rgba), None).ok()
}

unsafe fn draw_box_brush(rt: &ID2D1HwndRenderTarget, r: BoxD, radius: f32, brush: &ID2D1SolidColorBrush) {
    rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }, brush);
}

unsafe fn draw_str(rt: &ID2D1HwndRenderTarget, fmt: &IDWriteTextFormat, text: &str, rect: D2D_RECT_F, brush: &ID2D1SolidColorBrush, align: i32) {
    match align {
        1 => {
            let _ = fmt.SetTextAlignment(windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_TRAILING);
        }
        2 => {
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        }
        _ => {
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        }
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    rt.DrawText(&wide, fmt, &rect, brush, windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
}

unsafe fn draw_input_bg(rt: &ID2D1HwndRenderTarget, r: BoxD, focused: bool, dark: bool, accent: [f32; 4]) {
    let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL };
    if let Some(b) = mk_brush(rt, field_rgba(dark)) {
        rt.FillRoundedRectangle(&rr, &b);
    }
    if let Some(b) = mk_brush(rt, if focused { accent } else { input_border(dark) }) {
        rt.DrawRoundedRectangle(&rr, &b, if focused { 1.5 } else { 1.0 }, None);
    }
}

unsafe fn draw_toggle(rt: &ID2D1HwndRenderTarget, box_r: BoxD, checked: bool, pal: &ThemePalette) {
    let sx = box_r.r - 34.0;
    let sy = box_r.t + (box_r.h() - 18.0) * 0.5;
    if let Some(b_track) = mk_brush(rt, if checked { pal.accent } else { pal.row_selected }) {
        rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: sx, top: sy, right: sx + 34.0, bottom: sy + 18.0 }, radiusX: 9.0, radiusY: 9.0 }, &b_track);
    }
    if let Some(b_knob) = mk_brush(rt, [1.0, 1.0, 1.0, 1.0]) {
        let knob_x = if checked { sx + 24.0 } else { sx + 9.0 };
        rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: knob_x, y: sy + 9.0 }, radiusX: 6.5, radiusY: 6.5 }, &b_knob);
    }
}

unsafe fn draw_segmented(
    rt: &ID2D1HwndRenderTarget,
    d2d: &DetailD2d,
    r: BoxD,
    labels: &[&str],
    selected: usize,
    pal: &ThemePalette,
) {
    if let Some(b_track) = mk_brush(rt, pal.row_selected) {
        draw_box_brush(rt, r, 7.0, &b_track);
    }
    let n = labels.len().max(1);
    let cw = r.w() / n as f32;
    for (i, label) in labels.iter().enumerate() {
        let cell = b(r.l + i as f32 * cw, r.t, r.l + (i + 1) as f32 * cw, r.b);
        let on = i == selected;
        if on {
            if let Some(b_on) = mk_brush(rt, pal.accent) {
                draw_box_brush(rt, b(cell.l + 1.5, cell.t + 1.5, cell.r - 1.5, cell.b - 1.5), 5.5, &b_on);
            }
        }
        if let Some(b_txt) = mk_brush(rt, if on { [1.0, 1.0, 1.0, 1.0] } else { pal.ink_secondary }) {
            draw_str(rt, &d2d.font_seg, label, cell.d2d(), &b_txt, 2);
        }
    }
}

unsafe fn draw_button(rt: &ID2D1HwndRenderTarget, d2d: &DetailD2d, r: BoxD, label: &str, primary: bool, danger: bool, pal: &ThemePalette) {
    if let Some(b_bg) = mk_brush(rt, if primary { pal.accent } else { pal.row_selected }) {
        draw_box_brush(rt, r, 7.0, &b_bg);
    }
    let txt_col = if primary {
        [1.0, 1.0, 1.0, 1.0]
    } else if danger {
        pal.status_danger
    } else {
        pal.ink_primary
    };
    if let Some(b_t) = mk_brush(rt, txt_col) {
        draw_str(rt, &d2d.font_seg, label, r.d2d(), &b_t, 2);
    }
}

const INTERVAL_PRESETS: [u32; 4] = [500, 1_000, 2_000, 5_000];
const CYCLE_PRESETS_H: [i64; 4] = [1, 6, 24, 168];
const CHART_WIN_PRESETS_S: [u32; 5] = [30, 60, 300, 900, 3_600];
const STICKER_SIZE_PRESETS: [f32; 3] = [30.0, 44.0, 64.0];

fn adapter_choices(adapters: &[AdapterInfo]) -> Vec<(i32, String)> {
    let mut out = vec![(0, "自动（活动物理网卡汇总）".to_string())];
    for a in adapters {
        let st = if a.is_up { "" } else { "（未连接）" };
        out.push((a.index as i32, format!("{} #{}{}", a.name, a.index, st)));
    }
    out
}

fn dropdown_labels(kind: DropKind, adapters: &[AdapterInfo]) -> Vec<String> {
    match kind {
        DropKind::Adapter => adapter_choices(adapters).into_iter().map(|(_, l)| l).collect(),
        DropKind::ChartWindow => CHART_WIN_PRESETS_S.iter().map(|&s| chart_window_label(s)).collect(),
    }
}

const DROPDOWN_ROW_H: f32 = 24.0;

fn dropdown_panel_box(anchor: BoxD, count: usize) -> BoxD {
    let rows = count.max(1).min(7) as f32;
    b(anchor.l, anchor.b + 3.0, anchor.r, anchor.b + 3.0 + rows * DROPDOWN_ROW_H + 6.0)
}

fn dropdown_hit(count: usize, scroll: usize, anchor: BoxD, x: f32, y: f32) -> Option<usize> {
    let panel = dropdown_panel_box(anchor, count);
    if !panel.contains(x, y) || count == 0 {
        return None;
    }
    let max_rows = count.min(7);
    let offset = y - (panel.t + 3.0);
    if offset >= (max_rows as f32) * DROPDOWN_ROW_H {
        return None;
    }
    let row = (offset / DROPDOWN_ROW_H).floor() as usize;
    if scroll + row < count { Some(row) } else { None }
}

fn max_dropdown_scroll(count: usize) -> usize {
    count.saturating_sub(7)
}

unsafe fn draw_dropdown_box(rt: &ID2D1HwndRenderTarget, d2d: &DetailD2d, r: BoxD, text: &str, open: bool, pal: &ThemePalette) {
    if let Some(b_bg) = mk_brush(rt, pal.row_selected) {
        draw_box_brush(rt, r, 7.0, &b_bg);
    }
    if let Some(b_bd) = mk_brush(rt, if open { pal.accent } else { pal.hairline }) {
        rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL }, &b_bd, 1.0, None);
    }
    if let Some(b_txt) = mk_brush(rt, pal.ink_primary) {
        draw_str(rt, &d2d.font_body, text, D2D_RECT_F { left: r.l + 8.0, top: r.t, right: r.r - 20.0, bottom: r.b }, &b_txt, 0);
        draw_str(rt, &d2d.font_small, if open { "▴" } else { "▾" }, D2D_RECT_F { left: r.r - 20.0, top: r.t, right: r.r - 4.0, bottom: r.b }, &b_txt, 2);
    }
}

fn dropdown_anchor(layout: &DetailLayout, kind: DropKind) -> BoxD {
    match kind {
        DropKind::Adapter => layout.adapter.unwrap_or(layout.title),
        DropKind::ChartWindow => layout.chart_win.unwrap_or(layout.title),
    }
}

unsafe fn paint_dropdown_menu(
    rt: &ID2D1HwndRenderTarget,
    d2d: &DetailD2d,
    st: &DetailState,
    anchor: BoxD,
    labels: &[String],
    selected_idx: usize,
    pal: &ThemePalette,
) {
    let panel = dropdown_panel_box(anchor, labels.len());
    let shadow = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: panel.l + 2.0, top: panel.t + 4.0, right: panel.r + 2.0, bottom: panel.b + 4.0 },
        radiusX: UiRadius::CONTROL,
        radiusY: UiRadius::CONTROL,
    };
    if let Some(b_sh) = mk_brush(rt, [0.0, 0.0, 0.0, 0.32]) {
        rt.FillRoundedRectangle(&shadow, &b_sh);
    }
    if let Some(b_bg) = mk_brush(rt, if st.dark { [0.10, 0.11, 0.13, 1.0] } else { [0.99, 1.0, 1.0, 1.0] }) {
        draw_box_brush(rt, panel, 7.0, &b_bg);
    }
    if let Some(b_bd) = mk_brush(rt, pal.hairline) {
        rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: panel.d2d(), radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL }, &b_bd, 1.0, None);
    }
    let visible_rows = labels.len().min(7);
    let max_s = max_dropdown_scroll(labels.len());
    let scroll = st.dropdown_scroll.min(max_s);
    for row in 0..visible_rows {
        let idx = scroll + row;
        let Some(label) = labels.get(idx) else { break };
        let item = b(panel.l + 3.0, panel.t + 3.0 + row as f32 * DROPDOWN_ROW_H, panel.r - 3.0, panel.t + 3.0 + (row + 1) as f32 * DROPDOWN_ROW_H);
        let on = idx == selected_idx;
        if on {
            if let Some(b_sel) = mk_brush(rt, pal.row_selected) {
                draw_box_brush(rt, item, 4.0, &b_sel);
            }
        }
        if let Some(b_t) = mk_brush(rt, if on { pal.accent } else { pal.ink_primary }) {
            draw_str(rt, &d2d.font_small, label, D2D_RECT_F { left: item.l + 6.0, top: item.t, right: item.r - 4.0, bottom: item.b }, &b_t, 0);
        }
    }
}

fn current_dropdown_labels(st: &DetailState) -> Vec<String> {
    match st.open_dropdown {
        Some(k) => dropdown_labels(k, &st.adapters),
        None => Vec::new(),
    }
}

fn current_dropdown_selected(st: &DetailState) -> usize {
    match st.open_dropdown {
        Some(DropKind::Adapter) => adapter_choices(&st.adapters)
            .iter()
            .position(|(idx, _)| *idx == st.draft.net_if_index)
            .unwrap_or(0),
        Some(DropKind::ChartWindow) => CHART_WIN_PRESETS_S
            .iter()
            .position(|&s| s == st.draft.chart_window_secs)
            .unwrap_or(2),
        None => 0,
    }
}

unsafe fn paint_dropdown_overlay(rt: &ID2D1HwndRenderTarget, d2d: &DetailD2d, st: &DetailState, l: &DetailLayout, pal: &ThemePalette) {
    if let Some(k) = st.open_dropdown {
        let labels = current_dropdown_labels(st);
        let sel = current_dropdown_selected(st);
        paint_dropdown_menu(rt, d2d, st, dropdown_anchor(l, k), &labels, sel, pal);
    }
}

unsafe fn paint_detail(st: &DetailState) {
    let Some(ref d2d) = st.d2d else {
        return;
    };
    let rt = &d2d.rt;
    let pal = if st.dark { ThemePalette::DARK } else { ThemePalette::LIGHT };
    let dark = st.dark;
    let hwnd = st.hwnd;
    let content_w = detail_content_w_dip(hwnd);
    let dx = right_col_dx(content_w);
    let content_h = detail_content_h_dip(hwnd);
    let l = detail_layout_w(&st.draft, content_w, content_h);

    let rt_generic: windows::Win32::Graphics::Direct2D::ID2D1RenderTarget = rt.clone().into();
    d2d.typo.apply_render_target_tuning(&rt_generic, dark);
    rt.BeginDraw();
    rt.Clear(Some(&solid(pal.island_bg)));

    let (Some(b_ink1), Some(b_ink2), Some(b_ink3)) = (
        mk_brush(rt, pal.ink_primary),
        mk_brush(rt, pal.ink_secondary),
        mk_brush(rt, pal.ink_muted),
    ) else {
        let _ = rt.EndDraw(None, None);
        return;
    };

    // Header
    draw_button(rt, d2d, l.back, "‹ 列表", false, false, &pal);
    let heading = match st.target {
        DetailTarget::FixedNetwork => "编辑固定网络卡".to_string(),
        DetailTarget::NewCard(kind) => format!("新建{}", kind.label()),
        DetailTarget::UserCard(_) => format!("编辑{}", st.draft.kind.label()),
    };
    draw_str(rt, &d2d.font_bold, &heading, D2D_RECT_F { left: 122.0, top: 10.0, right: 250.0, bottom: 36.0 }, &b_ink1, 0);
    let badge = if st.target == DetailTarget::FixedNetwork { "内置固定" } else { st.draft.kind.short_badge() };
    draw_str(rt, &d2d.font_small, badge, D2D_RECT_F { left: 250.0, top: 12.0, right: 318.0, bottom: 36.0 }, &b_ink3, 0);
    if let Some(b_h) = mk_brush(rt, pal.hairline) {
        rt.DrawLine(D2D_POINT_2F { x: 14.0, y: 42.0 }, D2D_POINT_2F { x: content_w - 18.0, y: 42.0 }, &b_h, 1.0, None);
    }

    // Visual section group containers on the left form column for clear visual hierarchy
    let sec_bg = if st.dark { [1.0, 1.0, 1.0, 0.032] } else { [0.04, 0.07, 0.14, 0.028] };
    if let Some(b_sec) = mk_brush(rt, sec_bg) {
        draw_box_brush(rt, b(12.0, 48.0, 324.0, 245.0), 10.0, &b_sec);
        draw_box_brush(rt, b(12.0, 250.0, 324.0, 556.0), 10.0, &b_sec);
    }

    // General appearance section
    draw_str(rt, &d2d.font_small, "通用外观", D2D_RECT_F { left: 20.0, top: 44.0, right: 160.0, bottom: 58.0 }, &b_ink3, 0);
    draw_str(rt, &d2d.font_small, "标题", D2D_RECT_F { left: 20.0, top: 58.0, right: 74.0, bottom: 82.0 }, &b_ink2, 0);
    draw_input_bg(rt, l.title, st.focused == Some(ID_TITLE), dark, pal.accent);

    draw_str(rt, &d2d.font_small, "显示此卡", D2D_RECT_F { left: 20.0, top: 88.0, right: l.vis_switch.r - 38.0, bottom: 110.0 }, &b_ink1, 0);
    draw_toggle(rt, l.vis_switch, st.draft.visible, &pal);
    draw_str(rt, &d2d.font_small, "鼠标穿透", D2D_RECT_F { left: 176.0, top: 88.0, right: l.through_switch.r - 38.0, bottom: 110.0 }, &b_ink1, 0);
    draw_toggle(rt, l.through_switch, st.draft.click_through, &pal);

    draw_str(rt, &d2d.font_small, "宽", D2D_RECT_F { left: 20.0, top: 116.0, right: 36.0, bottom: 138.0 }, &b_ink2, 0);
    draw_input_bg(rt, l.width, st.focused == Some(ID_WIDTH), dark, pal.accent);
    draw_str(rt, &d2d.font_small, "高", D2D_RECT_F { left: 122.0, top: 116.0, right: 138.0, bottom: 138.0 }, &b_ink2, 0);
    draw_input_bg(rt, l.height, st.focused == Some(ID_HEIGHT), dark, pal.accent);
    draw_str(rt, &d2d.font_small, "圆角", D2D_RECT_F { left: 218.0, top: 116.0, right: 246.0, bottom: 138.0 }, &b_ink2, 0);
    draw_input_bg(rt, l.radius, st.focused == Some(ID_RADIUS), dark, pal.accent);

    let color_labels = ["背景", "标题", "文字", "强调"];
    for i in 0..4 {
        let col = (i % 2) as f32;
        let row = (i / 2) as f32;
        let x = 20.0 + col * 152.0;
        let y = 142.0 + row * 24.0;
        draw_str(rt, &d2d.font_small, color_labels[i], D2D_RECT_F { left: x, top: y, right: x + 26.0, bottom: y + 24.0 }, &b_ink2, 0);
        let sw = l.swatches[i];
        let hex_text = get_text(hwnd, hex_ids()[i]);
        let rgb = parse_hex_color(&hex_text).unwrap_or(field_rgb(dark));
        let rr = D2D1_ROUNDED_RECT { rect: sw.d2d(), radiusX: 5.0, radiusY: 5.0 };
        if let Some(b_c) = mk_brush(rt, [rgb[0], rgb[1], rgb[2], 1.0]) {
            rt.FillRoundedRectangle(&rr, &b_c);
        }
        draw_input_bg(rt, l.hex[i], st.focused == Some(hex_ids()[i]), dark, pal.accent);
    }

    draw_str(rt, &d2d.font_small, "透明度%", D2D_RECT_F { left: 20.0, top: 194.0, right: 72.0, bottom: 214.0 }, &b_ink2, 0);
    draw_input_bg(rt, l.opacity, st.focused == Some(ID_OPACITY), dark, pal.accent);
    draw_str(rt, &d2d.font_small, "字号", D2D_RECT_F { left: 174.0, top: 194.0, right: 224.0, bottom: 214.0 }, &b_ink2, 0);
    draw_input_bg(rt, l.body_size, st.focused == Some(ID_BODY_SIZE), dark, pal.accent);

    draw_str(rt, &d2d.font_small, "显示层级", D2D_RECT_F { left: 20.0, top: 220.0, right: 74.0, bottom: 240.0 }, &b_ink2, 0);
    draw_segmented(rt, d2d, l.layer, &["置顶显示", "桌面层"], if st.draft.layer == WidgetLayer::Desktop { 1 } else { 0 }, &pal);

    // Module section
    match st.draft.kind {
        WidgetKind::Text => {
            draw_str(rt, &d2d.font_small, "模块内容 · 正文（支持多行，桌面可拖动贴纸）", D2D_RECT_F { left: 20.0, top: 252.0, right: 318.0, bottom: 272.0 }, &b_ink3, 0);
            if let Some(br) = l.body {
                draw_input_bg(rt, br, st.focused == Some(ID_BODY), dark, pal.accent);
            }
        }
        WidgetKind::StickyNote => {
            draw_str(rt, &d2d.font_small, "便签正文（用 \"- [ ] \" 开头可生成桌面可勾选待办）", D2D_RECT_F { left: 20.0, top: 252.0, right: 318.0, bottom: 272.0 }, &b_ink3, 0);
            if let Some(br) = l.body {
                draw_input_bg(rt, br, st.focused == Some(ID_BODY), dark, pal.accent);
            }
        }
        WidgetKind::Weather => {
            draw_str(rt, &d2d.font_small, "天气卡设置（免费 Open-Meteo 实时天气，20 分钟自动刷新）", D2D_RECT_F { left: 20.0, top: 254.0, right: 318.0, bottom: 274.0 }, &b_ink3, 0);
            if let Some(cr) = l.weather_city {
                draw_str(rt, &d2d.font_small, "城市", D2D_RECT_F { left: 20.0, top: cr.t, right: 74.0, bottom: cr.b }, &b_ink2, 0);
                draw_input_bg(rt, cr, st.focused == Some(ID_CITY), dark, pal.accent);
                draw_str(rt, &d2d.font_small, "留空自动 IP 定位；支持中英文城市名（如 上海 / Beijing）", D2D_RECT_F { left: 20.0, top: cr.b + 4.0, right: 318.0, bottom: cr.b + 22.0 }, &b_ink3, 0);
            }
            if let Some(wu) = l.weather_unit {
                draw_str(rt, &d2d.font_small, "温度单位", D2D_RECT_F { left: 20.0, top: wu.t, right: 88.0, bottom: wu.b }, &b_ink2, 0);
                draw_segmented(rt, d2d, wu, &["摄氏 °C", "华氏 °F"], if st.draft.weather_fahrenheit { 1 } else { 0 }, &pal);
            }
            if let Some(wd) = l.weather_details {
                draw_str(rt, &d2d.font_small, "显示体感 / 湿度 / 风速", D2D_RECT_F { left: wd.l, top: wd.t, right: wd.r - 40.0, bottom: wd.b }, &b_ink1, 0);
                draw_toggle(rt, wd, st.draft.show_weather_details, &pal);
            }
            if let Some(wf) = l.weather_forecast {
                draw_str(rt, &d2d.font_small, "显示未来 3 日温度预报", D2D_RECT_F { left: wf.l, top: wf.t, right: wf.r - 40.0, bottom: wf.b }, &b_ink1, 0);
                draw_toggle(rt, wf, st.draft.show_weather_forecast, &pal);
            }
            if let Some(wr) = l.weather_refresh {
                draw_button(rt, d2d, wr, "立即刷新天气", false, false, &pal);
            }
        }
        WidgetKind::SystemMonitor => {
            draw_str(rt, &d2d.font_small, "系统监测要素开关（纯原生 Win32 采集，至少保留一项）", D2D_RECT_F { left: 20.0, top: 254.0, right: 318.0, bottom: 274.0 }, &b_ink3, 0);
            let names = ["CPU 实时负载", "内存占用与容量", "系统盘 C: 空间", "CPU/内存双曲线", "系统运行时间"];
            let vals = [
                st.draft.show_cpu,
                st.draft.show_mem,
                st.draft.show_disk,
                st.draft.show_sys_chart,
                st.draft.show_uptime,
            ];
            for i in 0..5 {
                if let Some(r) = l.sys_switches[i] {
                    draw_str(rt, &d2d.font_small, names[i], D2D_RECT_F { left: r.l, top: r.t, right: r.r - 40.0, bottom: r.b }, &b_ink1, 0);
                    draw_toggle(rt, r, vals[i], &pal);
                }
            }
        }
        WidgetKind::Network => {
            draw_str(rt, &d2d.font_small, "展示要素开关（至少保留一项）", D2D_RECT_F { left: 20.0, top: 252.0, right: 318.0, bottom: 270.0 }, &b_ink3, 0);
            let names = ["下载速率", "上传速率", "波动曲线", "流量统计", "本机 IP", "MAC 地址", "网关", "延迟", "丢包率"];
            let vals = [
                st.draft.show_down_speed, st.draft.show_up_speed, st.draft.show_chart, st.draft.show_traffic,
                st.draft.show_local_ip, st.draft.show_mac_address, st.draft.show_gateway,
                st.draft.show_latency, st.draft.show_packet_loss,
            ];
            for i in 0..9 {
                if let Some(r) = l.elem_switches[i] {
                    draw_str(rt, &d2d.font_small, names[i], D2D_RECT_F { left: r.l, top: r.t, right: r.r - 36.0, bottom: r.b }, &b_ink1, 0);
                    draw_toggle(rt, r, vals[i], &pal);
                }
            }
            if let Some(ld) = l.latency_display {
                draw_str(rt, &d2d.font_small, "延迟展示", D2D_RECT_F { left: 20.0, top: ld.t, right: 106.0, bottom: ld.b }, &b_ink2, 0);
                let sel = if st.draft.latency_display == LatencyDisplay::Curve { 1 } else { 0 };
                draw_segmented(rt, d2d, ld, &["实时", "曲线"], sel, &pal);
            }
            if let Some(ld) = l.loss_display {
                draw_str(rt, &d2d.font_small, "丢包率展示", D2D_RECT_F { left: 20.0, top: ld.t, right: 106.0, bottom: ld.b }, &b_ink2, 0);
                let sel = if st.draft.loss_display == LossDisplay::Blocks { 1 } else { 0 };
                draw_segmented(rt, d2d, ld, &["实时", "状态块"], sel, &pal);
            }
            if let Some(ad) = l.adapter {
                draw_str(rt, &d2d.font_small, "监测网卡", D2D_RECT_F { left: 20.0, top: ad.t, right: 74.0, bottom: ad.b }, &b_ink2, 0);
                let ad_label = adapter_choices(&st.adapters)
                    .into_iter()
                    .find(|(idx, _)| *idx == st.draft.net_if_index)
                    .map(|(_, l)| l)
                    .unwrap_or_else(|| format!("网卡 #{}", st.draft.net_if_index));
                draw_dropdown_box(rt, d2d, ad, &ad_label, st.open_dropdown == Some(DropKind::Adapter), &pal);
            }
            if let Some(iv) = l.interval {
                draw_str(rt, &d2d.font_small, "间隔", D2D_RECT_F { left: 20.0, top: iv.t, right: 44.0, bottom: iv.b }, &b_ink2, 0);
                draw_segmented(rt, d2d, iv, &["0.5s", "1s", "2s", "5s"], INTERVAL_PRESETS.iter().position(|&v| v == st.draft.refresh_interval_ms).unwrap_or(1), &pal);
            }
            if let Some(un) = l.unit {
                draw_str(rt, &d2d.font_small, "单位", D2D_RECT_F { left: 222.0, top: un.t, right: 246.0, bottom: un.b }, &b_ink2, 0);
                let ui = if st.draft.speed_unit == SpeedUnit::Bits { 1 } else { 0 };
                draw_segmented(rt, d2d, un, &["B/s", "Mbps"], ui, &pal);
            }
            if let Some(cw) = l.chart_win {
                draw_str(rt, &d2d.font_small, "时间轴", D2D_RECT_F { left: 20.0, top: cw.t, right: 74.0, bottom: cw.b }, &b_ink2, 0);
                draw_dropdown_box(rt, d2d, cw, &chart_window_label(st.draft.chart_window_secs), st.open_dropdown == Some(DropKind::ChartWindow), &pal);
            }
            if let Some(tm) = l.traffic_mode {
                draw_str(rt, &d2d.font_small, "流量模式", D2D_RECT_F { left: 20.0, top: tm.t, right: 74.0, bottom: tm.b }, &b_ink2, 0);
                draw_segmented(rt, d2d, tm, &["周期清零", "一直累计"], if st.draft.traffic_mode == TrafficMode::Cycle { 0 } else { 1 }, &pal);
            }
            if let Some(ch) = l.cycle_hours {
                draw_str(rt, &d2d.font_small, "清零周期", D2D_RECT_F { left: 20.0, top: ch.t, right: 74.0, bottom: ch.b }, &b_ink2, 0);
                draw_segmented(rt, d2d, ch, &["1小时", "6小时", "1天", "7天"], CYCLE_PRESETS_H.iter().position(|&h| h == st.draft.cycle_hours).unwrap_or(2), &pal);
            }
            if let Some(rn) = l.reset_now {
                draw_button(rt, d2d, rn, "立即重新小计", false, false, &pal);
                draw_str(rt, &d2d.font_small, "立即从此刻重算上传/下载量", D2D_RECT_F { left: 150.0, top: rn.t, right: 318.0, bottom: rn.b }, &b_ink3, 0);
            }
        }
    }

    // Bottom action bar
    if let Some(b_h) = mk_brush(rt, pal.hairline) {
        rt.DrawLine(D2D_POINT_2F { x: 14.0, y: 564.0 + footer_dy(content_h) }, D2D_POINT_2F { x: content_w - 18.0, y: 564.0 + footer_dy(content_h) }, &b_h, 1.0, None);
    }
    draw_button(rt, d2d, l.cancel, "取消", false, false, &pal);
    draw_button(rt, d2d, l.save, "保存", true, false, &pal);

    // Right column: responsive live preview stage
    let stage = preview_stage_box_w(content_w);
    draw_str(rt, &d2d.font_small, "实时预览", D2D_RECT_F { left: stage.l, top: 44.0, right: stage.r, bottom: 62.0 }, &b_ink3, 0);
    if let Some(b_stage) = mk_brush(rt, pal.row_selected) {
        draw_box_brush(rt, stage, 12.0, &b_stage);
    }
    paint_preview_card(rt, d2d, st, stage);

    match st.draft.kind {
        WidgetKind::Text => {
            draw_str(rt, &d2d.font_small, "元素贴纸库（点击添加）", shift_rect(D2D_RECT_F { left: 332.0, top: 264.0, right: 516.0, bottom: 284.0 }, dx), &b_ink3, 0);
            for i in 0..ElementArt::ALL.len() {
                let tr = sticker_tile_rect_w(i, content_w);
                if let Some(b_bg) = mk_brush(rt, if st.dark { [1.0, 1.0, 1.0, 0.06] } else { [0.0, 0.0, 0.0, 0.05] }) {
                    draw_box_brush(rt, tr, 8.0, &b_bg);
                }
                let (tw, th) = (tr.w(), tr.h());
                draw_element_art(&rt_generic, ElementArt::ALL[i], tr.l + tw * 0.5, tr.t + th * 0.5, (tw.min(th)) * 0.72);
            }
            let total_el = st.draft.elements.len();
            let sel_label = st.selected_sticker.and_then(|i| st.draft.elements.get(i)).map(|e| format!("已选：{}", e.art.label())).unwrap_or_else(|| format!("共 {total_el} 个贴纸"));
            draw_str(rt, &d2d.font_small, &sel_label, shift_rect(D2D_RECT_F { left: 332.0, top: 444.0, right: 516.0, bottom: 462.0 }, dx), &b_ink2, 0);
            if let Some(sp) = l.size_preset {
                let eff_idx = st.selected_sticker.or_else(|| st.draft.elements.len().checked_sub(1));
                let cur_sz = eff_idx.and_then(|i| st.draft.elements.get(i)).map(|e| e.size).unwrap_or(44.0);
                draw_segmented(rt, d2d, sp, &["小号", "中号", "大号"], closest_size_index(cur_sz), &pal);
            }
            if let Some(ds) = l.delete_sticker {
                draw_button(rt, d2d, ds, "删除所选贴纸", false, true, &pal);
            }
            draw_str(rt, &d2d.font_wrap, "提示：点击上方贴纸格可添加元素；保存后在桌面直接拖动贴纸即可调整位置。", shift_rect(D2D_RECT_F { left: 332.0, top: 524.0, right: 516.0, bottom: 562.0 }, dx), &b_ink3, 0);
        }
        WidgetKind::StickyNote => {
            draw_str(rt, &d2d.font_small, "便签纸张配色（一键切换）", shift_rect(D2D_RECT_F { left: 332.0, top: 266.0, right: 516.0, bottom: 284.0 }, dx), &b_ink3, 0);
            for (i, &(label, bg_hex, _, tx_hex, _)) in clipisland_core::widgets::STICKY_NOTE_PRESETS.iter().enumerate() {
                if let Some(pr) = l.sticky_presets[i] {
                    let bg_rgb = parse_hex_color(bg_hex).unwrap_or([1.0, 0.96, 0.78]);
                    let tx_rgb = parse_hex_color(tx_hex).unwrap_or([0.15, 0.15, 0.15]);
                    if let Some(b_bg) = mk_brush(rt, [bg_rgb[0], bg_rgb[1], bg_rgb[2], 1.0]) {
                        draw_box_brush(rt, pr, 7.0, &b_bg);
                    }
                    if let Some(b_tx) = mk_brush(rt, [tx_rgb[0], tx_rgb[1], tx_rgb[2], 1.0]) {
                        draw_str(rt, &d2d.font_seg, label, pr.d2d(), &b_tx, 2);
                    }
                }
            }
            draw_button(rt, d2d, l.reset_pos, "居中到当前屏幕", false, false, &pal);
            draw_str(rt, &d2d.font_wrap, "提示：双击桌面便签即可快速编辑；点击待办方框可直接在桌面上勾选完成。", shift_rect(D2D_RECT_F { left: 332.0, top: 386.0, right: 516.0, bottom: 452.0 }, dx), &b_ink3, 0);
        }
        WidgetKind::Weather | WidgetKind::SystemMonitor => {
            let prev_cfg = draft_with_inputs(hwnd, &st.draft);
            draw_str(rt, &d2d.font_small, &format!("当前尺寸 {}×{} · 位置 ({}, {})", prev_cfg.width, prev_cfg.height, prev_cfg.x, prev_cfg.y), shift_rect(D2D_RECT_F { left: 332.0, top: 274.0, right: 516.0, bottom: 294.0 }, dx), &b_ink2, 0);
            draw_button(rt, d2d, l.reset_pos, "居中到当前屏幕", false, false, &pal);
            let tip = if st.draft.kind.is_weather() {
                "提示：右键桌面天气卡可随时手动刷新；也可在「顶部触发 → 岛上实时数据」中同步展示天气。"
            } else {
                "提示：可拖动桌面卡片四边自由调整尺寸；也可在「顶部触发 → 岛上实时数据」中将 CPU/内存显示在灵动岛上。"
            };
            draw_str(rt, &d2d.font_wrap, tip, shift_rect(D2D_RECT_F { left: 332.0, top: 388.0, right: 516.0, bottom: 468.0 }, dx), &b_ink3, 0);
        }
        WidgetKind::Network => {
            draw_button(rt, d2d, l.reco_size, "按要素设为推荐尺寸", false, false, &pal);
            let prev_cfg = draft_with_inputs(hwnd, &st.draft);
            draw_str(rt, &d2d.font_small, &format!("当前尺寸 {}×{} · 位置 ({}, {})", prev_cfg.width, prev_cfg.height, prev_cfg.x, prev_cfg.y), shift_rect(D2D_RECT_F { left: 332.0, top: 326.0, right: 516.0, bottom: 346.0 }, dx), &b_ink2, 0);
            draw_button(rt, d2d, l.reset_pos, "居中到当前屏幕", false, false, &pal);
            let sum = shift_box(b(332.0, 388.0, 516.0, 548.0), dx);
            if let Some(b_bg) = mk_brush(rt, pal.row_selected) {
                draw_box_brush(rt, sum, 10.0, &b_bg);
            }
            draw_str(rt, &d2d.font_bold, &format!("已启用 {} 类展示", display_group_count(&prev_cfg)), shift_rect(D2D_RECT_F { left: 342.0, top: 396.0, right: 506.0, bottom: 416.0 }, dx), &b_ink1, 0);
            let summary = network_summary_lines(&prev_cfg);
            draw_str(rt, &d2d.font_wrap, &summary, shift_rect(D2D_RECT_F { left: 342.0, top: 420.0, right: 506.0, bottom: 542.0 }, dx), &b_ink2, 0);
        }
    }

    paint_dropdown_overlay(rt, d2d, st, &l, &pal);
    let _ = rt.EndDraw(None, None);
}

/// Number of enabled top-level display groups (used for a compact summary title).
pub fn display_group_count(cfg: &DesktopWidgetConfig) -> usize {
    let mut n = 0usize;
    if cfg.has_speed_metrics() || cfg.show_chart {
        n += 1;
    }
    if cfg.show_traffic {
        n += 1;
    }
    if cfg.show_info() {
        n += 1;
    }
    if cfg.show_latency {
        n += 1;
    }
    if cfg.show_packet_loss {
        n += 1;
    }
    n
}

pub fn network_summary_lines(cfg: &DesktopWidgetConfig) -> String {
    let mut lines: Vec<String> = Vec::new();
    if cfg.show_down_speed || cfg.show_up_speed {
        let mut which: Vec<&str> = Vec::new();
        if cfg.show_down_speed {
            which.push("下载");
        }
        if cfg.show_up_speed {
            which.push("上传");
        }
        lines.push(format!("✓ 速率：{}", which.join("+")));
    }
    if cfg.show_chart {
        lines.push(format!("✓ 曲线：{} 峰值", chart_window_label(cfg.chart_window_secs)));
    }
    if cfg.show_traffic {
        lines.push(format!("✓ 流量：{}", traffic_mode_badge(cfg)));
    }
    if cfg.show_info() {
        let mut which: Vec<&str> = Vec::new();
        if cfg.show_local_ip {
            which.push("IP");
        }
        if cfg.show_mac_address {
            which.push("MAC");
        }
        if cfg.show_gateway {
            which.push("网关");
        }
        lines.push(format!("✓ 信息：{}", which.join(" · ")));
    }
    if cfg.show_latency {
        let style = match cfg.latency_display {
            LatencyDisplay::Realtime => "实时",
            LatencyDisplay::Curve => "曲线",
        };
        lines.push(format!("✓ 延迟：{style}"));
    }
    if cfg.show_packet_loss {
        let style = match cfg.loss_display {
            LossDisplay::Realtime => "实时",
            LossDisplay::Blocks => "状态块",
        };
        lines.push(format!("✓ 丢包率：{style}"));
    }
    lines.push("".to_string());
    lines.push("可拖卡片边缘改尺寸".to_string());
    lines.join("\r\n")
}

/// Pure transform `(scale, tx, ty)` mapping card-local DIPs into the preview stage.
pub fn preview_transform(stage: BoxD, card_w: f32, card_h: f32) -> (f32, f32, f32) {
    let cw = card_w.max(1.0);
    let ch = card_h.max(1.0);
    let scale = ((stage.w() - 24.0) / cw).min((stage.h() - 24.0) / ch).min(1.0);
    let tx = stage.l + (stage.w() - cw * scale) * 0.5;
    let ty = stage.t + (stage.h() - ch * scale) * 0.5;
    (scale, tx, ty)
}

pub fn preview_stage_box() -> BoxD {
    b(332.0, 66.0, 516.0, 258.0)
}

pub fn preview_stage_box_w(content_w: f32) -> BoxD {
    let base = preview_stage_box();
    let r = (content_w - 18.0).max(base.r);
    b(base.l, base.t, r, base.b)
}

/// Hit test a sticker inside the live preview box at detail-local `(x, y)`.
pub fn preview_sticker_hit(cfg: &DesktopWidgetConfig, x: f32, y: f32, content_w: f32) -> Option<usize> {
    if cfg.kind != WidgetKind::Text || cfg.elements.is_empty() {
        return None;
    }
    let stage = preview_stage_box_w(content_w);
    let (s, tx, ty) = preview_transform(stage, cfg.width as f32, cfg.height as f32);
    let lx = (x - tx) / s;
    let ly = (y - ty) / s;
    clipisland_core::widgets::element_hit_index(cfg, lx, ly)
}

unsafe fn paint_preview_card(rt: &ID2D1HwndRenderTarget, d2d: &DetailD2d, st: &DetailState, stage: BoxD) {
    let cfg = draft_with_inputs(st.hwnd, &st.draft);
    let (scale, tx, ty) = preview_transform(stage, cfg.width as f32, cfg.height as f32);
    let sw = cfg.width as f32 * scale;
    let sh = cfg.height as f32 * scale;

    if let Some(b_shadow) = mk_brush(rt, [0.0, 0.0, 0.0, 0.26]) {
        let srect = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F { left: tx + 1.0, top: ty + 5.0, right: tx + sw + 1.0, bottom: ty + sh + 5.0 },
            radiusX: cfg.corner_radius as f32 * scale,
            radiusY: cfg.corner_radius as f32 * scale,
        };
        rt.FillRoundedRectangle(&srect, &b_shadow);
    }

    let live = live_data_for_preview(&cfg);
    let m = Matrix3x2 { M11: scale, M12: 0.0, M21: 0.0, M22: scale, M31: tx, M32: ty };
    rt.SetTransform(&m);
    let rt_gen: windows::Win32::Graphics::Direct2D::ID2D1RenderTarget = rt.clone().into();
    draw_card_ex(&rt_gen, &d2d.typo, &cfg, &live, 0.0, 0.0, st.selected_sticker);
    rt.SetTransform(&Matrix3x2::identity());
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DetailClick {
    Back,
    Save,
    Cancel,
    ToggleVisible,
    ToggleThrough,
    Swatch(usize),
    SetLayer(usize),
    ToggleElem(usize),
    SetInterval(usize),
    SetUnit(usize),
    SetTrafficMode(usize),
    SetCycleHours(usize),
    SetLatencyDisplay(usize),
    SetLossDisplay(usize),
    ToggleDropdown(DropKind),
    SelectDropdown(usize),
    CloseDropdown,
    ResetTrafficNow,
    RecoSize,
    ResetPos,
    AddSticker(usize),
    SetStickerSize(usize),
    DeleteSticker,
    SelectPreviewSticker(usize),
    SetWeatherUnit(usize),
    ToggleWeatherDetails,
    ToggleWeatherForecast,
    RefreshWeatherNow,
    ToggleSysElem(usize),
    ApplyStickyPreset(usize),
    None,
}

fn seg_index(r: BoxD, count: usize, x: f32, y: f32) -> Option<usize> {
    if !r.contains(x, y) || count == 0 {
        return None;
    }
    let idx = ((x - r.l) / (r.w() / count as f32)).floor() as usize;
    Some(idx.min(count - 1))
}

fn closest_size_index(size: f32) -> usize {
    STICKER_SIZE_PRESETS
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| ((**a - size).abs()).partial_cmp(&((**b - size).abs())).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(i, _)| i)
        .unwrap_or(1)
}

pub fn classify_click(st_cfg: &DesktopWidgetConfig, open_dropdown: Option<DropKind>, x: f32, y: f32, content_w: f32, content_h: f32) -> DetailClick {
    let l = detail_layout_w(st_cfg, content_w, content_h);
    if open_dropdown.is_some() {
        return DetailClick::CloseDropdown;
    }
    if l.back.contains(x, y) { return DetailClick::Back; }
    if l.save.contains(x, y) { return DetailClick::Save; }
    if l.cancel.contains(x, y) { return DetailClick::Cancel; }
    if l.vis_switch.contains(x, y) { return DetailClick::ToggleVisible; }
    if l.through_switch.contains(x, y) { return DetailClick::ToggleThrough; }
    for (i, sw) in l.swatches.iter().enumerate() {
        if sw.contains(x, y) { return DetailClick::Swatch(i); }
    }
    if let Some(i) = seg_index(l.layer, 2, x, y) { return DetailClick::SetLayer(i); }

    match st_cfg.kind {
        WidgetKind::Text => {
            if let Some(i) = sticker_tile_at_w(x, y, content_w) {
                return DetailClick::AddSticker(i);
            }
            if let Some(sp) = l.size_preset {
                if let Some(i) = seg_index(sp, 3, x, y) {
                    return DetailClick::SetStickerSize(i);
                }
            }
            if let Some(ds) = l.delete_sticker {
                if ds.contains(x, y) {
                    return DetailClick::DeleteSticker;
                }
            }
            DetailClick::None
        }
        WidgetKind::StickyNote => {
            for (i, slot) in l.sticky_presets.iter().enumerate() {
                if slot.map(|r| r.contains(x, y)).unwrap_or(false) {
                    return DetailClick::ApplyStickyPreset(i);
                }
            }
            if l.reset_pos.contains(x, y) { return DetailClick::ResetPos; }
            DetailClick::None
        }
        WidgetKind::Weather => {
            if let Some(wu) = l.weather_unit {
                if let Some(i) = seg_index(wu, 2, x, y) { return DetailClick::SetWeatherUnit(i); }
            }
            if l.weather_details.map(|r| r.contains(x, y)).unwrap_or(false) {
                return DetailClick::ToggleWeatherDetails;
            }
            if l.weather_forecast.map(|r| r.contains(x, y)).unwrap_or(false) {
                return DetailClick::ToggleWeatherForecast;
            }
            if l.weather_refresh.map(|r| r.contains(x, y)).unwrap_or(false) {
                return DetailClick::RefreshWeatherNow;
            }
            if l.reset_pos.contains(x, y) { return DetailClick::ResetPos; }
            DetailClick::None
        }
        WidgetKind::SystemMonitor => {
            for (i, slot) in l.sys_switches.iter().enumerate() {
                if slot.map(|r| r.contains(x, y)).unwrap_or(false) {
                    return DetailClick::ToggleSysElem(i);
                }
            }
            if l.reset_pos.contains(x, y) { return DetailClick::ResetPos; }
            DetailClick::None
        }
        WidgetKind::Network => {
            for i in 0..4 {
                if let Some(r) = l.elem_switches[i] {
                    if r.contains(x, y) {
                        return DetailClick::ToggleElem(i);
                    }
                }
            }
            for i in 4..9 {
                if l.elem_switches[i].map(|r| r.contains(x, y)).unwrap_or(false) {
                    return DetailClick::ToggleElem(i);
                }
            }
            if let Some(ld) = l.latency_display {
                if let Some(i) = seg_index(ld, 2, x, y) {
                    return DetailClick::SetLatencyDisplay(i);
                }
            }
            if let Some(ld) = l.loss_display {
                if let Some(i) = seg_index(ld, 2, x, y) {
                    return DetailClick::SetLossDisplay(i);
                }
            }
            if let Some(ad) = l.adapter {
                if ad.contains(x, y) { return DetailClick::ToggleDropdown(DropKind::Adapter); }
            }
            if let Some(iv) = l.interval {
                if let Some(i) = seg_index(iv, 4, x, y) { return DetailClick::SetInterval(i); }
            }
            if let Some(un) = l.unit {
                if let Some(i) = seg_index(un, 2, x, y) { return DetailClick::SetUnit(i); }
            }
            if let Some(cw) = l.chart_win {
                if cw.contains(x, y) { return DetailClick::ToggleDropdown(DropKind::ChartWindow); }
            }
            if let Some(tm) = l.traffic_mode {
                if let Some(i) = seg_index(tm, 2, x, y) { return DetailClick::SetTrafficMode(i); }
            }
            if let Some(ch) = l.cycle_hours {
                if let Some(i) = seg_index(ch, 4, x, y) { return DetailClick::SetCycleHours(i); }
            }
            if let Some(rn) = l.reset_now {
                if rn.contains(x, y) { return DetailClick::ResetTrafficNow; }
            }
            if l.reco_size.contains(x, y) { return DetailClick::RecoSize; }
            if l.reset_pos.contains(x, y) { return DetailClick::ResetPos; }
            DetailClick::None
        }
    }
}

fn pick_color(hwnd: HWND, edit_id: i32) {
    unsafe {
        let current = get_text(hwnd, edit_id);
        let initial = parse_hex_color(&current)
            .map(|c| {
                let r = (c[0] * 255.0).round() as u32;
                let g = (c[1] * 255.0).round() as u32;
                let b = (c[2] * 255.0).round() as u32;
                r | (g << 8) | (b << 16)
            })
            .unwrap_or(0);
        let mut custom = [COLORREF(0); 16];
        let mut cc = CHOOSECOLORW {
            lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
            hwndOwner: hwnd,
            rgbResult: COLORREF(initial),
            lpCustColors: custom.as_mut_ptr(),
            Flags: CC_RGBINIT | CC_FULLOPEN,
            ..Default::default()
        };
        if ChooseColorW(&mut cc).as_bool() {
            let c = cc.rgbResult.0;
            let hex = format!("#{:02X}{:02X}{:02X}", c & 0xFF, (c >> 8) & 0xFF, (c >> 16) & 0xFF);
            set_edit_text(hwnd, edit_id, &hex);
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

fn center_on_screen_scaled(w_dip: i32, h_dip: i32, scale: f32) -> (i32, i32) {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let hmon = windows::Win32::Graphics::Gdi::MonitorFromPoint(pt, windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST);
        let mut mi = windows::Win32::Graphics::Gdi::MONITORINFO { cbSize: std::mem::size_of::<windows::Win32::Graphics::Gdi::MONITORINFO>() as u32, ..Default::default() };
        if windows::Win32::Graphics::Gdi::GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let wa = mi.rcWork;
            let cw = (w_dip as f32 * scale).round() as i32;
            let ch = (h_dip as f32 * scale).round() as i32;
            return (wa.left + ((wa.right - wa.left) - cw) / 2, wa.top + ((wa.bottom - wa.top) - ch) / 2);
        }
        (180, 140)
    }
}

unsafe fn apply_click(hwnd: HWND, click: DetailClick) {
    let Some(st) = state_mut(hwnd) else { return };
    match click {
        DetailClick::Save => {
            let mut cfg = draft_with_inputs(hwnd, &st.draft);
            cfg.normalize();
            SAVE_SLOT.with(|s| *s.borrow_mut() = Some((st.target, cfg)));
            let parent = st.parent;
            let _ = PostMessageW(parent, WM_WIDGET_DETAIL_ACTION, WPARAM(1), LPARAM(0));
        }
        DetailClick::Back | DetailClick::Cancel => {
            let parent = st.parent;
            let _ = PostMessageW(parent, WM_WIDGET_DETAIL_ACTION, WPARAM(0), LPARAM(0));
        }
        DetailClick::ToggleVisible => {
            st.draft.visible = !st.draft.visible;
        }
        DetailClick::ToggleThrough => {
            st.draft.click_through = !st.draft.click_through;
        }
        DetailClick::Swatch(i) => {
            if let Some(&id) = hex_ids().get(i) {
                pick_color(hwnd, id);
            }
        }
        DetailClick::SetLayer(i) => {
            st.draft.layer = if i == 0 { WidgetLayer::TopMost } else { WidgetLayer::Desktop };
        }
        DetailClick::ToggleElem(i) => {
            // Sync manual width/height edits into draft before size-follow check
            st.draft.width = get_num(hwnd, ID_WIDTH, st.draft.width as f32).round() as i32;
            st.draft.height = get_num(hwnd, ID_HEIGHT, st.draft.height as f32).round() as i32;
            if toggle_element_flag(&mut st.draft, i) {
                sync_size_inputs(hwnd, &st.draft);
            }
            island_window::set_widget_preview_net_demand(Some(st.draft.net_if_index));
        }
        DetailClick::SetInterval(i) => {
            if let Some(&ms) = INTERVAL_PRESETS.get(i) {
                st.draft.refresh_interval_ms = ms;
            }
        }
        DetailClick::SetUnit(i) => {
            st.draft.speed_unit = if i == 0 { SpeedUnit::Auto } else { SpeedUnit::Bits };
        }
        DetailClick::SetTrafficMode(i) => {
            st.draft.traffic_mode = if i == 0 { TrafficMode::Cycle } else { TrafficMode::Continuous };
        }
        DetailClick::SetCycleHours(i) => {
            if let Some(&h) = CYCLE_PRESETS_H.get(i) {
                st.draft.cycle_hours = h;
            }
        }
        DetailClick::SetLatencyDisplay(i) => {
            st.draft.width = get_num(hwnd, ID_WIDTH, st.draft.width as f32).round() as i32;
            st.draft.height = get_num(hwnd, ID_HEIGHT, st.draft.height as f32).round() as i32;
            let prev_reco = recommended_network_size(&st.draft);
            let prev_size = (st.draft.width, st.draft.height);
            st.draft.latency_display = if i == 0 { LatencyDisplay::Realtime } else { LatencyDisplay::Curve };
            if prev_size == prev_reco {
                let next = recommended_network_size(&st.draft);
                st.draft.width = next.0;
                st.draft.height = next.1;
                sync_size_inputs(hwnd, &st.draft);
            }
        }
        DetailClick::SetLossDisplay(i) => {
            st.draft.width = get_num(hwnd, ID_WIDTH, st.draft.width as f32).round() as i32;
            st.draft.height = get_num(hwnd, ID_HEIGHT, st.draft.height as f32).round() as i32;
            let prev_reco = recommended_network_size(&st.draft);
            let prev_size = (st.draft.width, st.draft.height);
            st.draft.loss_display = if i == 0 { LossDisplay::Realtime } else { LossDisplay::Blocks };
            if prev_size == prev_reco {
                let next = recommended_network_size(&st.draft);
                st.draft.width = next.0;
                st.draft.height = next.1;
                sync_size_inputs(hwnd, &st.draft);
            }
        }
        DetailClick::ToggleDropdown(kind) => {
            if st.open_dropdown == Some(kind) {
                st.open_dropdown = None;
            } else {
                st.open_dropdown = Some(kind);
                st.dropdown_scroll = 0;
                if kind == DropKind::Adapter {
                    st.adapters = net_monitor::list_adapters();
                }
            }
        }
        DetailClick::SelectDropdown(row_idx) => {
            let actual = st.dropdown_scroll + row_idx;
            match st.open_dropdown {
                Some(DropKind::Adapter) => {
                    let choices = adapter_choices(&st.adapters);
                    if let Some(&(if_idx, _)) = choices.get(actual) {
                        st.draft.net_if_index = if_idx;
                        island_window::set_widget_preview_net_demand(Some(if_idx));
                    }
                }
                Some(DropKind::ChartWindow) => {
                    if let Some(&secs) = CHART_WIN_PRESETS_S.get(actual) {
                        st.draft.chart_window_secs = secs;
                    }
                }
                None => {}
            }
            st.open_dropdown = None;
        }
        DetailClick::CloseDropdown => {
            st.open_dropdown = None;
        }
        DetailClick::ResetTrafficNow => {
            let now_secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
            st.draft.traffic_reset_at = now_secs;
            island_window::trigger_traffic_subtotal_reset(NETWORK_CARD_ID);
        }
        DetailClick::RecoSize => {
            let cur = draft_with_inputs(hwnd, &st.draft);
            let (w, h) = recommended_network_size(&cur);
            st.draft.width = w;
            st.draft.height = h;
            sync_size_inputs(hwnd, &st.draft);
        }
        DetailClick::ResetPos => {
            let cur = draft_with_inputs(hwnd, &st.draft);
            let (cx, cy) = center_on_screen_scaled(cur.width, cur.height, st.scale);
            st.draft.x = cx;
            st.draft.y = cy;
        }
        DetailClick::AddSticker(art_idx) => {
            if let Some(&art) = ElementArt::ALL.get(art_idx) {
                if st.draft.elements.len() < clipisland_core::widgets::MAX_WIDGET_ELEMENTS {
                    let n = st.draft.elements.len();
                    // Stagger initial positions across card so multiple stickers don't overlap
                    let x_ratio = 0.20 + ((n * 17) % 60) as f32 / 100.0;
                    let y_ratio = 0.22 + ((n * 23) % 56) as f32 / 100.0;
                    st.draft.elements.push(clipisland_core::widgets::WidgetElement {
                        art,
                        x_ratio,
                        y_ratio,
                        size: STICKER_SIZE_PRESETS[1],
                    });
                    st.selected_sticker = Some(n);
                }
            }
        }
        DetailClick::SetStickerSize(sz_idx) => {
            let idx = st.selected_sticker.or_else(|| st.draft.elements.len().checked_sub(1));
            if let (Some(i), Some(&sz)) = (idx, STICKER_SIZE_PRESETS.get(sz_idx)) {
                if let Some(el) = st.draft.elements.get_mut(i) {
                    el.size = sz;
                }
                st.selected_sticker = Some(i);
            }
        }
        DetailClick::DeleteSticker => {
            let idx = st.selected_sticker.or_else(|| st.draft.elements.len().checked_sub(1));
            if let Some(i) = idx {
                if i < st.draft.elements.len() {
                    st.draft.elements.remove(i);
                    st.selected_sticker = st.draft.elements.len().checked_sub(1);
                }
            }
        }
        DetailClick::SelectPreviewSticker(i) => {
            if i < st.draft.elements.len() {
                st.selected_sticker = Some(i);
            }
        }
        DetailClick::SetWeatherUnit(idx) => {
            st.draft.weather_fahrenheit = idx == 1;
        }
        DetailClick::ToggleWeatherDetails => {
            st.draft.show_weather_details = !st.draft.show_weather_details;
        }
        DetailClick::ToggleWeatherForecast => {
            st.draft.show_weather_forecast = !st.draft.show_weather_forecast;
        }
        DetailClick::RefreshWeatherNow => {
            st.draft.weather_city = get_text(hwnd, ID_CITY).trim().to_string();
            island_window::refresh_weather_city(&st.draft.weather_city);
        }
        DetailClick::ToggleSysElem(i) => {
            let mut next = st.draft.clone();
            match i {
                0 => next.show_cpu = !next.show_cpu,
                1 => next.show_mem = !next.show_mem,
                2 => next.show_disk = !next.show_disk,
                3 => next.show_sys_chart = !next.show_sys_chart,
                4 => next.show_uptime = !next.show_uptime,
                _ => {}
            }
            if next.any_sys_display_enabled() {
                st.draft = next;
            }
        }
        DetailClick::ApplyStickyPreset(idx) => {
            if let Some(&(_, bg, tc, tx, ac)) = clipisland_core::widgets::STICKY_NOTE_PRESETS.get(idx) {
                st.draft.bg_color = bg.to_string();
                st.draft.title_color = tc.to_string();
                st.draft.text_color = tx.to_string();
                st.draft.accent_color = ac.to_string();
                set_edit_text(hwnd, ID_HEX_BASE, bg);
                set_edit_text(hwnd, ID_HEX_BASE + 1, tc);
                set_edit_text(hwnd, ID_HEX_BASE + 2, tx);
                set_edit_text(hwnd, ID_HEX_BASE + 3, ac);
            }
        }
        DetailClick::None => {}
    }
    let _ = InvalidateRect(hwnd, None, false);
}

unsafe extern "system" fn detail_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            if let Some(st) = state(hwnd) {
                paint_detail(st);
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_SIZE => {
            let w = (lparam.0 & 0xFFFF) as i32;
            let h = ((lparam.0 >> 16) & 0xFFFF) as i32;
            if w > 0 && h > 0 {
                if let Some(st) = state(hwnd) {
                    if let Some(ref d2d) = st.d2d {
                        let _ = d2d.rt.Resize(&D2D_SIZE_U { width: w as u32, height: h as u32 });
                    }
                }
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_PREVIEW_REFRESH {
                if let Some(st) = state(hwnd) {
                    if st.draft.kind.is_network()
                        || st.draft.kind.is_system_monitor()
                        || st.draft.kind.is_weather()
                        || !st.draft.elements.is_empty()
                    {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            if let Some(st) = state(hwnd) {
                let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
                let pal = if st.dark { ThemePalette::DARK } else { ThemePalette::LIGHT };
                let _ = SetBkColor(hdc, rgb_to_colorref(field_rgb(st.dark)));
                let _ = SetTextColor(hdc, rgb_to_colorref([pal.ink_primary[0], pal.ink_primary[1], pal.ink_primary[2]]));
                return LRESULT(st.field_brush.0 as isize);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEWHEEL => {
            if let Some(st) = state_mut(hwnd) {
                if let Some(dd) = st.open_dropdown {
                    let count = dropdown_labels(dd, &st.adapters).len();
                    let max_s = max_dropdown_scroll(count) as i32;
                    let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    let next = if delta > 0 { st.dropdown_scroll as i32 - 2 } else { st.dropdown_scroll as i32 + 2 };
                    st.dropdown_scroll = next.clamp(0, max_s.max(0)) as usize;
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if let Some(st) = state(hwnd) {
                let mut pt = POINT::default();
                if GetCursorPos(&mut pt).is_ok() {
                    let _ = ScreenToClient(hwnd, &mut pt);
                    let x = pt.x as f32 / st.scale;
                    let y = pt.y as f32 / st.scale;
                    let click = classify_click(&st.draft, st.open_dropdown, x, y, detail_content_w_dip(hwnd), detail_content_h_dip(hwnd));
                    let hand = st.open_dropdown.is_some() || !matches!(click, DetailClick::None);
                    let id = if hand { IDC_HAND } else { IDC_ARROW };
                    SetCursor(LoadCursorW(None, id).unwrap_or_default());
                    return LRESULT(1);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONDOWN => {
            let (x, y, open_dd, dd_count, dd_scroll, dd_anchor, draft_snap) = if let Some(st) = state(hwnd) {
                let s = st.scale;
                let labels = current_dropdown_labels(st);
                let cnt = labels.len();
                let cw = detail_content_w_dip(hwnd);
                let anc = st.open_dropdown.map(|k| dropdown_anchor(&detail_layout_w(&st.draft, cw, detail_content_h_dip(hwnd)), k)).unwrap_or(b(0.0, 0.0, 0.0, 0.0));
                (
                    (lparam.0 & 0xFFFF) as i16 as f32 / s,
                    ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / s,
                    st.open_dropdown,
                    cnt,
                    st.dropdown_scroll,
                    anc,
                    draft_with_inputs(hwnd, &st.draft),
                )
            } else {
                return LRESULT(0);
            };
            if open_dd.is_some() {
                let click = match dropdown_hit(dd_count, dd_scroll, dd_anchor, x, y) {
                    Some(row) => DetailClick::SelectDropdown(row),
                    None => DetailClick::CloseDropdown,
                };
                apply_click(hwnd, click);
                return LRESULT(0);
            }
            let content_w = detail_content_w_dip(hwnd);
            let click = classify_click(&draft_snap, None, x, y, content_w, detail_content_h_dip(hwnd));
            if matches!(click, DetailClick::None) && draft_snap.kind == WidgetKind::Text {
                if let Some(si) = preview_sticker_hit(&draft_snap, x, y, content_w) {
                    apply_click(hwnd, DetailClick::SelectPreviewSticker(si));
                    return LRESULT(0);
                }
            }
            apply_click(hwnd, click);
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if let Some(st) = state_mut(hwnd) {
                match code {
                    EN_SETFOCUS => {
                        st.focused = Some(id);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    EN_KILLFOCUS => {
                        if st.focused == Some(id) {
                            st.focused = None;
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        if id == ID_CITY && st.draft.kind.is_weather() {
                            let city = get_text(hwnd, ID_CITY).trim().to_string();
                            st.draft.weather_city = city.clone();
                            island_window::refresh_weather_city(&city);
                        }
                    }
                    EN_CHANGE => {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER_PREVIEW_REFRESH);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DetailState;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if !ptr.is_null() {
                let st = Box::from_raw(ptr);
                let _ = DeleteObject(st.font);
                let _ = DeleteObject(st.field_brush);
                drop(st);
            }
            DETAIL_HWND.with(|s| {
                if s.borrow().map(|h| h == hwnd).unwrap_or(false) {
                    *s.borrow_mut() = None;
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn element_toggle_follows_recommended_size_only_when_unmodified() {
        let mut d = DesktopWidgetConfig::for_kind(WidgetKind::Network, 0);
        // Default size matches recommended -> toggling show_traffic auto-grows height
        assert_eq!((d.width, d.height), recommended_network_size(&d));
        let h0 = d.height;
        assert!(toggle_element_flag(&mut d, 3));
        assert!(d.show_traffic);
        assert!(d.height > h0, "auto-follow recommended height");

        // Manual custom size -> subsequent toggles keep manual size
        d.width = 512;
        d.height = 260;
        assert!(toggle_element_flag(&mut d, 2));
        assert_eq!((d.width, d.height), (512, 260));
        // New info / probe switches follow the same manual-size-preserving rule.
        assert!(toggle_element_flag(&mut d, 4));
        assert!(d.show_local_ip);
        assert!(toggle_element_flag(&mut d, 7));
        assert!(d.show_latency);
        assert_eq!((d.width, d.height), (512, 260));
    }

    #[test]
    fn cannot_turn_off_all_elements() {
        let mut d = DesktopWidgetConfig::for_kind(WidgetKind::Network, 0);
        d.show_chart = false;
        d.show_traffic = false;
        d.show_up_speed = false;
        // Only download left -> turning it off is rejected
        assert!(!toggle_element_flag(&mut d, 0));
        assert!(d.show_down_speed);
        assert_eq!(d.show_up_speed, false);

        // New elements alone can keep the card valid without forcing download speed.
        let mut only = DesktopWidgetConfig::for_kind(WidgetKind::Network, 0);
        only.show_down_speed = false;
        only.show_up_speed = false;
        only.show_chart = false;
        only.show_traffic = false;
        only.show_latency = true;
        assert!(!toggle_element_flag(&mut only, 7), "last remaining element cannot be turned off");
        assert!(only.show_latency);
        assert!(!only.show_down_speed);
    }

    #[test]
    fn legacy_sized_card_auto_follows_on_first_new_element_toggle() {
        let mut d = DesktopWidgetConfig::for_kind(WidgetKind::Network, 0);
        d.show_traffic = true;
        let (_, legacy_h) = legacy_recommended_network_size(&d);
        assert_eq!(legacy_h, 274, "matches the previous release's recommended full card height");
        d.width = 344;
        d.height = legacy_h;
        assert!(d.height < recommended_network_size(&d).1);
        assert!(toggle_element_flag(&mut d, 4));
        assert!(d.show_local_ip);
        assert!(d.height > legacy_h, "first new toggle upgrades an untouched legacy size");
        assert_eq!((d.width, d.height), recommended_network_size(&d));
    }

    #[test]
    fn detail_layout_fits_and_never_overlaps_footer_across_flags() {
        let base = DesktopWidgetConfig::for_kind(WidgetKind::Network, 0);
        for mask in 0u8..64 {
            let mut cfg = base.clone();
            cfg.show_chart = (mask & 1) != 0;
            cfg.show_traffic = (mask & 2) != 0;
            cfg.traffic_mode = if (mask & 4) != 0 { TrafficMode::Cycle } else { TrafficMode::Continuous };
            cfg.show_latency = (mask & 8) != 0;
            cfg.show_packet_loss = (mask & 16) != 0;
            cfg.show_local_ip = (mask & 32) != 0;
            cfg.latency_display = if (mask & 8) == 0 { LatencyDisplay::Realtime } else { LatencyDisplay::Curve };
            cfg.loss_display = if (mask & 16) == 0 { LossDisplay::Realtime } else { LossDisplay::Blocks };
            let l = detail_layout(&cfg);
            let mut rects = vec![l.back, l.title, l.layer, l.cancel, l.save];
            for r in [l.body, l.latency_display, l.loss_display, l.adapter, l.interval, l.unit, l.chart_win, l.traffic_mode, l.cycle_hours, l.reset_now, l.size_preset, l.delete_sticker].into_iter().flatten() {
                rects.push(r);
            }
            for slot in l.elem_switches.iter().flatten() {
                rects.push(*slot);
            }
            for r in &rects {
                assert!(r.l >= 0.0 && r.r <= 534.0 && r.t >= 0.0 && r.b <= 620.0, "out of bounds {r:?} for mask {mask}");
            }
            if let Some(rn) = l.reset_now {
                assert!(rn.b < 564.0, "reset-now button overlaps footer hairline for mask {mask}");
            }
            if let (Some(ld), Some(ad)) = (l.loss_display.or(l.latency_display), l.adapter) {
                assert!(ld.b < ad.t, "probe display rows overlap adapter row for mask {mask}");
            }
            assert!(l.cancel.b <= 608.0 && l.cancel.r < l.save.l);
        }
    }

    #[test]
    fn sticker_palette_and_preview_hit_work() {
        assert_eq!(sticker_tile_at(sticker_tile_rect(0).l + 5.0, sticker_tile_rect(0).t + 5.0), Some(0));
        assert_eq!(sticker_tile_at(sticker_tile_rect(11).l + 5.0, sticker_tile_rect(11).t + 5.0), Some(11));
        assert_eq!(sticker_tile_at(10.0, 10.0), None);
        // Preview sticker hit via shared transform
        let mut cfg = DesktopWidgetConfig::for_kind(WidgetKind::Text, 0);
        cfg.width = 360;
        cfg.height = 180;
        cfg.elements.push(clipisland_core::widgets::WidgetElement {
            art: ElementArt::Star,
            x_ratio: 0.5,
            y_ratio: 0.5,
            size: 44.0,
        });
        let stage = preview_stage_box();
        let (s, tx, ty) = preview_transform(stage, 360.0, 180.0);
        let px = tx + 180.0 * s;
        let py = ty + 90.0 * s;
        assert_eq!(preview_sticker_hit(&cfg, px, py, 534.0), Some(0));
        assert_eq!(preview_sticker_hit(&cfg, stage.l + 1.0, stage.t + 1.0, 534.0), None);
    }

    #[test]
    fn click_routing_and_dropdown_hit_are_consistent() {
        let net = DesktopWidgetConfig::for_kind(WidgetKind::Network, 0);
        let l = detail_layout(&net);
        assert_eq!(classify_click(&net, None, (l.save.l + l.save.r) * 0.5, (l.save.t + l.save.b) * 0.5, 534.0, 620.0), DetailClick::Save);
        assert_eq!(classify_click(&net, None, (l.back.l + l.back.r) * 0.5, (l.back.t + l.back.b) * 0.5, 534.0, 620.0), DetailClick::Back);
        let e0 = l.elem_switches[0].unwrap();
        assert_eq!(classify_click(&net, None, (e0.l + e0.r) * 0.5, (e0.t + e0.b) * 0.5, 534.0, 620.0), DetailClick::ToggleElem(0));
        let e4 = l.elem_switches[4].unwrap();
        assert_eq!(classify_click(&net, None, (e4.l + e4.r) * 0.5, (e4.t + e4.b) * 0.5, 534.0, 620.0), DetailClick::ToggleElem(4));
        let probe_cfg = DesktopWidgetConfig { show_latency: true, show_packet_loss: true, ..net.clone() };
        let lp = detail_layout(&probe_cfg);
        let ld = lp.latency_display.unwrap();
        let xl = lp.loss_display.unwrap();
        assert!(ld.b < xl.t, "latency and packet-loss display controls are separate rows");
        assert_eq!(classify_click(&probe_cfg, None, (ld.l + ld.r) * 0.5, (ld.t + ld.b) * 0.5, 534.0, 620.0), DetailClick::SetLatencyDisplay(1));
        assert_eq!(classify_click(&probe_cfg, None, (xl.l + xl.r) * 0.5, (xl.t + xl.b) * 0.5, 534.0, 620.0), DetailClick::SetLossDisplay(1));
        // Open dropdown intercepts underlying buttons as CloseDropdown (caller handles SelectDropdown first)
        // Wider window shifts right column buttons consistently with layout
        let l_wide = detail_layout_w(&net, 800.0, 620.0);
        assert_eq!(classify_click(&net, None, (l_wide.save.l + l_wide.save.r) * 0.5, (l_wide.save.t + l_wide.save.b) * 0.5, 800.0, 620.0), DetailClick::Save);
        assert_eq!(classify_click(&net, Some(DropKind::ChartWindow), (l.save.l + l.save.r) * 0.5, (l.save.t + l.save.b) * 0.5, 534.0, 620.0), DetailClick::CloseDropdown);

        // dropdown_hit respects scroll and item bounds
        let anchor = l.chart_win.unwrap_or(l.adapter.unwrap());
        let hit = dropdown_hit(12, 2, anchor, anchor.l + 20.0, anchor.b + 6.0);
        assert_eq!(hit, Some(0), "row index is relative to scroll, caller adds scroll");
    }
}
