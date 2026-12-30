//! In-window "detail layer" of the desktop-card manager (inside the settings window).
//!
//! Hosted as a child HWND covering the settings content area (`x >= SIDEBAR_W`). All controls
//! except text input fields are Direct2D self-drawn using `ThemePalette` and `TypographyContext`.
//! Native `EDIT` child controls sit inside rounded fields so IME/clipboard remain native.
//!
//! Uses a clean two-tab progressive-disclosure layout (`内容` / `外观`) beside a full-height
//! dot-grid live preview canvas.

use crate::platform_win::d2d_kit;
use crate::platform_win::element_art::draw_element_art;
use crate::platform_win::island_window;
pub use crate::platform_win::messages::WM_WIDGET_DETAIL_ACTION;
use crate::platform_win::net_monitor::{self, AdapterInfo};
use crate::platform_win::typography::TypographyContext;
use crate::platform_win::widget_card_view::{
    chart_window_label, draw_card_ex, live_data_for_preview, traffic_mode_badge,
};
use crate::ui_model::{ThemePalette, UiRadius};
use clipisland_core::widgets::{
    legacy_recommended_network_size, parse_hex_color, recommended_network_size,
    DesktopWidgetConfig, ElementArt, LatencyDisplay, LossDisplay, SpeedUnit, TrafficMode,
    WidgetKind, WidgetLayer, CARD_THEME_PRESETS, NETWORK_CARD_ID, STICKY_NOTE_PRESETS,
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
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
    ID2D1SolidColorBrush, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, InvalidateRect,
    ScreenToClient, SetBkColor, SetTextColor, HBRUSH, HDC, HFONT, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::{ChooseColorW, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW};
use windows::Win32::UI::Controls::{SetWindowTheme, EM_SETLIMITTEXT};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos, GetDlgItem,
    GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, KillTimer, LoadCursorW, MoveWindow,
    PostMessageW, RegisterClassW, SendMessageW, SetCursor, SetTimer, SetWindowLongPtrW,
    SetWindowTextW, ShowWindow, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE, ES_WANTRETURN,
    GWLP_USERDATA, HMENU, IDC_ARROW, IDC_HAND, SW_HIDE, SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_CAPTURECHANGED, WM_COMMAND, WM_CTLCOLOREDIT, WM_DESTROY, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT,
    WM_SETCURSOR, WM_SETFONT, WM_SIZE, WM_TIMER, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN,
    WS_CLIPSIBLINGS, WS_TABSTOP, WS_VISIBLE,
};

const DETAIL_CLASS: PCWSTR = w!("ClipIslandWidgetDetailClass");
const TIMER_PREVIEW_REFRESH: usize = 0x61;

const ID_TITLE: i32 = 201;
const ID_BODY: i32 = 202;
const ID_WIDTH: i32 = 220;
const ID_HEIGHT: i32 = 221;
const ID_RADIUS: i32 = 222;
const ID_BODY_SIZE: i32 = 224;
const ID_CITY: i32 = 225;

const EN_SETFOCUS: u32 = 0x0100;
const EN_KILLFOCUS: u32 = 0x0200;
const EN_CHANGE: u32 = 0x0300;

const OPACITY_SLIDER_MIN: f32 = 0.30;
const OPACITY_SLIDER_MAX: f32 = 1.00;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailTarget {
    NewCard(WidgetKind),
    FixedNetwork,
    UserCard(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailSubTab {
    Content,
    Style,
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

/// Left column right edge in DIPs (expands slightly on wide windows while keeping the preview spacious).
pub fn left_col_right(content_w: f32) -> f32 {
    316.0 + ((content_w - 534.0) * 0.28).clamp(0.0, 56.0)
}

/// Extra downward offset for footer buttons so they stay near the bottom on tall windows.
pub fn footer_dy(content_h: f32) -> f32 {
    (content_h - 620.0).max(0.0)
}

/// Full-height serene preview stage box on the right column.
pub fn preview_stage_box_wh(content_w: f32, content_h: f32) -> BoxD {
    let stage_l = left_col_right(content_w) + 16.0;
    let stage_r = (content_w - 18.0).max(stage_l + 184.0);
    let footer_y = 564.0 + footer_dy(content_h);
    let stage_b = (footer_y - 40.0).max(300.0);
    b(stage_l, 58.0, stage_r, stage_b)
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

/// Convert pointer `x` on the opacity slider track to an opacity value in `[0.30, 1.00]`.
pub fn opacity_from_slider_x(slider: BoxD, x: f32) -> f32 {
    let w = slider.w().max(1.0);
    let t = ((x - slider.l) / w).clamp(0.0, 1.0);
    let raw = OPACITY_SLIDER_MIN + t * (OPACITY_SLIDER_MAX - OPACITY_SLIDER_MIN);
    ((raw * 100.0).round() / 100.0).clamp(OPACITY_SLIDER_MIN, OPACITY_SLIDER_MAX)
}

pub struct DetailLayout {
    // Persistent header & footer & right preview actions
    pub back: BoxD,
    pub subtab_seg: BoxD,
    pub stage: BoxD,
    pub reset_pos: BoxD,
    pub reco_size: Option<BoxD>,
    pub cancel: BoxD,
    pub save: BoxD,

    // Active tab text inputs (only Some when visible on current kind + subtab)
    pub title: Option<BoxD>,
    pub body: Option<BoxD>,
    pub weather_city: Option<BoxD>,
    pub width: Option<BoxD>,
    pub height: Option<BoxD>,
    pub radius: Option<BoxD>,
    pub body_size: Option<BoxD>,

    // Content tab: theme color swatches & shortcut to Style tab
    pub theme_dots: [Option<BoxD>; 8],
    pub theme_section_y: Option<f32>,
    pub custom_color_link: Option<BoxD>,

    // Content tab: Text stickers (6x2 grid + inline header controls)
    pub sticker_header_y: Option<f32>,
    pub sticker_tiles: [Option<BoxD>; 12],
    pub size_preset: Option<BoxD>,
    pub delete_sticker: Option<BoxD>,

    // Content tab: Weather
    pub weather_refresh: Option<BoxD>,
    pub weather_unit: Option<BoxD>,
    pub weather_group_card: Option<BoxD>,
    pub weather_details: Option<BoxD>,
    pub weather_forecast: Option<BoxD>,

    // Content tab: SystemMonitor
    pub sys_group_card: Option<BoxD>,
    pub sys_switches: [Option<BoxD>; 5],

    // Content tab: Network (9 clickable pill chips + grouped settings card)
    pub elem_chips: [Option<BoxD>; 9],
    pub net_group_card: Option<BoxD>,
    pub adapter: Option<BoxD>,
    pub interval: Option<BoxD>,
    pub unit: Option<BoxD>,
    pub chart_win: Option<BoxD>,
    pub latency_display: Option<BoxD>,
    pub loss_display: Option<BoxD>,
    pub traffic_mode: Option<BoxD>,
    pub cycle_hours: Option<BoxD>,
    pub reset_now: Option<BoxD>,

    // Style tab: Display & Layer, Opacity Slider, Dimensions, 4 Color Swatches
    pub style_display_card: Option<BoxD>,
    pub vis_switch: Option<BoxD>,
    pub through_switch: Option<BoxD>,
    pub layer: Option<BoxD>,
    pub style_metrics_card: Option<BoxD>,
    pub opacity_slider: Option<BoxD>,
    pub swatches: [Option<BoxD>; 4],
}

fn empty_layout(content_w: f32, content_h: f32, kind: WidgetKind) -> DetailLayout {
    let r_edge = (content_w - 18.0).max(516.0);
    let dy = footer_dy(content_h);
    let stage = preview_stage_box_wh(content_w, content_h);
    let meta_t = stage.b + 8.0;
    let meta_b = stage.b + 30.0;
    let reset_pos = b(stage.r - 70.0, meta_t, stage.r, meta_b);
    let reco_size = if kind.is_network() {
        Some(b(reset_pos.l - 62.0, meta_t, reset_pos.l - 6.0, meta_b))
    } else {
        None
    };
    DetailLayout {
        back: b(16.0, 9.0, 74.0, 35.0),
        subtab_seg: b(r_edge - 128.0, 9.0, r_edge, 35.0),
        stage,
        reset_pos,
        reco_size,
        cancel: b(r_edge - 158.0, 574.0 + dy, r_edge - 86.0, 604.0 + dy),
        save: b(r_edge - 76.0, 574.0 + dy, r_edge, 604.0 + dy),
        title: None,
        body: None,
        weather_city: None,
        width: None,
        height: None,
        radius: None,
        body_size: None,
        theme_dots: [None; 8],
        theme_section_y: None,
        custom_color_link: None,
        sticker_header_y: None,
        sticker_tiles: [None; 12],
        size_preset: None,
        delete_sticker: None,
        weather_refresh: None,
        weather_unit: None,
        weather_group_card: None,
        weather_details: None,
        weather_forecast: None,
        sys_group_card: None,
        sys_switches: [None; 5],
        elem_chips: [None; 9],
        net_group_card: None,
        adapter: None,
        interval: None,
        unit: None,
        chart_win: None,
        latency_display: None,
        loss_display: None,
        traffic_mode: None,
        cycle_hours: None,
        reset_now: None,
        style_display_card: None,
        vis_switch: None,
        through_switch: None,
        layer: None,
        style_metrics_card: None,
        opacity_slider: None,
        swatches: [None; 4],
    }
}

fn place_theme_dots(l: &mut DetailLayout, kind: WidgetKind, left: f32, right: f32, y_label: f32) {
    l.theme_section_y = Some(y_label);
    l.custom_color_link = Some(b(right - 78.0, y_label - 1.0, right, y_label + 17.0));
    let count = theme_presets_for(kind).len().min(8);
    let dot_d = 24.0;
    let gap = if count > 6 { 10.0 } else { 11.0 };
    let y = y_label + 24.0;
    for i in 0..count {
        let dl = left + i as f32 * (dot_d + gap);
        l.theme_dots[i] = Some(b(dl, y, dl + dot_d, y + dot_d));
    }
}

/// Pure responsive layout for the active card kind and subtab (`内容` or `外观`).
pub fn detail_layout_w(
    cfg: &DesktopWidgetConfig,
    subtab: DetailSubTab,
    content_w: f32,
    content_h: f32,
) -> DetailLayout {
    let mut l = empty_layout(content_w, content_h, cfg.kind);
    let left = 18.0f32;
    let right = left_col_right(content_w);
    let col_w = right - left;

    match subtab {
        DetailSubTab::Content => match cfg.kind {
            WidgetKind::Text => {
                l.title = Some(b(left, 76.0, right, 106.0));
                l.body = Some(b(left, 134.0, right, 274.0));
                place_theme_dots(&mut l, cfg.kind, left, right, 292.0);
                let sy = 358.0;
                l.sticker_header_y = Some(sy);
                if !cfg.elements.is_empty() {
                    l.delete_sticker = Some(b(right - 38.0, sy - 2.0, right, sy + 18.0));
                    l.size_preset = Some(b(right - 126.0, sy - 2.0, right - 44.0, sy + 18.0));
                }
                let cols = 6usize;
                let gap = 6.0;
                let tile_w = (col_w - gap * (cols as f32 - 1.0)) / cols as f32;
                let tile_h = 36.0;
                let grid_y = sy + 24.0;
                for i in 0..ElementArt::ALL.len().min(12) {
                    let c = (i % cols) as f32;
                    let r = (i / cols) as f32;
                    let tl = left + c * (tile_w + gap);
                    let tt = grid_y + r * (tile_h + gap);
                    l.sticker_tiles[i] = Some(b(tl, tt, tl + tile_w, tt + tile_h));
                }
            }
            WidgetKind::StickyNote => {
                l.title = Some(b(left, 76.0, right, 106.0));
                l.body = Some(b(left, 134.0, right, 364.0));
                place_theme_dots(&mut l, cfg.kind, left, right, 384.0);
            }
            WidgetKind::Weather => {
                l.weather_city = Some(b(left, 76.0, right - 64.0, 106.0));
                l.weather_refresh = Some(b(right - 56.0, 76.0, right, 106.0));
                l.weather_unit = Some(b(right - 144.0, 138.0, right, 164.0));
                let card_t = 180.0;
                let row_h = 38.0;
                l.weather_group_card = Some(b(left, card_t, right, card_t + row_h * 2.0));
                l.weather_details = Some(b(left + 12.0, card_t, right - 12.0, card_t + row_h));
                l.weather_forecast =
                    Some(b(left + 12.0, card_t + row_h, right - 12.0, card_t + row_h * 2.0));
                place_theme_dots(&mut l, cfg.kind, left, right, card_t + row_h * 2.0 + 22.0);
            }
            WidgetKind::SystemMonitor => {
                l.title = Some(b(left, 76.0, right, 106.0));
                let card_t = 122.0;
                let row_h = 36.0;
                l.sys_group_card = Some(b(left, card_t, right, card_t + row_h * 5.0));
                for i in 0..5 {
                    let y = card_t + i as f32 * row_h;
                    l.sys_switches[i] = Some(b(left + 12.0, y, right - 12.0, y + row_h));
                }
                place_theme_dots(&mut l, cfg.kind, left, right, card_t + row_h * 5.0 + 20.0);
            }
            WidgetKind::Calendar => {
                l.title = Some(b(left, 76.0, right, 106.0));
                place_theme_dots(&mut l, cfg.kind, left, right, 168.0);
            }
            WidgetKind::Network => {
                // 3x3 clean clickable pill chips
                let gap_x = 6.0;
                let gap_y = 6.0;
                let chip_w = (col_w - gap_x * 2.0) / 3.0;
                let chip_h = 24.0;
                let chip_y0 = 78.0;
                for i in 0..9 {
                    let col = (i % 3) as f32;
                    let row = (i / 3) as f32;
                    let cl = left + col * (chip_w + gap_x);
                    let ct = chip_y0 + row * (chip_h + gap_y);
                    l.elem_chips[i] = Some(b(cl, ct, cl + chip_w, ct + chip_h));
                }

                // Dynamic grouped settings card
                let card_t = chip_y0 + 3.0 * chip_h + 2.0 * gap_y + 12.0; // 174.0
                let pad_x = 12.0;
                let row_h = 28.0;
                let ctrl_l = left + 76.0;
                let ctrl_r = right - pad_x;
                let mut cur = card_t + 6.0;

                l.adapter = Some(b(ctrl_l, cur + 2.0, ctrl_r, cur + row_h - 3.0));
                cur += row_h;
                l.interval = Some(b(ctrl_l, cur + 2.0, ctrl_r, cur + row_h - 3.0));
                cur += row_h;
                l.unit = Some(b(ctrl_r - 116.0, cur + 2.0, ctrl_r, cur + row_h - 3.0));
                cur += row_h;
                if cfg.show_chart {
                    l.chart_win = Some(b(ctrl_l, cur + 2.0, ctrl_r, cur + row_h - 3.0));
                    cur += row_h;
                }
                if cfg.show_latency {
                    l.latency_display = Some(b(ctrl_r - 116.0, cur + 2.0, ctrl_r, cur + row_h - 3.0));
                    cur += row_h;
                }
                if cfg.show_packet_loss {
                    l.loss_display = Some(b(ctrl_r - 126.0, cur + 2.0, ctrl_r, cur + row_h - 3.0));
                    cur += row_h;
                }
                if cfg.show_traffic {
                    l.traffic_mode = Some(b(ctrl_l, cur + 2.0, ctrl_r, cur + row_h - 3.0));
                    cur += row_h;
                    if cfg.traffic_mode == TrafficMode::Cycle {
                        l.cycle_hours = Some(b(ctrl_l, cur + 2.0, ctrl_r - 52.0, cur + row_h - 3.0));
                        l.reset_now = Some(b(ctrl_r - 46.0, cur + 2.0, ctrl_r, cur + row_h - 3.0));
                    } else {
                        l.reset_now = Some(b(ctrl_r - 94.0, cur + 2.0, ctrl_r, cur + row_h - 3.0));
                    }
                    cur += row_h;
                }
                let card_b = cur + 6.0;
                l.net_group_card = Some(b(left, card_t, right, card_b));
                place_theme_dots(&mut l, cfg.kind, left, right, card_b + 14.0);
            }
        },
        DetailSubTab::Style => {
            // Card 1: Display, click-through & window layer
            let c1_t = 58.0;
            let r1_h = 38.0;
            let r2_h = 46.0;
            let r3_h = 40.0;
            l.style_display_card = Some(b(left, c1_t, right, c1_t + r1_h + r2_h + r3_h));
            l.vis_switch = Some(b(left + 12.0, c1_t, right - 12.0, c1_t + r1_h));
            l.through_switch =
                Some(b(left + 12.0, c1_t + r1_h, right - 12.0, c1_t + r1_h + r2_h));
            l.layer = Some(b(
                right - 134.0,
                c1_t + r1_h + r2_h + 7.0,
                right - 12.0,
                c1_t + r1_h + r2_h + r3_h - 7.0,
            ));

            // Card 2: Opacity slider + Radius/FontSize + Width/Height
            let c2_t = c1_t + r1_h + r2_h + r3_h + 12.0; // 194.0
            let inner_l = left + 12.0;
            let inner_r = right - 12.0;
            let half_gap = 10.0;
            let half_w = (inner_r - inner_l - half_gap) * 0.5;

            l.opacity_slider = Some(b(inner_l, c2_t + 26.0, inner_r, c2_t + 48.0));
            l.radius = Some(b(inner_l, c2_t + 72.0, inner_l + half_w, c2_t + 98.0));
            l.body_size = Some(b(inner_l + half_w + half_gap, c2_t + 72.0, inner_r, c2_t + 98.0));
            l.width = Some(b(inner_l, c2_t + 122.0, inner_l + half_w, c2_t + 148.0));
            l.height = Some(b(inner_l + half_w + half_gap, c2_t + 122.0, inner_r, c2_t + 148.0));
            let c2_b = c2_t + 160.0;
            l.style_metrics_card = Some(b(left, c2_t, right, c2_b));

            // Group 3: 4 clean circular color-picker tiles (no raw #HEX clutter)
            let sw_t = c2_b + 34.0;
            let sw_gap = 8.0;
            let sw_w = (col_w - sw_gap * 3.0) / 4.0;
            let sw_h = 56.0;
            for i in 0..4 {
                let sl = left + i as f32 * (sw_w + sw_gap);
                l.swatches[i] = Some(b(sl, sw_t, sl + sw_w, sw_t + sw_h));
            }

            // Network & Weather omit Title from the Content tab; offer it cleanly at the bottom of Style.
            if cfg.kind.is_network() || cfg.kind.is_weather() {
                let ty = sw_t + sw_h + 30.0;
                l.title = Some(b(left, ty, right, ty + 28.0));
            }
        }
    }

    l
}

/// Default minimum-size layout helper (used in tests).
#[cfg(test)]
pub fn detail_layout(cfg: &DesktopWidgetConfig, subtab: DetailSubTab) -> DetailLayout {
    detail_layout_w(cfg, subtab, 534.0, 620.0)
}

struct DetailD2d {
    _factory: ID2D1Factory,
    typo: TypographyContext,
    rt: ID2D1HwndRenderTarget,
    font_body: IDWriteTextFormat,
    font_bold: IDWriteTextFormat,
    font_small: IDWriteTextFormat,
    font_seg: IDWriteTextFormat,
}

struct DetailState {
    hwnd: HWND,
    parent: HWND,
    target: DetailTarget,
    subtab: DetailSubTab,
    draft: DesktopWidgetConfig,
    dark: bool,
    scale: f32,
    font: HFONT,
    field_brush: HBRUSH,
    focused: Option<i32>,
    selected_sticker: Option<usize>,
    dragging_opacity: bool,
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

pub fn open(
    settings_hwnd: HWND,
    target: DetailTarget,
    draft: DesktopWidgetConfig,
    dark: bool,
    sidebar_w: f32,
) {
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

        let font = CreateFontW(
            -(13.0 * scale).round() as i32,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            1,
            0,
            0,
            5,
            0,
            w!("Microsoft YaHei UI"),
        );
        let field_brush = CreateSolidBrush(rgb_to_colorref(field_rgb(dark)));
        let mut draft_norm = draft;
        draft_norm.normalize();
        let is_net = draft_norm.kind.is_network();
        let adapters = net_monitor::list_adapters();

        let st = Box::new(DetailState {
            hwnd,
            parent: settings_hwnd,
            target,
            subtab: DetailSubTab::Content,
            draft: draft_norm,
            dark,
            scale,
            font,
            field_brush,
            focused: None,
            selected_sticker: None,
            dragging_opacity: false,
            open_dropdown: None,
            dropdown_scroll: 0,
            adapters,
            d2d: init_detail_d2d(hwnd).ok(),
        });
        let ptr = Box::into_raw(st);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        DETAIL_HWND.with(|s| *s.borrow_mut() = Some(hwnd));

        create_native_edits(hwnd, &(*ptr).draft, font, dark);
        position_native_edits(hwnd, &(*ptr).draft, DetailSubTab::Content);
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
        let first_id = if (*ptr).draft.kind.is_weather() {
            Some(ID_CITY)
        } else if !(*ptr).draft.kind.is_network() {
            Some(ID_TITLE)
        } else {
            None
        };
        if let Some(fid) = first_id {
            if let Ok(first) = GetDlgItem(hwnd, fid) {
                let _ = SetFocus(first);
            }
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
    if dark {
        [0.116, 0.124, 0.144]
    } else {
        [1.0, 1.0, 1.0]
    }
}

fn field_rgba(dark: bool) -> [f32; 4] {
    let [r, g, b] = field_rgb(dark);
    [r, g, b, 1.0]
}

fn input_border(dark: bool) -> [f32; 4] {
    if dark {
        [1.0, 1.0, 1.0, 0.12]
    } else {
        [0.059, 0.090, 0.165, 0.15]
    }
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
    let font_bold = mk(13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
    let font_small = mk(11.0, DWRITE_FONT_WEIGHT_NORMAL)?;
    let font_seg = mk(11.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
    let _ = font_seg.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
    Ok(DetailD2d {
        _factory: factory,
        typo,
        rt,
        font_body,
        font_bold,
        font_small,
        font_seg,
    })
}

unsafe fn add_edit(
    parent: HWND,
    id: i32,
    text: &str,
    multiline: bool,
    limit: usize,
    font: HFONT,
    dark: bool,
) -> HWND {
    let wide: Vec<u16> = OsStr::new(text).encode_wide().chain(Some(0)).collect();
    let mut style = WS_CHILD.0 | WS_TABSTOP.0;
    if multiline {
        // Omit WS_VSCROLL so Windows never draws a jarring classic scrollbar strip inside rounded fields;
        // ES_AUTOVSCROLL still allows smooth mouse-wheel and keyboard scrolling natively.
        style |= (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32;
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
        let theme = if dark { w!("DarkMode_Explorer") } else { w!("Explorer") };
        let _ = SetWindowTheme(hwnd, theme, PCWSTR::null());
    }
    hwnd
}

unsafe fn create_native_edits(parent: HWND, cfg: &DesktopWidgetConfig, font: HFONT, dark: bool) {
    add_edit(parent, ID_TITLE, &cfg.title, false, WIDGET_MAX_TITLE_CHARS, font, dark);
    add_edit(parent, ID_BODY, &cfg.body, true, WIDGET_MAX_BODY_CHARS, font, dark);
    add_edit(parent, ID_WIDTH, &cfg.width.to_string(), false, 8, font, dark);
    add_edit(parent, ID_HEIGHT, &cfg.height.to_string(), false, 8, font, dark);
    add_edit(parent, ID_RADIUS, &cfg.corner_radius.to_string(), false, 8, font, dark);
    add_edit(parent, ID_BODY_SIZE, &fmt_num(cfg.body_size), false, 8, font, dark);
    add_edit(parent, ID_CITY, &cfg.weather_city, false, 48, font, dark);
}

unsafe fn position_native_edits(hwnd: HWND, cfg: &DesktopWidgetConfig, subtab: DetailSubTab) {
    let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
    let l = detail_layout_w(cfg, subtab, detail_content_w_dip(hwnd), detail_content_h_dip(hwnd));
    let place = |id: i32, opt_r: Option<BoxD>, multiline: bool| {
        if let Ok(ctl) = GetDlgItem(hwnd, id) {
            if let Some(r) = opt_r {
                let (il, it, iw, ih) = if multiline {
                    (r.l + 10.0, r.t + 8.0, r.w() - 20.0, r.h() - 16.0)
                } else {
                    (r.l + 8.0, r.t + 4.0, r.w() - 16.0, r.h() - 8.0)
                };
                let _ = MoveWindow(
                    ctl,
                    (il * scale).round() as i32,
                    (it * scale).round() as i32,
                    (iw.max(4.0) * scale).round() as i32,
                    (ih.max(4.0) * scale).round() as i32,
                    true,
                );
                let _ = ShowWindow(ctl, SW_SHOW);
            } else {
                let _ = ShowWindow(ctl, SW_HIDE);
            }
        }
    };
    place(ID_TITLE, l.title, false);
    place(ID_BODY, l.body, true);
    place(ID_CITY, l.weather_city, false);
    place(ID_WIDTH, l.width, false);
    place(ID_HEIGHT, l.height, false);
    place(ID_RADIUS, l.radius, false);
    place(ID_BODY_SIZE, l.body_size, false);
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

fn draft_with_inputs(hwnd: HWND, base: &DesktopWidgetConfig) -> DesktopWidgetConfig {
    let mut cfg = base.clone();
    cfg.title = get_text(hwnd, ID_TITLE);
    cfg.body = get_text(hwnd, ID_BODY);
    cfg.weather_city = get_text(hwnd, ID_CITY);
    cfg.width = get_num(hwnd, ID_WIDTH, cfg.width as f32).round() as i32;
    cfg.height = get_num(hwnd, ID_HEIGHT, cfg.height as f32).round() as i32;
    cfg.corner_radius = get_num(hwnd, ID_RADIUS, cfg.corner_radius as f32).round() as i32;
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

/// Pure toggle of one of the 9 network element chips (0..=8):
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

fn theme_presets_for(kind: WidgetKind) -> &'static [(&'static str, &'static str, &'static str, &'static str, &'static str)] {
    if kind.is_sticky_note() {
        &STICKY_NOTE_PRESETS
    } else {
        &CARD_THEME_PRESETS
    }
}

unsafe fn mk_brush(rt: &ID2D1HwndRenderTarget, rgba: [f32; 4]) -> Option<ID2D1SolidColorBrush> {
    let target: ID2D1RenderTarget = rt.clone().into();
    d2d_kit::cached_brush(&target, rgba)
}

unsafe fn draw_box_brush(
    rt: &ID2D1HwndRenderTarget,
    r: BoxD,
    radius: f32,
    brush: &ID2D1SolidColorBrush,
) {
    rt.FillRoundedRectangle(
        &D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius },
        brush,
    );
}

unsafe fn draw_str(
    rt: &ID2D1HwndRenderTarget,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: D2D_RECT_F,
    brush: &ID2D1SolidColorBrush,
    align: i32,
) {
    match align {
        1 => {
            let _ = fmt.SetTextAlignment(
                windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_TRAILING,
            );
        }
        2 => {
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        }
        _ => {
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        }
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    rt.DrawText(
        &wide,
        fmt,
        &rect,
        brush,
        windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
        DWRITE_MEASURING_MODE_NATURAL,
    );
}

unsafe fn draw_input_bg(
    rt: &ID2D1HwndRenderTarget,
    r: BoxD,
    focused: bool,
    dark: bool,
    accent: [f32; 4],
) {
    let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL };
    if let Some(b_bg) = mk_brush(rt, field_rgba(dark)) {
        rt.FillRoundedRectangle(&rr, &b_bg);
    }
    if let Some(b_bd) = mk_brush(rt, if focused { accent } else { input_border(dark) }) {
        rt.DrawRoundedRectangle(&rr, &b_bd, if focused { 1.5 } else { 1.0 }, None);
    }
}

unsafe fn draw_toggle(rt: &ID2D1HwndRenderTarget, box_r: BoxD, checked: bool, pal: &ThemePalette) {
    let sx = box_r.r - 34.0;
    let sy = box_r.t + (box_r.h() - 18.0) * 0.5;
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: sx, top: sy, right: sx + 34.0, bottom: sy + 18.0 },
        radiusX: 9.0,
        radiusY: 9.0,
    };
    if let Some(b_track) = mk_brush(rt, if checked { pal.accent } else { pal.row_selected }) {
        rt.FillRoundedRectangle(&rr, &b_track);
    }
    if !checked {
        if let Some(b_bd) = mk_brush(rt, pal.hairline) {
            rt.DrawRoundedRectangle(&rr, &b_bd, 1.0, None);
        }
    }
    if let Some(b_knob) = mk_brush(rt, [1.0, 1.0, 1.0, 1.0]) {
        let knob_x = if checked { sx + 24.5 } else { sx + 9.5 };
        rt.FillEllipse(
            &D2D1_ELLIPSE { point: D2D_POINT_2F { x: knob_x, y: sy + 9.0 }, radiusX: 6.5, radiusY: 6.5 },
            &b_knob,
        );
    }
}

/// Clean macOS/Apple-style soft segmented control (elevated white/translucent pill on muted track).
unsafe fn draw_segmented(
    rt: &ID2D1HwndRenderTarget,
    d2d: &DetailD2d,
    r: BoxD,
    labels: &[&str],
    selected: usize,
    dark: bool,
    pal: &ThemePalette,
) {
    if let Some(b_track) = mk_brush(rt, pal.row_selected) {
        draw_box_brush(rt, r, UiRadius::CONTROL, &b_track);
    }
    let n = labels.len().max(1);
    let pad = 2.0;
    let cw = (r.w() - pad * 2.0) / n as f32;
    for (i, label) in labels.iter().enumerate() {
        let cell = b(
            r.l + pad + i as f32 * cw,
            r.t + pad,
            r.l + pad + (i + 1) as f32 * cw,
            r.b - pad,
        );
        let on = i == selected;
        if on {
            let active_fill = if dark { [1.0, 1.0, 1.0, 0.14] } else { [1.0, 1.0, 1.0, 1.0] };
            if let Some(b_on) = mk_brush(rt, active_fill) {
                draw_box_brush(rt, cell, UiRadius::CONTROL_INNER, &b_on);
            }
            if !dark {
                if let Some(b_bd) = mk_brush(rt, [0.059, 0.090, 0.165, 0.08]) {
                    rt.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: cell.d2d(),
                            radiusX: UiRadius::CONTROL_INNER,
                            radiusY: UiRadius::CONTROL_INNER,
                        },
                        &b_bd,
                        1.0,
                        None,
                    );
                }
            }
        }
        let txt_col = if on { pal.ink_primary } else { pal.ink_secondary };
        if let Some(b_txt) = mk_brush(rt, txt_col) {
            draw_str(rt, if on { &d2d.font_seg } else { &d2d.font_small }, label, cell.d2d(), &b_txt, 2);
        }
    }
}

unsafe fn draw_button(
    rt: &ID2D1HwndRenderTarget,
    d2d: &DetailD2d,
    r: BoxD,
    label: &str,
    primary: bool,
    ghost: bool,
    pal: &ThemePalette,
) {
    if primary {
        if let Some(b_bg) = mk_brush(rt, pal.accent) {
            draw_box_brush(rt, r, UiRadius::CONTROL, &b_bg);
        }
    } else if !ghost {
        if let Some(b_bg) = mk_brush(rt, pal.row_selected) {
            draw_box_brush(rt, r, UiRadius::CONTROL, &b_bg);
        }
        if let Some(b_bd) = mk_brush(rt, pal.hairline) {
            rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL },
                &b_bd,
                1.0,
                None,
            );
        }
    }
    let txt_col = if primary {
        [1.0, 1.0, 1.0, 1.0]
    } else if ghost {
        pal.ink_secondary
    } else {
        pal.ink_primary
    };
    if let Some(b_t) = mk_brush(rt, txt_col) {
        draw_str(rt, &d2d.font_seg, label, r.d2d(), &b_t, 2);
    }
}

unsafe fn draw_chip(
    rt: &ID2D1HwndRenderTarget,
    d2d: &DetailD2d,
    r: BoxD,
    label: &str,
    active: bool,
    dark: bool,
    pal: &ThemePalette,
) {
    let rad = r.h() * 0.5;
    let fill = if active {
        [pal.accent[0], pal.accent[1], pal.accent[2], if dark { 0.18 } else { 0.11 }]
    } else if dark {
        [1.0, 1.0, 1.0, 0.03]
    } else {
        [0.980, 0.985, 0.992, 1.0]
    };
    let border = if active { pal.accent } else { pal.hairline };
    let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: rad, radiusY: rad };
    if let Some(b_bg) = mk_brush(rt, fill) {
        rt.FillRoundedRectangle(&rr, &b_bg);
    }
    if let Some(b_bd) = mk_brush(rt, border) {
        rt.DrawRoundedRectangle(&rr, &b_bd, 1.0, None);
    }
    if let Some(b_t) = mk_brush(rt, if active { pal.accent } else { pal.ink_secondary }) {
        draw_str(rt, if active { &d2d.font_seg } else { &d2d.font_small }, label, r.d2d(), &b_t, 2);
    }
}

unsafe fn draw_section_card(rt: &ID2D1HwndRenderTarget, r: BoxD, dark: bool, pal: &ThemePalette) {
    let sec_bg = if dark { [1.0, 1.0, 1.0, 0.035] } else { [0.972, 0.978, 0.988, 1.0] };
    if let Some(b_sec) = mk_brush(rt, sec_bg) {
        draw_box_brush(rt, r, UiRadius::CARD, &b_sec);
    }
    if let Some(b_bd) = mk_brush(rt, pal.hairline) {
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: UiRadius::CARD, radiusY: UiRadius::CARD },
            &b_bd,
            1.0,
            None,
        );
    }
}

unsafe fn draw_theme_dots(
    rt: &ID2D1HwndRenderTarget,
    d2d: &DetailD2d,
    st: &DetailState,
    l: &DetailLayout,
    pal: &ThemePalette,
) {
    let Some(y_label) = l.theme_section_y else { return };
    let left = 18.0;
    let right = left_col_right(detail_content_w_dip(st.hwnd));
    let title = if st.draft.kind.is_sticky_note() { "便签纸张" } else { "配色风格" };
    if let Some(b_ink2) = mk_brush(rt, pal.ink_secondary) {
        draw_str(rt, &d2d.font_small, title, D2D_RECT_F { left, top: y_label, right: right - 82.0, bottom: y_label + 16.0 }, &b_ink2, 0);
    }
    if let Some(link) = l.custom_color_link {
        if let Some(b_acc) = mk_brush(rt, pal.accent) {
            draw_str(rt, &d2d.font_small, "自定义颜色 ›", link.d2d(), &b_acc, 1);
        }
    }

    let presets = theme_presets_for(st.draft.kind);
    let cur_bg = st.draft.bg_color.to_ascii_uppercase();
    let b_ring_gap = mk_brush(rt, pal.island_bg);
    let b_ring_acc = mk_brush(rt, pal.accent);
    let b_dot_bd = mk_brush(rt, [0.50, 0.50, 0.50, 0.34]);

    for (i, &(_, bg_hex, _, _, _)) in presets.iter().enumerate() {
        let Some(dr) = l.theme_dots[i] else { continue };
        let active = cur_bg == bg_hex.to_ascii_uppercase();
        let rad = 6.0;

        if active {
            let outer = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: dr.l - 2.5,
                    top: dr.t - 2.5,
                    right: dr.r + 2.5,
                    bottom: dr.b + 2.5,
                },
                radiusX: rad + 2.0,
                radiusY: rad + 2.0,
            };
            if let Some(ref b_acc) = b_ring_acc {
                rt.DrawRoundedRectangle(&outer, b_acc, 1.8, None);
            }
            let gap = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: dr.l - 1.0,
                    top: dr.t - 1.0,
                    right: dr.r + 1.0,
                    bottom: dr.b + 1.0,
                },
                radiusX: rad + 0.8,
                radiusY: rad + 0.8,
            };
            if let Some(ref b_gap) = b_ring_gap {
                rt.DrawRoundedRectangle(&gap, b_gap, 1.4, None);
            }
        }

        let bg_rgb = parse_hex_color(bg_hex).unwrap_or([0.14, 0.15, 0.18]);
        let rr = D2D1_ROUNDED_RECT { rect: dr.d2d(), radiusX: rad, radiusY: rad };
        if let Some(b_bg) = mk_brush(rt, [bg_rgb[0], bg_rgb[1], bg_rgb[2], 1.0]) {
            rt.FillRoundedRectangle(&rr, &b_bg);
        }
        if let Some(ref b_bd) = b_dot_bd {
            rt.DrawRoundedRectangle(&rr, b_bd, 1.0, None);
        }
    }
}

unsafe fn draw_opacity_slider(
    rt: &ID2D1HwndRenderTarget,
    slider: BoxD,
    opacity: f32,
    pal: &ThemePalette,
) {
    let cy = (slider.t + slider.b) * 0.5;
    let track_h = 4.0;
    let t = ((opacity - OPACITY_SLIDER_MIN) / (OPACITY_SLIDER_MAX - OPACITY_SLIDER_MIN)).clamp(0.0, 1.0);
    let knob_x = slider.l + t * slider.w();

    let track = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: slider.l, top: cy - track_h * 0.5, right: slider.r, bottom: cy + track_h * 0.5 },
        radiusX: 2.0,
        radiusY: 2.0,
    };
    if let Some(b_tr) = mk_brush(rt, pal.row_selected) {
        rt.FillRoundedRectangle(&track, &b_tr);
    }
    let filled = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: slider.l, top: cy - track_h * 0.5, right: knob_x.max(slider.l + 4.0), bottom: cy + track_h * 0.5 },
        radiusX: 2.0,
        radiusY: 2.0,
    };
    if let Some(b_acc) = mk_brush(rt, pal.accent) {
        rt.FillRoundedRectangle(&filled, &b_acc);
    }
    // Crisp circular thumb
    if let Some(b_sh) = mk_brush(rt, [0.0, 0.0, 0.0, 0.16]) {
        rt.FillEllipse(
            &D2D1_ELLIPSE { point: D2D_POINT_2F { x: knob_x, y: cy + 1.0 }, radiusX: 7.5, radiusY: 7.5 },
            &b_sh,
        );
    }
    let thumb = D2D1_ELLIPSE { point: D2D_POINT_2F { x: knob_x, y: cy }, radiusX: 6.5, radiusY: 6.5 };
    if let Some(b_w) = mk_brush(rt, [1.0, 1.0, 1.0, 1.0]) {
        rt.FillEllipse(&thumb, &b_w);
    }
    if let Some(b_acc) = mk_brush(rt, pal.accent) {
        rt.DrawEllipse(&thumb, &b_acc, 2.0, None);
    }
}

const INTERVAL_PRESETS: [u32; 4] = [500, 1_000, 2_000, 5_000];
const CYCLE_PRESETS_H: [i64; 4] = [1, 6, 24, 168];
const CHART_WIN_PRESETS_S: [u32; 5] = [30, 60, 300, 900, 3_600];
const STICKER_SIZE_PRESETS: [f32; 3] = [30.0, 44.0, 64.0];

fn adapter_choices(adapters: &[AdapterInfo]) -> Vec<(i32, String)> {
    let mut out = vec![(0, "自动（活动物理网卡）".to_string())];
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

unsafe fn draw_dropdown_box(
    rt: &ID2D1HwndRenderTarget,
    d2d: &DetailD2d,
    r: BoxD,
    text: &str,
    open: bool,
    dark: bool,
    pal: &ThemePalette,
) {
    if let Some(b_bg) = mk_brush(rt, field_rgba(dark)) {
        draw_box_brush(rt, r, UiRadius::CONTROL, &b_bg);
    }
    if let Some(b_bd) = mk_brush(rt, if open { pal.accent } else { input_border(dark) }) {
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL },
            &b_bd,
            1.0,
            None,
        );
    }
    if let Some(b_txt) = mk_brush(rt, pal.ink_primary) {
        draw_str(rt, &d2d.font_small, text, D2D_RECT_F { left: r.l + 8.0, top: r.t, right: r.r - 18.0, bottom: r.b }, &b_txt, 0);
        draw_str(rt, &d2d.font_small, if open { "▴" } else { "▾" }, D2D_RECT_F { left: r.r - 18.0, top: r.t, right: r.r - 4.0, bottom: r.b }, &b_txt, 2);
    }
}

fn dropdown_anchor(layout: &DetailLayout, kind: DropKind) -> BoxD {
    let fallback = b(94.0, 180.0, 300.0, 204.0);
    match kind {
        DropKind::Adapter => layout.adapter.unwrap_or(fallback),
        DropKind::ChartWindow => layout.chart_win.unwrap_or(fallback),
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
    if let Some(b_sh) = mk_brush(rt, [0.0, 0.0, 0.0, 0.24]) {
        rt.FillRoundedRectangle(&shadow, &b_sh);
    }
    if let Some(b_bg) = mk_brush(rt, if st.dark { [0.10, 0.11, 0.13, 1.0] } else { [0.995, 0.998, 1.0, 1.0] }) {
        draw_box_brush(rt, panel, UiRadius::CONTROL, &b_bg);
    }
    if let Some(b_bd) = mk_brush(rt, pal.hairline) {
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect: panel.d2d(), radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL },
            &b_bd,
            1.0,
            None,
        );
    }
    let visible_rows = labels.len().min(7);
    let max_s = max_dropdown_scroll(labels.len());
    let scroll = st.dropdown_scroll.min(max_s);
    for row in 0..visible_rows {
        let idx = scroll + row;
        let Some(label) = labels.get(idx) else { break };
        let item = b(
            panel.l + 3.0,
            panel.t + 3.0 + row as f32 * DROPDOWN_ROW_H,
            panel.r - 3.0,
            panel.t + 3.0 + (row + 1) as f32 * DROPDOWN_ROW_H,
        );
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

unsafe fn paint_dropdown_overlay(
    rt: &ID2D1HwndRenderTarget,
    d2d: &DetailD2d,
    st: &DetailState,
    l: &DetailLayout,
    pal: &ThemePalette,
) {
    if let Some(k) = st.open_dropdown {
        let labels = current_dropdown_labels(st);
        let sel = current_dropdown_selected(st);
        paint_dropdown_menu(rt, d2d, st, dropdown_anchor(l, k), &labels, sel, pal);
    }
}

unsafe fn paint_stage_dots(rt: &ID2D1HwndRenderTarget, stage: BoxD, dark: bool) {
    let dot_rgba = if dark { [1.0, 1.0, 1.0, 0.08] } else { [0.059, 0.090, 0.165, 0.08] };
    let Some(b_dot) = mk_brush(rt, dot_rgba) else { return };
    let step = 16.0;
    let mut y = stage.t + 12.0;
    while y <= stage.b - 10.0 {
        let mut x = stage.l + 12.0;
        while x <= stage.r - 10.0 {
            rt.FillEllipse(
                &D2D1_ELLIPSE { point: D2D_POINT_2F { x, y }, radiusX: 0.85, radiusY: 0.85 },
                &b_dot,
            );
            x += step;
        }
        y += step;
    }
}

unsafe fn paint_detail(st: &DetailState) {
    let Some(ref d2d) = st.d2d else { return };
    let rt = &d2d.rt;
    let pal = if st.dark { ThemePalette::DARK } else { ThemePalette::LIGHT };
    let dark = st.dark;
    let hwnd = st.hwnd;
    let content_w = detail_content_w_dip(hwnd);
    let content_h = detail_content_h_dip(hwnd);
    let l = detail_layout_w(&st.draft, st.subtab, content_w, content_h);
    let live_draft = draft_with_inputs(hwnd, &st.draft);
    let left = 18.0f32;
    let right = left_col_right(content_w);

    let rt_generic: windows::Win32::Graphics::Direct2D::ID2D1RenderTarget = rt.clone().into();
    d2d.typo.apply_render_target_tuning(&rt_generic, dark);
    rt.BeginDraw();
    rt.Clear(Some(&solid(pal.island_bg)));

    let (Some(b_ink1), Some(b_ink2), Some(b_ink3), Some(b_acc)) = (
        mk_brush(rt, pal.ink_primary),
        mk_brush(rt, pal.ink_secondary),
        mk_brush(rt, pal.ink_muted),
        mk_brush(rt, pal.accent),
    ) else {
        let _ = rt.EndDraw(None, None);
        return;
    };

    // ── Minimal Header: ‹ 返回 · Card Name · [ 内容 | 外观 ] ──────────────────
    draw_button(rt, d2d, l.back, "‹ 返回", false, true, &pal);
    let heading = match st.target {
        DetailTarget::FixedNetwork => "实时网络卡",
        DetailTarget::NewCard(kind) => kind.label(),
        DetailTarget::UserCard(_) => st.draft.kind.label(),
    };
    draw_str(
        rt,
        &d2d.font_bold,
        heading,
        D2D_RECT_F { left: l.back.r + 6.0, top: 9.0, right: l.subtab_seg.l - 10.0, bottom: 35.0 },
        &b_ink1,
        0,
    );
    draw_segmented(
        rt,
        d2d,
        l.subtab_seg,
        &["内容", "外观"],
        if st.subtab == DetailSubTab::Style { 1 } else { 0 },
        dark,
        &pal,
    );
    if let Some(b_h) = mk_brush(rt, pal.hairline) {
        rt.DrawLine(
            D2D_POINT_2F { x: 16.0, y: 44.0 },
            D2D_POINT_2F { x: content_w - 18.0, y: 44.0 },
            &b_h,
            1.0,
            None,
        );
    }

    // ── Left Column: Progressive Disclosure Form ──────────────────────────────
    let b_div = mk_brush(rt, pal.hairline);
    match st.subtab {
        DetailSubTab::Content => match st.draft.kind {
            WidgetKind::Text => {
                draw_str(rt, &d2d.font_small, "标题", D2D_RECT_F { left, top: 57.0, right, bottom: 73.0 }, &b_ink2, 0);
                if let Some(tr) = l.title {
                    draw_input_bg(rt, tr, st.focused == Some(ID_TITLE), dark, pal.accent);
                }
                draw_str(rt, &d2d.font_small, "文字内容", D2D_RECT_F { left, top: 115.0, right, bottom: 131.0 }, &b_ink2, 0);
                if let Some(br) = l.body {
                    draw_input_bg(rt, br, st.focused == Some(ID_BODY), dark, pal.accent);
                }
                draw_theme_dots(rt, d2d, st, &l, &pal);

                if let Some(sy) = l.sticker_header_y {
                    draw_str(rt, &d2d.font_small, "装饰贴纸", D2D_RECT_F { left, top: sy, right: left + 64.0, bottom: sy + 16.0 }, &b_ink2, 0);
                    if st.draft.elements.is_empty() {
                        draw_str(rt, &d2d.font_small, "点击添加 · 桌面可拖", D2D_RECT_F { left: left + 66.0, top: sy, right, bottom: sy + 16.0 }, &b_ink3, 1);
                    } else {
                        if let Some(sp) = l.size_preset {
                            let eff = st.selected_sticker.or_else(|| st.draft.elements.len().checked_sub(1));
                            let cur_sz = eff.and_then(|i| st.draft.elements.get(i)).map(|e| e.size).unwrap_or(44.0);
                            draw_segmented(rt, d2d, sp, &["小", "中", "大"], closest_size_index(cur_sz), dark, &pal);
                        }
                        if let Some(ds) = l.delete_sticker {
                            if let Some(b_dan) = mk_brush(rt, pal.status_danger) {
                                draw_str(rt, &d2d.font_small, "移除", ds.d2d(), &b_dan, 1);
                            }
                        }
                    }
                    let tile_bg = if dark { [1.0, 1.0, 1.0, 0.045] } else { [0.972, 0.978, 0.988, 1.0] };
                    for (i, slot) in l.sticker_tiles.iter().enumerate() {
                        let Some(tr) = *slot else { continue };
                        if let Some(b_bg) = mk_brush(rt, tile_bg) {
                            draw_box_brush(rt, tr, UiRadius::ITEM, &b_bg);
                        }
                        if let Some(ref b_h) = b_div {
                            rt.DrawRoundedRectangle(
                                &D2D1_ROUNDED_RECT { rect: tr.d2d(), radiusX: UiRadius::ITEM, radiusY: UiRadius::ITEM },
                                b_h,
                                1.0,
                                None,
                            );
                        }
                        if let Some(&art) = ElementArt::ALL.get(i) {
                            draw_element_art(
                                &rt_generic,
                                art,
                                tr.l + tr.w() * 0.5,
                                tr.t + tr.h() * 0.5,
                                tr.w().min(tr.h()) * 0.66,
                            );
                        }
                    }
                }
            }
            WidgetKind::StickyNote => {
                draw_str(rt, &d2d.font_small, "便签标题", D2D_RECT_F { left, top: 57.0, right, bottom: 73.0 }, &b_ink2, 0);
                if let Some(tr) = l.title {
                    draw_input_bg(rt, tr, st.focused == Some(ID_TITLE), dark, pal.accent);
                }
                draw_str(rt, &d2d.font_small, "便签内容", D2D_RECT_F { left, top: 115.0, right: left + 70.0, bottom: 131.0 }, &b_ink2, 0);
                draw_str(rt, &d2d.font_small, "- [ ] 可在桌面直接勾选", D2D_RECT_F { left: left + 70.0, top: 115.0, right, bottom: 131.0 }, &b_ink3, 1);
                if let Some(br) = l.body {
                    draw_input_bg(rt, br, st.focused == Some(ID_BODY), dark, pal.accent);
                }
                draw_theme_dots(rt, d2d, st, &l, &pal);
            }
            WidgetKind::Weather => {
                draw_str(rt, &d2d.font_small, "城市", D2D_RECT_F { left, top: 57.0, right, bottom: 73.0 }, &b_ink2, 0);
                if let Some(cr) = l.weather_city {
                    draw_input_bg(rt, cr, st.focused == Some(ID_CITY), dark, pal.accent);
                }
                if let Some(wr) = l.weather_refresh {
                    draw_button(rt, d2d, wr, "刷新", false, false, &pal);
                }
                draw_str(rt, &d2d.font_small, "留空自动 IP 定位（如 上海 / Beijing）", D2D_RECT_F { left, top: 110.0, right, bottom: 126.0 }, &b_ink3, 0);
                if let Some(wu) = l.weather_unit {
                    draw_str(rt, &d2d.font_small, "温度单位", D2D_RECT_F { left, top: wu.t, right: wu.l - 8.0, bottom: wu.b }, &b_ink2, 0);
                    draw_segmented(rt, d2d, wu, &["摄氏 °C", "华氏 °F"], if st.draft.weather_fahrenheit { 1 } else { 0 }, dark, &pal);
                }
                if let Some(card) = l.weather_group_card {
                    draw_section_card(rt, card, dark, &pal);
                }
                if let Some(wd) = l.weather_details {
                    draw_str(rt, &d2d.font_body, "体感温度 / 湿度 / 风速", D2D_RECT_F { left: wd.l, top: wd.t, right: wd.r - 40.0, bottom: wd.b }, &b_ink1, 0);
                    draw_toggle(rt, wd, st.draft.show_weather_details, &pal);
                    if let Some(ref b_h) = b_div {
                        rt.DrawLine(D2D_POINT_2F { x: wd.l, y: wd.b }, D2D_POINT_2F { x: wd.r, y: wd.b }, b_h, 1.0, None);
                    }
                }
                if let Some(wf) = l.weather_forecast {
                    draw_str(rt, &d2d.font_body, "未来 3 日温度预报", D2D_RECT_F { left: wf.l, top: wf.t, right: wf.r - 40.0, bottom: wf.b }, &b_ink1, 0);
                    draw_toggle(rt, wf, st.draft.show_weather_forecast, &pal);
                }
                draw_theme_dots(rt, d2d, st, &l, &pal);
            }
            WidgetKind::SystemMonitor => {
                draw_str(rt, &d2d.font_small, "标题", D2D_RECT_F { left, top: 57.0, right, bottom: 73.0 }, &b_ink2, 0);
                if let Some(tr) = l.title {
                    draw_input_bg(rt, tr, st.focused == Some(ID_TITLE), dark, pal.accent);
                }
                if let Some(card) = l.sys_group_card {
                    draw_section_card(rt, card, dark, &pal);
                }
                let names = ["CPU 实时负载", "内存占用与容量", "系统盘 C: 空间", "CPU / 内存实时曲线", "系统运行时长"];
                let vals = [
                    st.draft.show_cpu,
                    st.draft.show_mem,
                    st.draft.show_disk,
                    st.draft.show_sys_chart,
                    st.draft.show_uptime,
                ];
                for i in 0..5 {
                    if let Some(r) = l.sys_switches[i] {
                        draw_str(rt, &d2d.font_body, names[i], D2D_RECT_F { left: r.l, top: r.t, right: r.r - 40.0, bottom: r.b }, &b_ink1, 0);
                        draw_toggle(rt, r, vals[i], &pal);
                        if i < 4 {
                            if let Some(ref b_h) = b_div {
                                rt.DrawLine(D2D_POINT_2F { x: r.l, y: r.b }, D2D_POINT_2F { x: r.r, y: r.b }, b_h, 1.0, None);
                            }
                        }
                    }
                }
                draw_theme_dots(rt, d2d, st, &l, &pal);
            }
            WidgetKind::Calendar => {
                draw_str(rt, &d2d.font_small, "卡片名称", D2D_RECT_F { left, top: 57.0, right, bottom: 73.0 }, &b_ink2, 0);
                if let Some(tr) = l.title {
                    draw_input_bg(rt, tr, st.focused == Some(ID_TITLE), dark, pal.accent);
                }
                draw_str(
                    rt,
                    &d2d.font_small,
                    "点击日期查看当日剪贴板上下文，点击 + 打日标记，双击直达灵动岛时间轴。",
                    D2D_RECT_F { left, top: 118.0, right, bottom: 158.0 },
                    &b_ink3,
                    0,
                );
                draw_theme_dots(rt, d2d, st, &l, &pal);
            }
            WidgetKind::Network => {
                draw_str(rt, &d2d.font_small, "显示模块（点击开关）", D2D_RECT_F { left, top: 57.0, right, bottom: 73.0 }, &b_ink2, 0);
                let names = ["下载速率", "上传速率", "速率曲线", "流量统计", "本机 IP", "MAC", "网关", "延迟", "丢包率"];
                let vals = [
                    st.draft.show_down_speed, st.draft.show_up_speed, st.draft.show_chart,
                    st.draft.show_traffic, st.draft.show_local_ip, st.draft.show_mac_address,
                    st.draft.show_gateway, st.draft.show_latency, st.draft.show_packet_loss,
                ];
                for i in 0..9 {
                    if let Some(r) = l.elem_chips[i] {
                        draw_chip(rt, d2d, r, names[i], vals[i], dark, &pal);
                    }
                }
                if let Some(card) = l.net_group_card {
                    draw_section_card(rt, card, dark, &pal);
                }
                let lbl_l = left + 12.0;
                let lbl_r = left + 74.0;
                if let Some(ad) = l.adapter {
                    draw_str(rt, &d2d.font_small, "监测网卡", D2D_RECT_F { left: lbl_l, top: ad.t, right: lbl_r, bottom: ad.b }, &b_ink2, 0);
                    let ad_label = adapter_choices(&st.adapters)
                        .into_iter()
                        .find(|(idx, _)| *idx == st.draft.net_if_index)
                        .map(|(_, s)| s)
                        .unwrap_or_else(|| format!("网卡 #{}", st.draft.net_if_index));
                    draw_dropdown_box(rt, d2d, ad, &ad_label, st.open_dropdown == Some(DropKind::Adapter), dark, &pal);
                }
                if let Some(iv) = l.interval {
                    draw_str(rt, &d2d.font_small, "刷新频率", D2D_RECT_F { left: lbl_l, top: iv.t, right: lbl_r, bottom: iv.b }, &b_ink2, 0);
                    let sel = INTERVAL_PRESETS.iter().position(|&v| v == st.draft.refresh_interval_ms).unwrap_or(1);
                    draw_segmented(rt, d2d, iv, &["0.5s", "1s", "2s", "5s"], sel, dark, &pal);
                }
                if let Some(un) = l.unit {
                    draw_str(rt, &d2d.font_small, "速率单位", D2D_RECT_F { left: lbl_l, top: un.t, right: lbl_r, bottom: un.b }, &b_ink2, 0);
                    let ui = if st.draft.speed_unit == SpeedUnit::Bits { 1 } else { 0 };
                    draw_segmented(rt, d2d, un, &["B/s", "Mbps"], ui, dark, &pal);
                }
                if let Some(cw) = l.chart_win {
                    draw_str(rt, &d2d.font_small, "时间轴", D2D_RECT_F { left: lbl_l, top: cw.t, right: lbl_r, bottom: cw.b }, &b_ink2, 0);
                    draw_dropdown_box(rt, d2d, cw, &chart_window_label(st.draft.chart_window_secs), st.open_dropdown == Some(DropKind::ChartWindow), dark, &pal);
                }
                if let Some(ld) = l.latency_display {
                    draw_str(rt, &d2d.font_small, "延迟展示", D2D_RECT_F { left: lbl_l, top: ld.t, right: lbl_r, bottom: ld.b }, &b_ink2, 0);
                    let sel = if st.draft.latency_display == LatencyDisplay::Curve { 1 } else { 0 };
                    draw_segmented(rt, d2d, ld, &["实时", "曲线"], sel, dark, &pal);
                }
                if let Some(ld) = l.loss_display {
                    draw_str(rt, &d2d.font_small, "丢包展示", D2D_RECT_F { left: lbl_l, top: ld.t, right: lbl_r, bottom: ld.b }, &b_ink2, 0);
                    let sel = if st.draft.loss_display == LossDisplay::Blocks { 1 } else { 0 };
                    draw_segmented(rt, d2d, ld, &["实时", "状态块"], sel, dark, &pal);
                }
                if let Some(tm) = l.traffic_mode {
                    draw_str(rt, &d2d.font_small, "流量模式", D2D_RECT_F { left: lbl_l, top: tm.t, right: lbl_r, bottom: tm.b }, &b_ink2, 0);
                    draw_segmented(rt, d2d, tm, &["周期清零", "一直累计"], if st.draft.traffic_mode == TrafficMode::Cycle { 0 } else { 1 }, dark, &pal);
                }
                if let Some(ch) = l.cycle_hours {
                    draw_str(rt, &d2d.font_small, "清零周期", D2D_RECT_F { left: lbl_l, top: ch.t, right: lbl_r, bottom: ch.b }, &b_ink2, 0);
                    let sel = CYCLE_PRESETS_H.iter().position(|&h| h == st.draft.cycle_hours).unwrap_or(2);
                    draw_segmented(rt, d2d, ch, &["1h", "6h", "1天", "7天"], sel, dark, &pal);
                    if let Some(rn) = l.reset_now {
                        draw_button(rt, d2d, rn, "重置", false, false, &pal);
                    }
                } else if let Some(rn) = l.reset_now {
                    draw_str(rt, &d2d.font_small, "流量小计", D2D_RECT_F { left: lbl_l, top: rn.t, right: lbl_r, bottom: rn.b }, &b_ink2, 0);
                    draw_button(rt, d2d, rn, "立即重新小计", false, false, &pal);
                }
                draw_theme_dots(rt, d2d, st, &l, &pal);
            }
        },
        DetailSubTab::Style => {
            // Group 1: Display, click-through & window layer
            if let Some(card) = l.style_display_card {
                draw_section_card(rt, card, dark, &pal);
            }
            if let Some(vr) = l.vis_switch {
                draw_str(rt, &d2d.font_body, "在桌面显示此卡", D2D_RECT_F { left: vr.l, top: vr.t, right: vr.r - 40.0, bottom: vr.b }, &b_ink1, 0);
                draw_toggle(rt, vr, st.draft.visible, &pal);
                if let Some(ref b_h) = b_div {
                    rt.DrawLine(D2D_POINT_2F { x: vr.l, y: vr.b }, D2D_POINT_2F { x: vr.r, y: vr.b }, b_h, 1.0, None);
                }
            }
            if let Some(tr) = l.through_switch {
                draw_str(rt, &d2d.font_body, "鼠标穿透", D2D_RECT_F { left: tr.l, top: tr.t + 6.0, right: tr.r - 40.0, bottom: tr.t + 24.0 }, &b_ink1, 0);
                draw_str(rt, &d2d.font_small, "点击卡片区域直接穿透到底层窗口", D2D_RECT_F { left: tr.l, top: tr.t + 24.0, right: tr.r - 40.0, bottom: tr.b - 4.0 }, &b_ink3, 0);
                draw_toggle(rt, tr, st.draft.click_through, &pal);
                if let Some(ref b_h) = b_div {
                    rt.DrawLine(D2D_POINT_2F { x: tr.l, y: tr.b }, D2D_POINT_2F { x: tr.r, y: tr.b }, b_h, 1.0, None);
                }
            }
            if let Some(lr) = l.layer {
                draw_str(rt, &d2d.font_body, "窗口层级", D2D_RECT_F { left: left + 12.0, top: lr.t, right: lr.l - 8.0, bottom: lr.b }, &b_ink1, 0);
                draw_segmented(
                    rt,
                    d2d,
                    lr,
                    &["桌面层", "置顶"],
                    if st.draft.layer == WidgetLayer::TopMost { 1 } else { 0 },
                    dark,
                    &pal,
                );
            }

            // Group 2: Opacity slider + Radius / FontSize + Width / Height
            if let Some(card) = l.style_metrics_card {
                draw_section_card(rt, card, dark, &pal);
                if let Some(sl) = l.opacity_slider {
                    draw_str(rt, &d2d.font_small, "背景不透明度", D2D_RECT_F { left: sl.l, top: card.t + 8.0, right: sl.r - 48.0, bottom: card.t + 24.0 }, &b_ink2, 0);
                    let pct = format!("{:.0}%", st.draft.opacity * 100.0);
                    draw_str(rt, &d2d.font_seg, &pct, D2D_RECT_F { left: sl.r - 48.0, top: card.t + 8.0, right: sl.r, bottom: card.t + 24.0 }, &b_acc, 1);
                    draw_opacity_slider(rt, sl, st.draft.opacity, &pal);
                }
                if let Some(rr) = l.radius {
                    draw_str(rt, &d2d.font_small, "圆角 (px)", D2D_RECT_F { left: rr.l, top: rr.t - 18.0, right: rr.r, bottom: rr.t - 2.0 }, &b_ink2, 0);
                    draw_input_bg(rt, rr, st.focused == Some(ID_RADIUS), dark, pal.accent);
                }
                if let Some(bs) = l.body_size {
                    draw_str(rt, &d2d.font_small, "正文字号", D2D_RECT_F { left: bs.l, top: bs.t - 18.0, right: bs.r, bottom: bs.t - 2.0 }, &b_ink2, 0);
                    draw_input_bg(rt, bs, st.focused == Some(ID_BODY_SIZE), dark, pal.accent);
                }
                if let Some(wr) = l.width {
                    draw_str(rt, &d2d.font_small, "宽 (px)", D2D_RECT_F { left: wr.l, top: wr.t - 18.0, right: wr.r, bottom: wr.t - 2.0 }, &b_ink2, 0);
                    draw_input_bg(rt, wr, st.focused == Some(ID_WIDTH), dark, pal.accent);
                }
                if let Some(hr) = l.height {
                    draw_str(rt, &d2d.font_small, "高 (px)", D2D_RECT_F { left: hr.l, top: hr.t - 18.0, right: hr.r, bottom: hr.t - 2.0 }, &b_ink2, 0);
                    draw_input_bg(rt, hr, st.focused == Some(ID_HEIGHT), dark, pal.accent);
                }
            }

            // Group 3: 4 clean circular color-picker tiles
            if let Some(first_sw) = l.swatches[0] {
                draw_str(rt, &d2d.font_small, "自定义配色（点击圆点取色）", D2D_RECT_F { left, top: first_sw.t - 22.0, right, bottom: first_sw.t - 5.0 }, &b_ink2, 0);
            }
            let color_labels = ["背景", "标题", "文字", "强调"];
            let color_hexes = [
                &st.draft.bg_color,
                &st.draft.title_color,
                &st.draft.text_color,
                &st.draft.accent_color,
            ];
            let b_dot_bd = mk_brush(rt, [0.50, 0.50, 0.50, 0.34]);
            for i in 0..4 {
                let Some(sr) = l.swatches[i] else { continue };
                draw_section_card(rt, sr, dark, &pal);
                let cx = (sr.l + sr.r) * 0.5;
                let cy = sr.t + 22.0;
                let rgb = parse_hex_color(color_hexes[i]).unwrap_or(field_rgb(dark));
                let el = D2D1_ELLIPSE { point: D2D_POINT_2F { x: cx, y: cy }, radiusX: 11.5, radiusY: 11.5 };
                if let Some(b_c) = mk_brush(rt, [rgb[0], rgb[1], rgb[2], 1.0]) {
                    rt.FillEllipse(&el, &b_c);
                }
                if let Some(ref b_bd) = b_dot_bd {
                    rt.DrawEllipse(&el, b_bd, 1.0, None);
                }
                draw_str(rt, &d2d.font_small, color_labels[i], D2D_RECT_F { left: sr.l, top: sr.t + 36.0, right: sr.r, bottom: sr.b - 3.0 }, &b_ink2, 2);
            }

            // Optional title input for Network / Weather cards
            if let Some(tr) = l.title {
                draw_str(rt, &d2d.font_small, "卡片标题", D2D_RECT_F { left, top: tr.t - 18.0, right, bottom: tr.t - 2.0 }, &b_ink2, 0);
                draw_input_bg(rt, tr, st.focused == Some(ID_TITLE), dark, pal.accent);
            }
        }
    }

    // ── Right Column: Serene Full-Height Live Preview Canvas ─────────────────
    let stage = l.stage;
    let stage_bg = if dark { [0.082, 0.094, 0.122, 1.0] } else { [0.945, 0.957, 0.976, 1.0] };
    if let Some(b_stage) = mk_brush(rt, stage_bg) {
        draw_box_brush(rt, stage, UiRadius::CARD, &b_stage);
    }
    paint_stage_dots(rt, stage, dark);
    if let Some(ref b_h) = b_div {
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect: stage.d2d(), radiusX: UiRadius::CARD, radiusY: UiRadius::CARD },
            b_h,
            1.0,
            None,
        );
    }
    draw_str(
        rt,
        &d2d.font_small,
        "实时预览",
        D2D_RECT_F { left: stage.l + 12.0, top: stage.t + 8.0, right: stage.l + 84.0, bottom: stage.t + 24.0 },
        &b_ink3,
        0,
    );
    paint_preview_card(rt, d2d, st, stage);

    // Quiet single-line meta + action link(s) below stage
    let layer_str = if live_draft.layer == WidgetLayer::TopMost { "置顶" } else { "桌面层" };
    let meta = format!("{}×{} · {:.0}% · {}", live_draft.width, live_draft.height, live_draft.opacity * 100.0, layer_str);
    let meta_r = l.reco_size.map(|r| r.l - 4.0).unwrap_or(l.reset_pos.l - 4.0);
    draw_str(
        rt,
        &d2d.font_small,
        &meta,
        D2D_RECT_F { left: stage.l + 2.0, top: l.reset_pos.t, right: meta_r, bottom: l.reset_pos.b },
        &b_ink3,
        0,
    );
    if let Some(rr) = l.reco_size {
        draw_str(rt, &d2d.font_small, "推荐尺寸", rr.d2d(), &b_ink2, 1);
    }
    draw_str(rt, &d2d.font_small, "居中到桌面", l.reset_pos.d2d(), &b_acc, 1);

    // ── Quiet Bottom Footer ───────────────────────────────────────────────────
    let footer_y = 564.0 + footer_dy(content_h);
    if let Some(ref b_h) = b_div {
        rt.DrawLine(
            D2D_POINT_2F { x: 16.0, y: footer_y },
            D2D_POINT_2F { x: content_w - 18.0, y: footer_y },
            b_h,
            1.0,
            None,
        );
    }
    draw_button(rt, d2d, l.cancel, "取消", false, true, &pal);
    draw_button(rt, d2d, l.save, "保存", true, false, &pal);

    paint_dropdown_overlay(rt, d2d, st, &l, &pal);
    let _ = rt.EndDraw(None, None);
}

/// Number of enabled top-level display groups (used for compact status summaries & tests).
#[allow(dead_code)]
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

#[allow(dead_code)]
pub fn network_summary_lines(cfg: &DesktopWidgetConfig) -> String {
    let mut lines: Vec<String> = Vec::new();
    if cfg.show_down_speed || cfg.show_up_speed {
        let mut which: Vec<&str> = Vec::new();
        if cfg.show_down_speed { which.push("下载"); }
        if cfg.show_up_speed { which.push("上传"); }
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
        if cfg.show_local_ip { which.push("IP"); }
        if cfg.show_mac_address { which.push("MAC"); }
        if cfg.show_gateway { which.push("网关"); }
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
    lines.join("\r\n")
}

/// Pure transform `(scale, tx, ty)` mapping card-local DIPs into the preview stage.
pub fn preview_transform(stage: BoxD, card_w: f32, card_h: f32) -> (f32, f32, f32) {
    let cw = card_w.max(1.0);
    let ch = card_h.max(1.0);
    let scale = ((stage.w() - 28.0) / cw).min((stage.h() - 48.0) / ch).min(1.0);
    let tx = stage.l + (stage.w() - cw * scale) * 0.5;
    let ty = stage.t + 10.0 + (stage.h() - 10.0 - ch * scale) * 0.5;
    (scale, tx, ty)
}

/// Hit test a sticker inside the live preview stage at detail-local `(x, y)`.
pub fn preview_sticker_hit(
    cfg: &DesktopWidgetConfig,
    x: f32,
    y: f32,
    content_w: f32,
    content_h: f32,
) -> Option<usize> {
    if cfg.kind != WidgetKind::Text || cfg.elements.is_empty() {
        return None;
    }
    let stage = preview_stage_box_wh(content_w, content_h);
    let (s, tx, ty) = preview_transform(stage, cfg.width as f32, cfg.height as f32);
    let lx = (x - tx) / s;
    let ly = (y - ty) / s;
    clipisland_core::widgets::element_hit_index(cfg, lx, ly)
}

unsafe fn paint_preview_card(
    rt: &ID2D1HwndRenderTarget,
    d2d: &DetailD2d,
    st: &DetailState,
    stage: BoxD,
) {
    let cfg = draft_with_inputs(st.hwnd, &st.draft);
    let (scale, tx, ty) = preview_transform(stage, cfg.width as f32, cfg.height as f32);
    let sw = cfg.width as f32 * scale;
    let sh = cfg.height as f32 * scale;

    // Soft layered drop shadow for floating studio look
    if let Some(b_shadow) = mk_brush(rt, [0.05, 0.08, 0.16, 0.14]) {
        let srect = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F { left: tx, top: ty + 8.0, right: tx + sw, bottom: ty + sh + 8.0 },
            radiusX: cfg.corner_radius as f32 * scale,
            radiusY: cfg.corner_radius as f32 * scale,
        };
        rt.FillRoundedRectangle(&srect, &b_shadow);
    }
    if let Some(b_shadow2) = mk_brush(rt, [0.05, 0.08, 0.16, 0.10]) {
        let srect = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F { left: tx, top: ty + 2.0, right: tx + sw, bottom: ty + sh + 2.0 },
            radiusX: cfg.corner_radius as f32 * scale,
            radiusY: cfg.corner_radius as f32 * scale,
        };
        rt.FillRoundedRectangle(&srect, &b_shadow2);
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
    SetSubTab(DetailSubTab),
    Save,
    Cancel,
    ToggleVisible,
    ToggleThrough,
    Swatch(usize),
    SetLayer(usize),
    SetOpacity(f32),
    ApplyThemePreset(usize),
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
        .min_by(|(_, a), (_, b)| {
            ((**a - size).abs())
                .partial_cmp(&((**b - size).abs()))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(i, _)| i)
        .unwrap_or(1)
}

pub fn classify_click(
    st_cfg: &DesktopWidgetConfig,
    subtab: DetailSubTab,
    open_dropdown: Option<DropKind>,
    x: f32,
    y: f32,
    content_w: f32,
    content_h: f32,
) -> DetailClick {
    let l = detail_layout_w(st_cfg, subtab, content_w, content_h);
    if open_dropdown.is_some() {
        return DetailClick::CloseDropdown;
    }
    if l.back.contains(x, y) {
        return DetailClick::Back;
    }
    if let Some(i) = seg_index(l.subtab_seg, 2, x, y) {
        return DetailClick::SetSubTab(if i == 0 { DetailSubTab::Content } else { DetailSubTab::Style });
    }
    if l.save.contains(x, y) {
        return DetailClick::Save;
    }
    if l.cancel.contains(x, y) {
        return DetailClick::Cancel;
    }
    if l.reset_pos.contains(x, y) {
        return DetailClick::ResetPos;
    }
    if l.reco_size.map(|r| r.contains(x, y)).unwrap_or(false) {
        return DetailClick::RecoSize;
    }

    match subtab {
        DetailSubTab::Content => {
            if l.custom_color_link.map(|r| r.contains(x, y)).unwrap_or(false) {
                return DetailClick::SetSubTab(DetailSubTab::Style);
            }
            for (i, slot) in l.theme_dots.iter().enumerate() {
                if slot.map(|r| r.contains(x, y)).unwrap_or(false) {
                    return DetailClick::ApplyThemePreset(i);
                }
            }
            match st_cfg.kind {
                WidgetKind::Text => {
                    for (i, slot) in l.sticker_tiles.iter().enumerate() {
                        if slot.map(|r| r.contains(x, y)).unwrap_or(false) {
                            return DetailClick::AddSticker(i);
                        }
                    }
                    if let Some(sp) = l.size_preset {
                        if let Some(i) = seg_index(sp, 3, x, y) {
                            return DetailClick::SetStickerSize(i);
                        }
                    }
                    if l.delete_sticker.map(|r| r.contains(x, y)).unwrap_or(false) {
                        return DetailClick::DeleteSticker;
                    }
                    DetailClick::None
                }
                WidgetKind::StickyNote | WidgetKind::Calendar => DetailClick::None,
                WidgetKind::Weather => {
                    if l.weather_refresh.map(|r| r.contains(x, y)).unwrap_or(false) {
                        return DetailClick::RefreshWeatherNow;
                    }
                    if let Some(wu) = l.weather_unit {
                        if let Some(i) = seg_index(wu, 2, x, y) {
                            return DetailClick::SetWeatherUnit(i);
                        }
                    }
                    if l.weather_details.map(|r| r.contains(x, y)).unwrap_or(false) {
                        return DetailClick::ToggleWeatherDetails;
                    }
                    if l.weather_forecast.map(|r| r.contains(x, y)).unwrap_or(false) {
                        return DetailClick::ToggleWeatherForecast;
                    }
                    DetailClick::None
                }
                WidgetKind::SystemMonitor => {
                    for (i, slot) in l.sys_switches.iter().enumerate() {
                        if slot.map(|r| r.contains(x, y)).unwrap_or(false) {
                            return DetailClick::ToggleSysElem(i);
                        }
                    }
                    DetailClick::None
                }
                WidgetKind::Network => {
                    for (i, slot) in l.elem_chips.iter().enumerate() {
                        if slot.map(|r| r.contains(x, y)).unwrap_or(false) {
                            return DetailClick::ToggleElem(i);
                        }
                    }
                    if l.adapter.map(|r| r.contains(x, y)).unwrap_or(false) {
                        return DetailClick::ToggleDropdown(DropKind::Adapter);
                    }
                    if let Some(iv) = l.interval {
                        if let Some(i) = seg_index(iv, 4, x, y) {
                            return DetailClick::SetInterval(i);
                        }
                    }
                    if let Some(un) = l.unit {
                        if let Some(i) = seg_index(un, 2, x, y) {
                            return DetailClick::SetUnit(i);
                        }
                    }
                    if l.chart_win.map(|r| r.contains(x, y)).unwrap_or(false) {
                        return DetailClick::ToggleDropdown(DropKind::ChartWindow);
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
                    if let Some(tm) = l.traffic_mode {
                        if let Some(i) = seg_index(tm, 2, x, y) {
                            return DetailClick::SetTrafficMode(i);
                        }
                    }
                    if let Some(ch) = l.cycle_hours {
                        if let Some(i) = seg_index(ch, 4, x, y) {
                            return DetailClick::SetCycleHours(i);
                        }
                    }
                    if l.reset_now.map(|r| r.contains(x, y)).unwrap_or(false) {
                        return DetailClick::ResetTrafficNow;
                    }
                    DetailClick::None
                }
            }
        }
        DetailSubTab::Style => {
            if l.vis_switch.map(|r| r.contains(x, y)).unwrap_or(false) {
                return DetailClick::ToggleVisible;
            }
            if l.through_switch.map(|r| r.contains(x, y)).unwrap_or(false) {
                return DetailClick::ToggleThrough;
            }
            if let Some(lr) = l.layer {
                if let Some(i) = seg_index(lr, 2, x, y) {
                    return DetailClick::SetLayer(i);
                }
            }
            if let Some(sl) = l.opacity_slider {
                let hit = b(sl.l - 6.0, sl.t - 4.0, sl.r + 6.0, sl.b + 4.0);
                if hit.contains(x, y) {
                    return DetailClick::SetOpacity(opacity_from_slider_x(sl, x));
                }
            }
            for (i, slot) in l.swatches.iter().enumerate() {
                if slot.map(|r| r.contains(x, y)).unwrap_or(false) {
                    return DetailClick::Swatch(i);
                }
            }
            DetailClick::None
        }
    }
}

fn pick_color_hex(hwnd: HWND, current: &str) -> Option<String> {
    unsafe {
        let initial = parse_hex_color(current)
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
            Some(format!("#{:02X}{:02X}{:02X}", c & 0xFF, (c >> 8) & 0xFF, (c >> 16) & 0xFF))
        } else {
            None
        }
    }
}

fn center_on_screen_scaled(w_dip: i32, h_dip: i32, scale: f32) -> (i32, i32) {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let hmon = windows::Win32::Graphics::Gdi::MonitorFromPoint(
            pt,
            windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST,
        );
        let mut mi = windows::Win32::Graphics::Gdi::MONITORINFO {
            cbSize: std::mem::size_of::<windows::Win32::Graphics::Gdi::MONITORINFO>() as u32,
            ..Default::default()
        };
        if windows::Win32::Graphics::Gdi::GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let wa = mi.rcWork;
            let cw = (w_dip as f32 * scale).round() as i32;
            let ch = (h_dip as f32 * scale).round() as i32;
            return (
                wa.left + ((wa.right - wa.left) - cw) / 2,
                wa.top + ((wa.bottom - wa.top) - ch) / 2,
            );
        }
        (180, 140)
    }
}

unsafe fn apply_click(hwnd: HWND, click: DetailClick) {
    let Some(st) = state_mut(hwnd) else { return };
    let mut needs_relayout = false;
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
        DetailClick::SetSubTab(tab) => {
            if st.subtab != tab {
                st.subtab = tab;
                st.open_dropdown = None;
                st.focused = None;
                let _ = SetFocus(hwnd);
                needs_relayout = true;
            }
        }
        DetailClick::ToggleVisible => {
            st.draft.visible = !st.draft.visible;
        }
        DetailClick::ToggleThrough => {
            st.draft.click_through = !st.draft.click_through;
        }
        DetailClick::Swatch(i) => {
            let current = match i {
                0 => st.draft.bg_color.clone(),
                1 => st.draft.title_color.clone(),
                2 => st.draft.text_color.clone(),
                _ => st.draft.accent_color.clone(),
            };
            if let Some(hex) = pick_color_hex(hwnd, &current) {
                match i {
                    0 => st.draft.bg_color = hex,
                    1 => st.draft.title_color = hex,
                    2 => st.draft.text_color = hex,
                    _ => st.draft.accent_color = hex,
                }
            }
        }
        DetailClick::SetLayer(i) => {
            // 0 = 桌面层, 1 = 置顶
            st.draft.layer = if i == 1 { WidgetLayer::TopMost } else { WidgetLayer::Desktop };
        }
        DetailClick::SetOpacity(v) => {
            st.draft.opacity = v.clamp(OPACITY_SLIDER_MIN, OPACITY_SLIDER_MAX);
        }
        DetailClick::ApplyThemePreset(idx) => {
            let presets = theme_presets_for(st.draft.kind);
            if let Some(&(_, bg, tc, tx, ac)) = presets.get(idx) {
                st.draft.bg_color = bg.to_string();
                st.draft.title_color = tc.to_string();
                st.draft.text_color = tx.to_string();
                st.draft.accent_color = ac.to_string();
            }
        }
        DetailClick::ToggleElem(i) => {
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
            let now_secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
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
        DetailClick::None => {}
    }
    if needs_relayout {
        position_native_edits(hwnd, &st.draft, st.subtab);
    }
    let _ = InvalidateRect(hwnd, None, false);
}

unsafe extern "system" fn detail_wnd_proc(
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
                    position_native_edits(hwnd, &st.draft, st.subtab);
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
                let _ = SetTextColor(
                    hdc,
                    rgb_to_colorref([pal.ink_primary[0], pal.ink_primary[1], pal.ink_primary[2]]),
                );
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
                    let click = classify_click(
                        &st.draft,
                        st.subtab,
                        st.open_dropdown,
                        x,
                        y,
                        detail_content_w_dip(hwnd),
                        detail_content_h_dip(hwnd),
                    );
                    let hand = st.dragging_opacity
                        || st.open_dropdown.is_some()
                        || !matches!(click, DetailClick::None);
                    let id = if hand { IDC_HAND } else { IDC_ARROW };
                    SetCursor(LoadCursorW(None, id).unwrap_or_default());
                    return LRESULT(1);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            if let Some(st) = state_mut(hwnd) {
                if st.dragging_opacity {
                    let x = (lparam.0 & 0xFFFF) as i16 as f32 / st.scale;
                    let l = detail_layout_w(
                        &st.draft,
                        st.subtab,
                        detail_content_w_dip(hwnd),
                        detail_content_h_dip(hwnd),
                    );
                    if let Some(sl) = l.opacity_slider {
                        let next = opacity_from_slider_x(sl, x);
                        if (next - st.draft.opacity).abs() > 0.001 {
                            st.draft.opacity = next;
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if let Some(st) = state_mut(hwnd) {
                if st.dragging_opacity {
                    st.dragging_opacity = false;
                    let _ = ReleaseCapture();
                }
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            if let Some(st) = state_mut(hwnd) {
                st.dragging_opacity = false;
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y, subtab, open_dd, dd_count, dd_scroll, dd_anchor, draft_snap) =
                if let Some(st) = state(hwnd) {
                    let s = st.scale;
                    let labels = current_dropdown_labels(st);
                    let cnt = labels.len();
                    let cw = detail_content_w_dip(hwnd);
                    let ch = detail_content_h_dip(hwnd);
                    let anc = st
                        .open_dropdown
                        .map(|k| dropdown_anchor(&detail_layout_w(&st.draft, st.subtab, cw, ch), k))
                        .unwrap_or(b(0.0, 0.0, 0.0, 0.0));
                    (
                        (lparam.0 & 0xFFFF) as i16 as f32 / s,
                        ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / s,
                        st.subtab,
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
            let content_h = detail_content_h_dip(hwnd);
            let click = classify_click(&draft_snap, subtab, None, x, y, content_w, content_h);
            if matches!(click, DetailClick::SetOpacity(_)) {
                if let Some(st) = state_mut(hwnd) {
                    st.dragging_opacity = true;
                    SetCapture(hwnd);
                }
            }
            if matches!(click, DetailClick::None) && draft_snap.kind == WidgetKind::Text {
                if let Some(si) = preview_sticker_hit(&draft_snap, x, y, content_w, content_h) {
                    apply_click(hwnd, DetailClick::SelectPreviewSticker(si));
                    return LRESULT(0);
                }
            }
            apply_click(hwnd, click);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if (wparam.0 & 0xFFFF) as u32 == VK_ESCAPE.0 as u32 {
                let open_dd = state(hwnd).and_then(|st| st.open_dropdown);
                if open_dd.is_some() {
                    apply_click(hwnd, DetailClick::CloseDropdown);
                } else {
                    apply_click(hwnd, DetailClick::Back);
                }
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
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
                if let Some(ref d2d) = st.d2d {
                    let target: ID2D1RenderTarget = d2d.rt.clone().into();
                    d2d_kit::release_render_target_brushes(&target);
                }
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
        assert_eq!((d.width, d.height), recommended_network_size(&d));
        let h0 = d.height;
        assert!(toggle_element_flag(&mut d, 3));
        assert!(d.show_traffic);
        assert!(d.height > h0, "auto-follow recommended height");

        d.width = 512;
        d.height = 260;
        assert!(toggle_element_flag(&mut d, 2));
        assert_eq!((d.width, d.height), (512, 260));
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
        assert!(!toggle_element_flag(&mut d, 0));
        assert!(d.show_down_speed);
        assert!(!d.show_up_speed);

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
        assert_eq!(legacy_h, 274);
        d.width = 344;
        d.height = legacy_h;
        assert!(d.height < recommended_network_size(&d).1);
        assert!(toggle_element_flag(&mut d, 4));
        assert!(d.show_local_ip);
        assert!(d.height > legacy_h);
        assert_eq!((d.width, d.height), recommended_network_size(&d));
    }

    #[test]
    fn detail_layout_fits_and_never_overlaps_footer_across_all_kinds_and_tabs() {
        let kinds = [
            WidgetKind::Text,
            WidgetKind::StickyNote,
            WidgetKind::Weather,
            WidgetKind::SystemMonitor,
            WidgetKind::Calendar,
            WidgetKind::Network,
        ];
        for kind in kinds {
            let cfg = DesktopWidgetConfig::for_kind(kind, 0);
            for subtab in [DetailSubTab::Content, DetailSubTab::Style] {
                let l = detail_layout(&cfg, subtab);
                let mut rects = vec![l.back, l.subtab_seg, l.stage, l.reset_pos, l.cancel, l.save];
                for r in [
                    l.title, l.body, l.weather_city, l.width, l.height, l.radius, l.body_size,
                    l.custom_color_link, l.size_preset, l.delete_sticker, l.weather_refresh,
                    l.weather_unit, l.weather_group_card, l.weather_details, l.weather_forecast,
                    l.sys_group_card, l.net_group_card, l.adapter, l.interval, l.unit, l.chart_win,
                    l.latency_display, l.loss_display, l.traffic_mode, l.cycle_hours, l.reset_now,
                    l.style_display_card, l.vis_switch, l.through_switch, l.layer,
                    l.style_metrics_card, l.opacity_slider, l.reco_size,
                ]
                .into_iter()
                .flatten()
                {
                    rects.push(r);
                }
                for r in l.theme_dots.iter().flatten()
                    .chain(l.sticker_tiles.iter().flatten())
                    .chain(l.sys_switches.iter().flatten())
                    .chain(l.elem_chips.iter().flatten())
                    .chain(l.swatches.iter().flatten())
                {
                    rects.push(*r);
                }
                for r in &rects {
                    assert!(
                        r.l >= 0.0 && r.r <= 534.0 && r.t >= 0.0 && r.b <= 620.0,
                        "out of bounds {r:?} for {kind:?}/{subtab:?}"
                    );
                }
                assert!(l.cancel.b <= 608.0 && l.cancel.r < l.save.l);
                assert!(l.stage.b < 564.0);
            }
        }

        // Exhaustive check across all 64 Network flag combinations
        let base = DesktopWidgetConfig::for_kind(WidgetKind::Network, 0);
        for mask in 0u8..64 {
            let mut cfg = base.clone();
            cfg.show_chart = (mask & 1) != 0;
            cfg.show_traffic = (mask & 2) != 0;
            cfg.traffic_mode = if (mask & 4) != 0 { TrafficMode::Cycle } else { TrafficMode::Continuous };
            cfg.show_latency = (mask & 8) != 0;
            cfg.show_packet_loss = (mask & 16) != 0;
            cfg.show_local_ip = (mask & 32) != 0;
            let l = detail_layout(&cfg, DetailSubTab::Content);
            if let Some(card) = l.net_group_card {
                assert!(card.b < 500.0, "network card too tall for mask {mask}: {card:?}");
            }
            for dot in l.theme_dots.iter().flatten() {
                assert!(dot.b < 560.0, "theme dots overlap footer for mask {mask}: {dot:?}");
            }
        }
    }

    #[test]
    fn sticker_grid_preview_hit_and_opacity_slider_work() {
        let mut cfg = DesktopWidgetConfig::for_kind(WidgetKind::Text, 0);
        cfg.width = 360;
        cfg.height = 180;
        cfg.elements.push(clipisland_core::widgets::WidgetElement {
            art: ElementArt::Star,
            x_ratio: 0.5,
            y_ratio: 0.5,
            size: 44.0,
        });
        let l = detail_layout(&cfg, DetailSubTab::Content);
        let t0 = l.sticker_tiles[0].unwrap();
        let t11 = l.sticker_tiles[11].unwrap();
        assert_eq!(
            classify_click(&cfg, DetailSubTab::Content, None, (t0.l + t0.r) * 0.5, (t0.t + t0.b) * 0.5, 534.0, 620.0),
            DetailClick::AddSticker(0)
        );
        assert_eq!(
            classify_click(&cfg, DetailSubTab::Content, None, (t11.l + t11.r) * 0.5, (t11.t + t11.b) * 0.5, 534.0, 620.0),
            DetailClick::AddSticker(11)
        );

        let (s, tx, ty) = preview_transform(l.stage, 360.0, 180.0);
        assert_eq!(preview_sticker_hit(&cfg, tx + 180.0 * s, ty + 90.0 * s, 534.0, 620.0), Some(0));
        assert_eq!(preview_sticker_hit(&cfg, l.stage.l + 1.0, l.stage.t + 1.0, 534.0, 620.0), None);

        // Style tab opacity slider maps edges cleanly to 30%..100%
        let ls = detail_layout(&cfg, DetailSubTab::Style);
        let sl = ls.opacity_slider.unwrap();
        assert!((opacity_from_slider_x(sl, sl.l) - 0.30).abs() < 0.001);
        assert!((opacity_from_slider_x(sl, sl.r) - 1.00).abs() < 0.001);
        assert_eq!(
            classify_click(&cfg, DetailSubTab::Style, None, sl.r, (sl.t + sl.b) * 0.5, 534.0, 620.0),
            DetailClick::SetOpacity(1.0)
        );
    }

    #[test]
    fn click_routing_and_subtab_switching_are_consistent() {
        let net = DesktopWidgetConfig::for_kind(WidgetKind::Network, 0);
        let l = detail_layout(&net, DetailSubTab::Content);
        assert_eq!(
            classify_click(&net, DetailSubTab::Content, None, (l.save.l + l.save.r) * 0.5, (l.save.t + l.save.b) * 0.5, 534.0, 620.0),
            DetailClick::Save
        );
        assert_eq!(
            classify_click(&net, DetailSubTab::Content, None, (l.back.l + l.back.r) * 0.5, (l.back.t + l.back.b) * 0.5, 534.0, 620.0),
            DetailClick::Back
        );
        // Subtab switcher routes to Content / Style
        assert_eq!(
            classify_click(&net, DetailSubTab::Content, None, l.subtab_seg.r - 10.0, (l.subtab_seg.t + l.subtab_seg.b) * 0.5, 534.0, 620.0),
            DetailClick::SetSubTab(DetailSubTab::Style)
        );
        // Network pill chips route cleanly
        let c0 = l.elem_chips[0].unwrap();
        let c4 = l.elem_chips[4].unwrap();
        assert_eq!(
            classify_click(&net, DetailSubTab::Content, None, (c0.l + c0.r) * 0.5, (c0.t + c0.b) * 0.5, 534.0, 620.0),
            DetailClick::ToggleElem(0)
        );
        assert_eq!(
            classify_click(&net, DetailSubTab::Content, None, (c4.l + c4.r) * 0.5, (c4.t + c4.b) * 0.5, 534.0, 620.0),
            DetailClick::ToggleElem(4)
        );
        // Theme dots and custom color shortcut
        let d0 = l.theme_dots[0].unwrap();
        assert_eq!(
            classify_click(&net, DetailSubTab::Content, None, (d0.l + d0.r) * 0.5, (d0.t + d0.b) * 0.5, 534.0, 620.0),
            DetailClick::ApplyThemePreset(0)
        );
        let lnk = l.custom_color_link.unwrap();
        assert_eq!(
            classify_click(&net, DetailSubTab::Content, None, (lnk.l + lnk.r) * 0.5, (lnk.t + lnk.b) * 0.5, 534.0, 620.0),
            DetailClick::SetSubTab(DetailSubTab::Style)
        );
        // Wider window shifts right controls consistently
        let l_wide = detail_layout_w(&net, DetailSubTab::Content, 800.0, 620.0);
        assert_eq!(
            classify_click(&net, DetailSubTab::Content, None, (l_wide.save.l + l_wide.save.r) * 0.5, (l_wide.save.t + l_wide.save.b) * 0.5, 800.0, 620.0),
            DetailClick::Save
        );
    }
}
