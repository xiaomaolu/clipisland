use crate::kubai_icons::KubaiIcon;
use crate::platform_win::dwm::{apply_window_material, is_system_dark_mode};
use crate::platform_win::widget_detail_view::{self, WM_WIDGET_DETAIL_ACTION};
use crate::platform_win::hotkey::{format_hotkey_from_vk, HotkeyRegistrationStatus};
use crate::platform_win::icons;
use crate::platform_win::typography::{with_wide_scratch, TypographyContext};
use crate::ui_model::{format_bytes, ThemePalette, UiRadius};
use clipisland_core::config::{AppConfig, IslandPillMode, LayoutMode, ThemeMode, TriggerConfig};
use clipisland_core::model::PerfSnapshot;
use clipisland_core::notifications::NotificationListenerStatus;
use clipisland_core::updater::{UpdateState, CURRENT_VERSION};
use clipisland_core::widgets::{
    DesktopWidgetConfig, WidgetKind, WidgetLayer, MAX_DESKTOP_WIDGETS,
};
use std::cell::RefCell;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle,
    D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_BACK, VK_CONTROL, VK_DELETE, VK_ESCAPE, VK_LWIN,
    VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos, LoadCursorW,
    LoadIconW, PostMessageW, RegisterClassW, SendMessageW, SetForegroundWindow, SetWindowPos,
    ShowWindow, CS_HREDRAW, CS_VREDRAW, ICON_BIG, ICON_SMALL, IDC_ARROW, MINMAXINFO,
    SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOW, WINDOW_EX_STYLE, WM_APP, WM_CAPTURECHANGED, WM_CLOSE,
    WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_KILLFOCUS,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_SETICON, WM_SIZE, WM_SYSKEYDOWN,
    WNDCLASSW, WS_CAPTION, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
    WS_THICKFRAME, WS_CLIPCHILDREN,
};

pub const WM_SETTINGS_APPLIED: u32 = WM_APP + 30;
pub const WM_SETTINGS_ACTION_REBUILD_FTS: u32 = WM_APP + 31;
pub const WM_SETTINGS_ACTION_CLEAR_THUMBS: u32 = WM_APP + 32;
pub const WM_SETTINGS_ACTION_EXPORT_CSV: u32 = WM_APP + 33;
pub const WM_SETTINGS_ACTION_CHECK_UPDATE: u32 = WM_APP + 34;
pub const WM_SETTINGS_ACTION_APPLY_UPDATE: u32 = WM_APP + 35;
pub const WM_SETTINGS_ACTION_OPEN_RELEASES: u32 = WM_APP + 36;
pub const WM_SETTINGS_ACTION_OPEN_TRIGGER_OVERLAY: u32 = WM_APP + 37;
pub const WM_SETTINGS_HOTKEY_RECORDING: u32 = WM_APP + 38;
pub const WM_SETTINGS_ACTION_TEST_NOTIFICATION: u32 = WM_APP + 39;
pub const WM_SETTINGS_ACTION_RESET_ZONES: u32 = WM_APP + 41;
pub const WM_SETTINGS_ACTION_RESTORE_DESKTOP_ICONS: u32 = WM_APP + 42;

/// Logical DIP client dimensions (scaled by Per-Monitor V2 DPI and user-resizable).
const CLIENT_W_DIP: i32 = 760;
const CLIENT_H_DIP: i32 = 640;
const MIN_CLIENT_W_DIP: i32 = 700;
const MIN_CLIENT_H_DIP: i32 = 620;
const SIDEBAR_W: f32 = 166.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Trigger,
    Shortcuts,
    Appearance,
    DesktopZones,
    DesktopWidgets,
    Notifications,
    Storage,
    Privacy,
    Perf,
    About,
}

impl SettingsTab {
    const ALL: [SettingsTab; 10] = [
        SettingsTab::Trigger,
        SettingsTab::Shortcuts,
        SettingsTab::Appearance,
        SettingsTab::DesktopZones,
        SettingsTab::DesktopWidgets,
        SettingsTab::Notifications,
        SettingsTab::Storage,
        SettingsTab::Privacy,
        SettingsTab::Perf,
        SettingsTab::About,
    ];

    fn label(&self) -> &'static str {
        match self {
            SettingsTab::Trigger => "顶部触发",
            SettingsTab::Shortcuts => "快捷键与粘贴",
            SettingsTab::Appearance => "外观与启动",
            SettingsTab::DesktopZones => "桌面整理",
            SettingsTab::DesktopWidgets => "桌面卡",
            SettingsTab::Notifications => "消息通知",
            SettingsTab::Storage => "存储与限额",
            SettingsTab::Privacy => "隐私与安全",
            SettingsTab::Perf => "性能诊断",
            SettingsTab::About => "关于与更新",
        }
    }

    fn icon(&self) -> KubaiIcon {
        match self {
            SettingsTab::Trigger => KubaiIcon::LayoutPanelTop,
            SettingsTab::Shortcuts => KubaiIcon::Keyboard,
            SettingsTab::Appearance => KubaiIcon::Palette,
            SettingsTab::DesktopZones => KubaiIcon::Folder,
            SettingsTab::DesktopWidgets => KubaiIcon::ListChecks,
            SettingsTab::Notifications => KubaiIcon::Bell,
            SettingsTab::Storage => KubaiIcon::HardDrive,
            SettingsTab::Privacy => KubaiIcon::ShieldCheck,
            SettingsTab::Perf => KubaiIcon::Activity,
            SettingsTab::About => KubaiIcon::CloudDownload,
        }
    }
}

const NOTIF_DURATION_SEGMENT_W: f32 = 248.0;
const NOTIF_DURATION_OPTIONS: [(&str, u64); 4] = [
    ("3 秒", 3000),
    ("4.5 秒", 4500),
    ("6 秒", 6000),
    ("8 秒", 8000),
];

const CHOICES_WIDTH: f32 = 312.0;
/// Desktop-widget list layout inside the settings page (logical DIPs).
const QUICK_ADD_TOP: f32 = 140.0;
const QUICK_ADD_BOTTOM: f32 = 172.0;
const FIXED_ROW_Y: f32 = 202.0;
const CUSTOM_LIST_Y: f32 = 276.0;
const CUSTOM_ROW_H: f32 = 42.0;
const WIDGET_BTN_W: f32 = 54.0;
const WIDGET_BTN_GAP: f32 = 6.0;
const WIDGET_VIS_ZONE_W: f32 = 42.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WidgetLaunch {
    /// Keep the tab chosen by the caller (used by non-widget settings entry points).
    KeepTab,
    List,
    NewCard(WidgetKind),
    EditNetwork,
    EditCard(usize),
}

const QUICK_ADD_KINDS: [(WidgetKind, &str); 4] = [
    (WidgetKind::SystemMonitor, "＋ 监测卡"),
    (WidgetKind::Weather, "＋ 天气卡"),
    (WidgetKind::StickyNote, "＋ 便签"),
    (WidgetKind::Text, "＋ 文字卡"),
];

fn quick_add_card_rects(cx: f32, cr: f32) -> [(WidgetKind, &'static str, D2D_RECT_F); 4] {
    let gap = 8.0;
    let total_w = (cr - cx).max(240.0);
    let btn_w = (total_w - gap * 3.0) / 4.0;
    let mut out = [(
        WidgetKind::Text,
        "",
        D2D_RECT_F { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 },
    ); 4];
    for (i, &(kind, label)) in QUICK_ADD_KINDS.iter().enumerate() {
        let l = cx + i as f32 * (btn_w + gap);
        out[i] = (
            kind,
            label,
            D2D_RECT_F {
                left: l,
                top: QUICK_ADD_TOP,
                right: l + btn_w,
                bottom: QUICK_ADD_BOTTOM,
            },
        );
    }
    out
}

/// Hit-zone geometry shared by fixed-card row and custom-card rows.
#[derive(Debug, Clone, Copy, PartialEq)]
struct WidgetRowZones {
    vis_l: f32,
    edit_l: f32,
    del_l: f32,
    right: f32,
}

fn widget_row_zones(cr: f32) -> WidgetRowZones {
    let del_l = cr - WIDGET_BTN_W;
    let edit_l = del_l - WIDGET_BTN_GAP - WIDGET_BTN_W;
    let vis_l = edit_l - WIDGET_BTN_GAP - WIDGET_VIS_ZONE_W;
    WidgetRowZones { vis_l, edit_l, del_l, right: cr }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WidgetListClick {
    ToggleGlobal,
    AddCard(WidgetKind),
    ToggleFixedVisible,
    OpenFixedDetail,
    ToggleCardVisible(usize),
    OpenCardDetail(usize),
    DeleteCard(usize),
    NextPage,
    None,
}

fn classify_widget_list_click(cr: f32, win_h: f32, y: f32, x: f32, cards_len: usize, page: usize) -> WidgetListClick {
    let rpp = card_rows_per_page(win_h);
    if (62.0..118.0).contains(&y) {
        return WidgetListClick::ToggleGlobal;
    }
    if (QUICK_ADD_TOP - 2.0..=QUICK_ADD_BOTTOM + 2.0).contains(&y) {
        let cx = SIDEBAR_W + 24.0;
        for (kind, _, rect) in quick_add_card_rects(cx, cr) {
            if x >= rect.left && x <= rect.right {
                return WidgetListClick::AddCard(kind);
            }
        }
        return WidgetListClick::None;
    }
    let z = widget_row_zones(cr);
    if y >= FIXED_ROW_Y && y < FIXED_ROW_Y + 42.0 {
        if x >= z.vis_l && x < z.edit_l {
            return WidgetListClick::ToggleFixedVisible;
        }
        if x >= SIDEBAR_W + 24.0 && x < z.vis_l || (x >= z.edit_l && x < z.del_l) {
            return WidgetListClick::OpenFixedDetail;
        }
        // Clicks on delete slot of fixed card do nothing (fixed card cannot be deleted).
        return WidgetListClick::None;
    }
    if y >= CUSTOM_LIST_Y && y < CUSTOM_LIST_Y + CUSTOM_ROW_H * rpp as f32 {
        let row = ((y - CUSTOM_LIST_Y) / CUSTOM_ROW_H).floor() as usize;
        let pages = cards_len.div_ceil(rpp).max(1);
        let idx = page.min(pages - 1) * rpp + row;
        if idx < cards_len {
            if x >= z.del_l && x <= z.right {
                return WidgetListClick::DeleteCard(idx);
            }
            if x >= z.edit_l && x < z.del_l {
                return WidgetListClick::OpenCardDetail(idx);
            }
            if x >= z.vis_l && x < z.edit_l {
                return WidgetListClick::ToggleCardVisible(idx);
            }
            if x >= SIDEBAR_W + 24.0 && x < z.vis_l {
                return WidgetListClick::OpenCardDetail(idx);
            }
        }
        return WidgetListClick::None;
    }
    if y >= win_h - 32.0 && y <= win_h - 4.0 {
        let pages = cards_len.div_ceil(rpp).max(1);
        if pages > 1 && x >= cr - 210.0 && x <= cr {
            return WidgetListClick::NextPage;
        }
    }
    WidgetListClick::None
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HotkeyField {
    Open,
    Pause,
}

const HOTKEY_CUSTOM_SENTINEL: &str = "__CUSTOM__";
const HOTKEY_DROPDOWN_W: f32 = 180.0;
const HOTKEY_CUSTOM_W: f32 = 76.0;
const HOTKEY_CTRL_GAP: f32 = 8.0;
const HOTKEY_MENU_ITEM_H: f32 = 30.0;
const HOTKEY_MENU_PAD_Y: f32 = 4.0;

const OPEN_HOTKEY_PRESETS: [(&str, &str); 7] = [
    ("Alt+V（推荐）", "Alt+V"),
    ("Ctrl+Alt+V", "Ctrl+Alt+V"),
    ("Ctrl+Shift+V", "Ctrl+Shift+V"),
    ("Win+Shift+V", "Win+Shift+V"),
    ("Alt+Space", "Alt+Space"),
    ("Ctrl+Q", "Ctrl+Q"),
    ("自定义按键…", HOTKEY_CUSTOM_SENTINEL),
];

const PAUSE_HOTKEY_PRESETS: [(&str, &str); 5] = [
    ("Ctrl+Shift+Alt+V", "Ctrl+Shift+Alt+V"),
    ("Ctrl+Alt+P", "Ctrl+Alt+P"),
    ("Ctrl+Shift+P", "Ctrl+Shift+P"),
    ("禁用", "Off"),
    ("自定义按键…", HOTKEY_CUSTOM_SENTINEL),
];

const THEME_SEGMENT_W: f32 = 228.0;
const OPACITY_SLIDER_W: f32 = 176.0;
const OPACITY_VAL_W: f32 = 46.0;
const OPACITY_MIN: u8 = 40;
const OPACITY_MAX: u8 = 100;

fn hotkey_presets(field: HotkeyField) -> &'static [(&'static str, &'static str)] {
    match field {
        HotkeyField::Open => &OPEN_HOTKEY_PRESETS,
        HotkeyField::Pause => &PAUSE_HOTKEY_PRESETS,
    }
}

fn hotkey_row_y(field: HotkeyField) -> f32 {
    match field {
        HotkeyField::Open => 62.0,
        HotkeyField::Pause => 118.0,
    }
}

fn hotkey_display_label(spec: &str) -> String {
    let t = spec.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("off") || t == "禁用" {
        "禁用".to_string()
    } else {
        t.to_string()
    }
}

fn hotkey_dropdown_rect(cr: f32, row_y: f32) -> D2D_RECT_F {
    let left = cr - (HOTKEY_DROPDOWN_W + HOTKEY_CTRL_GAP + HOTKEY_CUSTOM_W);
    D2D_RECT_F {
        left,
        top: row_y + 11.0,
        right: left + HOTKEY_DROPDOWN_W,
        bottom: row_y + 45.0,
    }
}

fn hotkey_custom_btn_rect(cr: f32, row_y: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: cr - HOTKEY_CUSTOM_W,
        top: row_y + 11.0,
        right: cr,
        bottom: row_y + 45.0,
    }
}

fn hotkey_menu_rect(cr: f32, field: HotkeyField) -> D2D_RECT_F {
    let anchor = hotkey_dropdown_rect(cr, hotkey_row_y(field));
    let count = hotkey_presets(field).len() as f32;
    let h = HOTKEY_MENU_PAD_Y * 2.0 + count * HOTKEY_MENU_ITEM_H;
    D2D_RECT_F {
        left: anchor.left,
        top: anchor.bottom + 4.0,
        right: anchor.right,
        bottom: anchor.bottom + 4.0 + h,
    }
}

fn hotkey_menu_item_at(cr: f32, field: HotkeyField, x: f32, y: f32) -> Option<usize> {
    let menu = hotkey_menu_rect(cr, field);
    if x < menu.left || x > menu.right || y < menu.top + HOTKEY_MENU_PAD_Y {
        return None;
    }
    let idx = ((y - (menu.top + HOTKEY_MENU_PAD_Y)) / HOTKEY_MENU_ITEM_H).floor() as isize;
    if idx >= 0 && (idx as usize) < hotkey_presets(field).len() {
        Some(idx as usize)
    } else {
        None
    }
}

fn opacity_track_rect(cr: f32, row_y: f32) -> D2D_RECT_F {
    let right = cr - OPACITY_VAL_W;
    let left = right - OPACITY_SLIDER_W;
    D2D_RECT_F {
        left,
        top: row_y + 25.0,
        right,
        bottom: row_y + 31.0,
    }
}

fn opacity_hit_rect(cr: f32, row_y: f32) -> D2D_RECT_F {
    let tr = opacity_track_rect(cr, row_y);
    D2D_RECT_F {
        left: tr.left - 10.0,
        top: row_y + 8.0,
        right: tr.right + 10.0,
        bottom: row_y + 48.0,
    }
}

fn opacity_percent_from_x(cr: f32, x: f32) -> u8 {
    let tr = opacity_track_rect(cr, 174.0);
    let span = (tr.right - tr.left).max(1.0);
    let t = ((x - tr.left) / span).clamp(0.0, 1.0);
    let val = OPACITY_MIN as f32 + t * (OPACITY_MAX - OPACITY_MIN) as f32;
    (val.round() as u8).clamp(OPACITY_MIN, OPACITY_MAX)
}

fn card_rows_per_page(win_h: f32) -> usize {
    (((win_h - 36.0 - CUSTOM_LIST_Y) / CUSTOM_ROW_H).floor() as isize).clamp(1, 12) as usize
}

fn rect_contains(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

const TRIGGER_PREVIEW_TOP: f32 = 58.0;
const TRIGGER_PREVIEW_H: f32 = 96.0;
const TRIGGER_ROWS_START_Y: f32 = 160.0;
const TRIGGER_ROW_H: f32 = 50.0;

struct TriggerRow {
    title: fn(&TriggerConfig) -> &'static str,
    note: fn(&TriggerConfig) -> &'static str,
    available: fn(&TriggerConfig) -> bool,
    choices: fn(&TriggerConfig) -> &'static [(&'static str, i32)],
    value: fn(&TriggerConfig) -> i32,
    apply: fn(&mut TriggerConfig, i32),
}

impl TriggerRow {
    fn enabled(&self, cfg: &TriggerConfig) -> bool {
        (self.available)(cfg)
    }

    fn options(&self, cfg: &TriggerConfig) -> &'static [(&'static str, i32)] {
        (self.choices)(cfg)
    }

    fn cell_width(&self, cfg: &TriggerConfig) -> f32 {
        CHOICES_WIDTH / self.options(cfg).len() as f32
    }
}

const ICON_ONLY: i32 = -1;

fn edge_available(cfg: &TriggerConfig) -> bool {
    cfg.enabled && !(cfg.show_icon && cfg.icon_only)
}

const MODE_CHOICES: &[(&str, i32)] = &[
    ("隐藏悬停", 0),
    ("显示悬停", 1),
    ("显示点击", 2),
    ("仅快捷键", 3),
];
const EDGE_BAR_CHOICES: &[(&str, i32)] = &[("蓝条提示 · 动效", 1), ("完全无痕", 0)];
const SPAN_CHOICES: &[(&str, i32)] = &[
    ("仅图标", ICON_ONLY),
    ("160", 160),
    ("320", 320),
    ("640", 640),
    ("全宽", 0),
];
const DWELL_CHOICES: &[(&str, i32)] = &[
    ("立即", 0),
    ("80", 80),
    ("160", 160),
    ("280", 280),
    ("400", 400),
];
const FLICK_CHOICES: &[(&str, i32)] = &[("关闭", 0), ("开启", 1)];
const AUTOHIDE_CHOICES: &[(&str, i32)] = &[
    ("150", 150),
    ("350", 350),
    ("600", 600),
    ("1000", 1000),
    ("1500", 1500),
];
const PILL_MODE_CHOICES: &[(&str, i32)] = &[
    ("仅图标", 0),
    ("监测", 1),
    ("网速", 2),
    ("天气", 3),
    ("轮播", 4),
];

// Drawing and hit testing share the same choices, bounds and enablement.
const TRIGGER_ROWS: [TriggerRow; 6] = [
    TriggerRow {
        title: |_| "打开方式",
        note: |_| "隐藏或常驻图标 · 悬停或点击",
        available: |_| true,
        choices: |_| MODE_CHOICES,
        value: |c| match (c.show_icon, c.enabled) {
            (false, true) => 0,
            (true, true) => 1,
            (true, false) => 2,
            (false, false) => 3,
        },
        apply: |c, v| {
            c.show_icon = matches!(v, 1 | 2);
            c.enabled = v < 2;
            if !c.show_icon {
                c.icon_only = false;
            }
        },
    },
    TriggerRow {
        title: |c| if c.show_icon { "热区宽度" } else { "顶边提示条" },
        note: |c| {
            if c.show_icon {
                "以顶部位置为中心 · px（也可桌面拖拽）"
            } else {
                "隐藏态顶边蓝条 · 悬停光晕与进度动效"
            }
        },
        available: |c| !c.show_icon || c.enabled,
        choices: |c| if c.show_icon { SPAN_CHOICES } else { EDGE_BAR_CHOICES },
        value: |c| {
            if !c.show_icon {
                c.show_edge_bar as i32
            } else if c.icon_only {
                ICON_ONLY
            } else {
                c.edge_width_px
            }
        },
        apply: |c, v| {
            if !c.show_icon {
                c.show_edge_bar = v != 0;
            } else {
                c.icon_only = v == ICON_ONLY;
                if !c.icon_only {
                    c.edge_width_px = v;
                }
            }
        },
    },
    TriggerRow {
        title: |_| "悬停时间",
        note: |_| "停留多久后展开 · ms",
        available: |c| c.enabled,
        choices: |_| DWELL_CHOICES,
        value: |c| c.dwell_ms as i32,
        apply: |c, v| c.dwell_ms = v as u64,
    },
    TriggerRow {
        title: |_| "快速上甩",
        note: |_| "高速触顶跳过悬停等待",
        available: edge_available,
        choices: |_| FLICK_CHOICES,
        value: |c| c.flick_enabled as i32,
        apply: |c, v| c.flick_enabled = v != 0,
    },
    TriggerRow {
        title: |_| "收起延迟",
        note: |_| "指针移出后等待 · ms",
        available: |_| true,
        choices: |_| AUTOHIDE_CHOICES,
        value: |c| c.auto_hide_ms as i32,
        apply: |c, v| c.auto_hide_ms = v as u64,
    },
    TriggerRow {
        title: |_| "岛上实时数据",
        note: |_| "收起胶囊常显 CPU/内存、网速、天气或轮播",
        available: |c| c.show_icon,
        choices: |_| PILL_MODE_CHOICES,
        value: |c| match c.pill_mode {
            IslandPillMode::Icon => 0,
            IslandPillMode::SysMonitor => 1,
            IslandPillMode::NetSpeed => 2,
            IslandPillMode::Weather => 3,
            IslandPillMode::Cycle => 4,
        },
        apply: |c, v| {
            c.pill_mode = match v {
                1 => IslandPillMode::SysMonitor,
                2 => IslandPillMode::NetSpeed,
                3 => IslandPillMode::Weather,
                4 => IslandPillMode::Cycle,
                _ => IslandPillMode::Icon,
            };
        },
    },
];

fn trigger_preview_screen_rect(cx: f32, cr: f32) -> D2D_RECT_F {
    let total_w = (cr - cx).max(360.0);
    let right_col_w = 184.0;
    let screen_w = (total_w - right_col_w - 32.0).max(180.0);
    D2D_RECT_F {
        left: cx + 10.0,
        top: TRIGGER_PREVIEW_TOP + 9.0,
        right: cx + 10.0 + screen_w,
        bottom: TRIGGER_PREVIEW_TOP + TRIGGER_PREVIEW_H - 9.0,
    }
}

fn trigger_overlay_btn_rect(cx: f32, cr: f32) -> D2D_RECT_F {
    let screen = trigger_preview_screen_rect(cx, cr);
    D2D_RECT_F {
        left: screen.right + 12.0,
        top: TRIGGER_PREVIEW_TOP + 52.0,
        right: cr - 10.0,
        bottom: TRIGGER_PREVIEW_TOP + 86.0,
    }
}

fn trigger_choice(cfg: &TriggerConfig, row: isize, right: f32, x: f32, y: f32) -> Option<i32> {
    let option = TRIGGER_ROWS.get(row as usize)?;
    let offset = x - (right - CHOICES_WIDTH);
    let dy = y - (TRIGGER_ROWS_START_Y + row as f32 * TRIGGER_ROW_H);
    if !option.enabled(cfg)
        || !(0.0..CHOICES_WIDTH).contains(&offset)
        || !(8.0..42.0).contains(&dy)
    {
        return None;
    }
    option
        .options(cfg)
        .get((offset / option.cell_width(cfg)) as usize)
        .map(|choice| choice.1)
}

struct SettingsD2d {
    _d2d: ID2D1Factory,
    typo: TypographyContext,
    rt: ID2D1HwndRenderTarget,
    round_stroke: Option<ID2D1StrokeStyle>,
    font_body: IDWriteTextFormat,
    font_bold: IDWriteTextFormat,
    font_val_right: IDWriteTextFormat,
    font_seg_center: IDWriteTextFormat,
    font_title: IDWriteTextFormat,
    font_small: IDWriteTextFormat,
}

struct SettingsState {
    hwnd: HWND,
    owner_hwnd: HWND,
    tab: SettingsTab,
    widget_page: usize,
    open_dropdown: Option<HotkeyField>,
    dropdown_hover_idx: Option<usize>,
    recording_hotkey: Option<HotkeyField>,
    dragging_opacity: bool,
    config: AppConfig,
    save_failed: bool,
    hotkey_status: HotkeyRegistrationStatus,
    update_state: UpdateState,
    notif_status: NotificationListenerStatus,
    perf: PerfSnapshot,
    d2d: Option<SettingsD2d>,
}

fn set_hotkey_recording(st: &mut SettingsState, next: Option<HotkeyField>) {
    let was = st.recording_hotkey.is_some();
    let now = next.is_some();
    st.recording_hotkey = next;
    if now {
        st.open_dropdown = None;
        st.dropdown_hover_idx = None;
    }
    if was != now {
        unsafe {
            let _ = PostMessageW(
                st.owner_hwnd,
                WM_SETTINGS_HOTKEY_RECORDING,
                WPARAM(usize::from(now)),
                LPARAM(0),
            );
        }
    }
}

thread_local! {
    static SETTINGS_WIN: RefCell<Option<SettingsState>> = const { RefCell::new(None) };
    static LAST_UPDATED_CONFIG: RefCell<Option<AppConfig>> = const { RefCell::new(None) };
    static LAST_NOTIF_STATUS: RefCell<NotificationListenerStatus> = RefCell::new(NotificationListenerStatus::default());
}

pub fn take_updated_config() -> Option<AppConfig> {
    LAST_UPDATED_CONFIG.with(|slot| slot.borrow_mut().take())
}

pub fn update_hotkey_status(status: HotkeyRegistrationStatus) {
    SETTINGS_WIN.with(|slot| {
        if let Some(st) = slot.borrow_mut().as_mut() {
            st.hotkey_status = status;
            unsafe {
                let _ = InvalidateRect(st.hwnd, None, false);
            }
        }
    });
}

pub fn update_updater_state(state: UpdateState) {
    SETTINGS_WIN.with(|slot| {
        if let Some(st) = slot.borrow_mut().as_mut() {
            st.update_state = state;
            unsafe {
                let _ = InvalidateRect(st.hwnd, None, false);
            }
        }
    });
}

pub fn update_notification_status(status: NotificationListenerStatus) {
    LAST_NOTIF_STATUS.with(|slot| {
        *slot.borrow_mut() = status.clone();
    });
    SETTINGS_WIN.with(|slot| {
        if let Some(st) = slot.borrow_mut().as_mut() {
            st.notif_status = status;
            unsafe {
                let _ = InvalidateRect(st.hwnd, None, false);
            }
        }
    });
}

/// Opens (or brings to front) the native Win32 + Direct2D Settings & Diagnostics window (FR-008).
pub fn open_settings_window(
    owner_hwnd: HWND,
    config: AppConfig,
    perf: PerfSnapshot,
    hotkey_status: HotkeyRegistrationStatus,
    update_state: UpdateState,
    open_about: bool,
) {
    open_settings_internal(
        owner_hwnd,
        config,
        perf,
        hotkey_status,
        update_state,
        if open_about { SettingsTab::About } else { SettingsTab::Trigger },
        WidgetLaunch::KeepTab,
    );
}

/// Opens settings on the "桌面卡" tab (list view or directly editing a specific card).
pub fn open_desktop_widgets_settings(
    owner_hwnd: HWND,
    config: AppConfig,
    perf: PerfSnapshot,
    hotkey_status: HotkeyRegistrationStatus,
    update_state: UpdateState,
    launch: WidgetLaunch,
) {
    open_settings_internal(
        owner_hwnd,
        config,
        perf,
        hotkey_status,
        update_state,
        SettingsTab::DesktopWidgets,
        launch,
    );
}

/// Opens settings on the "桌面整理" (Desktop Smart Organizer Zones & Top File Shelf) tab.
pub fn open_desktop_zones_settings(
    owner_hwnd: HWND,
    config: AppConfig,
    perf: PerfSnapshot,
    hotkey_status: HotkeyRegistrationStatus,
    update_state: UpdateState,
) {
    open_settings_internal(
        owner_hwnd,
        config,
        perf,
        hotkey_status,
        update_state,
        SettingsTab::DesktopZones,
        WidgetLaunch::KeepTab,
    );
}

fn open_settings_internal(
    owner_hwnd: HWND,
    config: AppConfig,
    perf: PerfSnapshot,
    hotkey_status: HotkeyRegistrationStatus,
    update_state: UpdateState,
    initial_tab: SettingsTab,
    launch: WidgetLaunch,
) {
    let existing = SETTINGS_WIN.with(|slot| slot.borrow().as_ref().map(|s| s.hwnd));
    if let Some(hwnd) = existing {
        widget_detail_view::close(hwnd);
        SETTINGS_WIN.with(|slot| {
            if let Some(ref mut st) = *slot.borrow_mut() {
                st.tab = initial_tab;
                st.config = config;
                st.perf = perf;
                st.hotkey_status = hotkey_status;
                st.update_state = update_state;
                st.notif_status = LAST_NOTIF_STATUS.with(|s| s.borrow().clone());
            }
        });
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
        }
        apply_widget_launch(hwnd, launch);
        return;
    }

    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else {
            return;
        };
        let app_icon = LoadIconW(hinst, PCWSTR(1 as *const u16)).unwrap_or_default();
        let class_name = w!("ClipIslandSettingsClass");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(settings_wnd_proc),
            hInstance: hinst.into(),
            hIcon: app_icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME
            | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_CLIPCHILDREN;
        let ex_style = WINDOW_EX_STYLE::default();

        // Create hidden first so we can query exact Per-Monitor V2 DPI and size client rect cleanly!
        let Ok(hwnd) = CreateWindowExW(
            ex_style,
            class_name,
            w!("布吉岛 设置与性能诊断"),
            style,
            100,
            100,
            CLIENT_W_DIP,
            CLIENT_H_DIP,
            owner_hwnd,
            None,
            hinst,
            None,
        ) else {
            return;
        };

        if !app_icon.is_invalid() {
            let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(app_icon.0 as isize));
            let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(app_icon.0 as isize));
        }

        // Compute exact physical outer window rect for CLIENT_W_DIP x CLIENT_H_DIP at monitor DPI
        let dpi = {
            let d = GetDpiForWindow(hwnd);
            if d == 0 { 96 } else { d }
        };
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: (CLIENT_W_DIP as f32 * dpi as f32 / 96.0).round() as i32,
            bottom: (CLIENT_H_DIP as f32 * dpi as f32 / 96.0).round() as i32,
        };
        let _ = AdjustWindowRectExForDpi(&mut rc, style, false, ex_style, dpi);
        let win_w = rc.right - rc.left;
        let win_h = rc.bottom - rc.top;

        // Center cleanly on the active monitor's work area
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
                wa.left + ((wa.right - wa.left) - win_w) / 2,
                wa.top + ((wa.bottom - wa.top) - win_h) / 2,
            )
        } else {
            (220, 140)
        };
        let _ = SetWindowPos(hwnd, HWND::default(), wx, wy, win_w, win_h, SWP_NOZORDER | SWP_NOACTIVATE);

        let dark = resolve_dark(&config);
        apply_window_material(hwnd, dark, false);
        let d2d = init_settings_d2d(hwnd).ok();

        SETTINGS_WIN.with(|slot| {
            *slot.borrow_mut() = Some(SettingsState {
                hwnd,
                owner_hwnd,
                tab: initial_tab,
                widget_page: 0,
                open_dropdown: None,
                dropdown_hover_idx: None,
                recording_hotkey: None,
                dragging_opacity: false,
                config,
                save_failed: false,
                hotkey_status,
                update_state,
                notif_status: LAST_NOTIF_STATUS.with(|s| s.borrow().clone()),
                perf,
                d2d,
            });
        });

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(hwnd, None, false);
        apply_widget_launch(hwnd, launch);
    }
}

/// Refreshes the settings window's copy of the config after an external change (e.g. a widget
/// dragged/resized directly on the desktop) so later clicks never push stale values.
pub fn refresh_settings_config(config: &AppConfig) {
    SETTINGS_WIN.with(|slot| {
        if let Some(st) = slot.borrow_mut().as_mut() {
            st.config = config.clone();
            st.save_failed = false;
            unsafe {
                let _ = InvalidateRect(st.hwnd, None, false);
            }
        }
    });
}

/// Switches the "桌面卡" page between its list view and embedded detail editor.
pub fn apply_widget_launch(settings_hwnd: HWND, launch: WidgetLaunch) {
    if launch == WidgetLaunch::KeepTab {
        return;
    }
    widget_detail_view::close(settings_hwnd);
    let target: Option<(widget_detail_view::DetailTarget, DesktopWidgetConfig, bool)> = SETTINGS_WIN.with(|slot| {
        let mut slot_ref = slot.borrow_mut();
        let st = slot_ref.as_mut()?;
        st.tab = SettingsTab::DesktopWidgets;
        let count = st.config.desktop_widgets.widgets.len();
        let dark = resolve_dark(&st.config);
        match launch {
            WidgetLaunch::KeepTab => None,
            WidgetLaunch::List => None,
            WidgetLaunch::NewCard(kind) => {
                if count < MAX_DESKTOP_WIDGETS {
                    Some((
                        widget_detail_view::DetailTarget::NewCard(kind),
                        DesktopWidgetConfig::for_kind(kind, count),
                        dark,
                    ))
                } else {
                    None
                }
            }
            WidgetLaunch::EditNetwork => {
                Some((
                    widget_detail_view::DetailTarget::FixedNetwork,
                    st.config.desktop_widgets.network_card.clone(),
                    dark,
                ))
            }
            WidgetLaunch::EditCard(idx) => {
                st.config.desktop_widgets.widgets.get(idx).map(|w| {
                    let win_h = st.d2d.as_ref().map(|d| unsafe { d.rt.GetSize().height }).unwrap_or(CLIENT_H_DIP as f32);
                    st.widget_page = idx / card_rows_per_page(win_h);
                    (widget_detail_view::DetailTarget::UserCard(idx), w.clone(), dark)
                })
            }
        }
    });
    if let Some((detail_target, draft, dark)) = target {
        widget_detail_view::open(settings_hwnd, detail_target, draft, dark, SIDEBAR_W);
    }
    unsafe {
        let _ = InvalidateRect(settings_hwnd, None, false);
    }
}

pub fn close_settings_window() {
    let existing = SETTINGS_WIN.with(|slot| slot.borrow().as_ref().map(|s| s.hwnd));
    if let Some(hwnd) = existing {
        widget_detail_view::close(hwnd);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

pub(super) fn resolve_dark(cfg: &AppConfig) -> bool {
    match cfg.appearance.theme {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => is_system_dark_mode(),
    }
}

fn init_settings_d2d(hwnd: HWND) -> windows::core::Result<SettingsD2d> {
    unsafe {
        let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let typo = TypographyContext::shared()?;

        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let w = (rc.right - rc.left).max(1) as u32;
        let h = (rc.bottom - rc.top).max(1) as u32;

        let rt = d2d.CreateHwndRenderTarget(
            &D2D1_RENDER_TARGET_PROPERTIES::default(),
            &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U { width: w, height: h },
                ..Default::default()
            },
        )?;
        let dpi = GetDpiForWindow(hwnd);
        if dpi > 0 {
            rt.SetDpi(dpi as f32, dpi as f32);
        }

        let font_body = typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 13.0)?;
        let _ = font_body.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        typo.apply_ellipsis_trimming(&font_body);

        let font_bold = typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.0)?;
        let _ = font_bold.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = font_bold.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        typo.apply_ellipsis_trimming(&font_bold);

        let font_val_right = typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 12.5)?;
        let _ = font_val_right.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = font_val_right.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
        typo.apply_ellipsis_trimming(&font_val_right);

        let font_seg_center = typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 12.0)?;
        let _ = font_seg_center.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = font_seg_center.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = font_seg_center.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

        let font_title = typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 16.0)?;
        let _ = font_title.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        typo.apply_ellipsis_trimming(&font_title);

        let font_small = typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 12.0)?;
        let _ = font_small.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        typo.apply_ellipsis_trimming(&font_small);

        let round_stroke = icons::create_round_stroke_style(&d2d);
        Ok(SettingsD2d {
            _d2d: d2d,
            typo,
            rt,
            round_stroke,
            font_body,
            font_bold,
            font_val_right,
            font_seg_center,
            font_title,
            font_small,
        })
    }
}

pub fn restore_settings(config: &AppConfig) {
    SETTINGS_WIN.with(|slot| {
        if let Some(st) = slot.borrow_mut().as_mut() {
            st.config = config.clone();
            st.save_failed = true;
            unsafe { let _ = InvalidateRect(st.hwnd, None, false); }
        }
    });
}

pub fn sync_settings_trigger_config(trigger: TriggerConfig) {
    SETTINGS_WIN.with(|slot| {
        if let Some(st) = slot.borrow_mut().as_mut() {
            st.config.trigger = trigger;
            st.save_failed = false;
            unsafe {
                let _ = InvalidateRect(st.hwnd, None, false);
            }
        }
    });
}

fn push_config_update(st: &mut SettingsState) {
    st.save_failed = false;
    LAST_UPDATED_CONFIG.with(|slot| *slot.borrow_mut() = Some(st.config.clone()));
    unsafe {
        let _ = PostMessageW(st.owner_hwnd, WM_SETTINGS_APPLIED, WPARAM(0), LPARAM(0));
    }
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_GETMINMAXINFO => {
            let mmi = lparam.0 as *mut MINMAXINFO;
            if !mmi.is_null() {
                let dpi = {
                    let d = GetDpiForWindow(hwnd);
                    if d == 0 { 96 } else { d }
                };
                let style = WS_OVERLAPPED
                    | WS_CAPTION
                    | WS_SYSMENU
                    | WS_THICKFRAME
                    | WS_MINIMIZEBOX
                    | WS_MAXIMIZEBOX;
                let mut rc = RECT {
                    left: 0,
                    top: 0,
                    right: (MIN_CLIENT_W_DIP as f32 * dpi as f32 / 96.0).round() as i32,
                    bottom: (MIN_CLIENT_H_DIP as f32 * dpi as f32 / 96.0).round() as i32,
                };
                let _ = AdjustWindowRectExForDpi(&mut rc, style, false, WINDOW_EX_STYLE::default(), dpi);
                (*mmi).ptMinTrackSize.x = rc.right - rc.left;
                (*mmi).ptMinTrackSize.y = rc.bottom - rc.top;
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            let w = (lparam.0 & 0xFFFF) as u32;
            let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
            if w > 0 && h > 0 {
                SETTINGS_WIN.with(|slot| {
                    if let Some(ref mut st) = *slot.borrow_mut() {
                        st.open_dropdown = None;
                        st.dropdown_hover_idx = None;
                        if let Some(ref d2d) = st.d2d {
                            let _ = d2d.rt.Resize(&D2D_SIZE_U { width: w, height: h });
                        }
                    }
                });
                let _ = InvalidateRect(hwnd, None, false);
                widget_detail_view::sync_bounds(hwnd);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as u32;
            let suggested = lparam.0 as *const RECT;
            if !suggested.is_null() {
                let r = *suggested;
                let _ = SetWindowPos(
                    hwnd,
                    HWND::default(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            SETTINGS_WIN.with(|slot| {
                if let Some(ref st) = *slot.borrow() {
                    if let Some(ref d2d) = st.d2d {
                        if new_dpi > 0 {
                            d2d.rt.SetDpi(new_dpi as f32, new_dpi as f32);
                        }
                        let mut rc = RECT::default();
                        let _ = GetClientRect(hwnd, &mut rc);
                        let _ = d2d.rt.Resize(&D2D_SIZE_U {
                            width: (rc.right - rc.left).max(1) as u32,
                            height: (rc.bottom - rc.top).max(1) as u32,
                        });
                    }
                }
            });
            widget_detail_view::sync_bounds(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let dpi = GetDpiForWindow(hwnd);
            let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
            let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
            SETTINGS_WIN.with(|slot| {
                if let Some(ref mut st) = *slot.borrow_mut() {
                    let client_w = st
                        .d2d
                        .as_ref()
                        .map(|d| d.rt.GetSize().width)
                        .unwrap_or(CLIENT_W_DIP as f32);
                    let cr = client_w - 28.0;
                    if st.dragging_opacity && st.tab == SettingsTab::Appearance {
                        let next = opacity_percent_from_x(cr, x);
                        if st.config.appearance.bg_opacity_percent != next {
                            st.config.appearance.bg_opacity_percent = next;
                            push_config_update(st);
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    } else if let Some(field) = st.open_dropdown {
                        let next_hover = hotkey_menu_item_at(cr, field, x, y);
                        if st.dropdown_hover_idx != next_hover {
                            st.dropdown_hover_idx = next_hover;
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => {
            let mut stopped = false;
            SETTINGS_WIN.with(|slot| {
                if let Some(ref mut st) = *slot.borrow_mut() {
                    if st.dragging_opacity {
                        st.dragging_opacity = false;
                        stopped = true;
                    }
                }
            });
            if stopped && msg == WM_LBUTTONUP {
                let _ = ReleaseCapture();
            }
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            SETTINGS_WIN.with(|slot| {
                if let Some(ref mut st) = *slot.borrow_mut() {
                    let mut dirty = false;
                    if st.open_dropdown.is_some() {
                        st.open_dropdown = None;
                        st.dropdown_hover_idx = None;
                        dirty = true;
                    }
                    if st.recording_hotkey.is_some() {
                        set_hotkey_recording(st, None);
                        dirty = true;
                    }
                    if dirty {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = (wparam.0 & 0xFFFF) as u32;
            let mut handled = false;
            SETTINGS_WIN.with(|slot| {
                if let Some(ref mut st) = *slot.borrow_mut() {
                    if let Some(field) = st.recording_hotkey {
                        handled = true;
                        if vk == VK_ESCAPE.0 as u32 {
                            set_hotkey_recording(st, None);
                            let _ = InvalidateRect(hwnd, None, false);
                            return;
                        }
                        let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                        let alt = GetKeyState(VK_MENU.0 as i32) < 0;
                        let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                        let win = GetKeyState(VK_LWIN.0 as i32) < 0
                            || GetKeyState(VK_RWIN.0 as i32) < 0;
                        if !(ctrl || alt || shift || win)
                            && field == HotkeyField::Pause
                            && (vk == VK_BACK.0 as u32 || vk == VK_DELETE.0 as u32)
                        {
                            st.config.hotkey.pause = "Off".to_string();
                            set_hotkey_recording(st, None);
                            push_config_update(st);
                            let _ = InvalidateRect(hwnd, None, false);
                            return;
                        }
                        if let Some(spec) = format_hotkey_from_vk(ctrl, alt, shift, win, vk) {
                            match field {
                                HotkeyField::Open => st.config.hotkey.open = spec,
                                HotkeyField::Pause => st.config.hotkey.pause = spec,
                            }
                            set_hotkey_recording(st, None);
                            push_config_update(st);
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    } else if st.open_dropdown.is_some() && vk == VK_ESCAPE.0 as u32 {
                        st.open_dropdown = None;
                        st.dropdown_hover_idx = None;
                        handled = true;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            });
            if handled {
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_LBUTTONDOWN => {
            let dpi = GetDpiForWindow(hwnd);
            let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
            let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
            let mut pending_launch: Option<WidgetLaunch> = None;
            let mut pending_close_detail = false;

            SETTINGS_WIN.with(|slot| {
                if let Some(ref mut st) = *slot.borrow_mut() {
                    let (client_w, win_h) = st
                        .d2d
                        .as_ref()
                        .map(|d| {
                            let sz = d.rt.GetSize();
                            (sz.width, sz.height)
                        })
                        .unwrap_or((CLIENT_W_DIP as f32, CLIENT_H_DIP as f32));
                    let cx = SIDEBAR_W + 24.0;
                    let cr = client_w - 28.0;

                    // If a hotkey dropdown menu is open, handle menu selection or dismissal first.
                    if let Some(field) = st.open_dropdown {
                        if let Some(idx) = hotkey_menu_item_at(cr, field, x, y) {
                            let (_, spec) = hotkey_presets(field)[idx];
                            st.open_dropdown = None;
                            st.dropdown_hover_idx = None;
                            if spec == HOTKEY_CUSTOM_SENTINEL {
                                set_hotkey_recording(st, Some(field));
                            } else {
                                match field {
                                    HotkeyField::Open => st.config.hotkey.open = spec.to_string(),
                                    HotkeyField::Pause => st.config.hotkey.pause = spec.to_string(),
                                }
                                push_config_update(st);
                            }
                            let _ = InvalidateRect(hwnd, None, false);
                            return;
                        }
                        let anchor = hotkey_dropdown_rect(cr, hotkey_row_y(field));
                        st.open_dropdown = None;
                        st.dropdown_hover_idx = None;
                        let _ = InvalidateRect(hwnd, None, false);
                        if rect_contains(anchor, x, y) {
                            return;
                        }
                    }

                    // Sidebar tab click + bottom version badge click
                    if x < SIDEBAR_W {
                        set_hotkey_recording(st, None);
                        if y >= win_h - 42.0 {
                            if widget_detail_view::is_open() {
                                pending_close_detail = true;
                            }
                            st.tab = SettingsTab::About;
                            let _ = InvalidateRect(hwnd, None, false);
                            return;
                        }
                        let idx = ((y - 46.0) / 34.0).floor() as isize;
                        if idx >= 0 && (idx as usize) < SettingsTab::ALL.len() {
                            if widget_detail_view::is_open() {
                                pending_close_detail = true;
                            }
                            st.tab = SettingsTab::ALL[idx as usize];
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return;
                    }

                    // Content rows start at y = 62, each row height = 56px
                    let row = ((y - 62.0) / 56.0).floor() as isize;
                    let mut changed = false;

                    match st.tab {
                        SettingsTab::Trigger => {
                            let screen = trigger_preview_screen_rect(cx, cr);
                            let btn = trigger_overlay_btn_rect(cx, cr);
                            if rect_contains(btn, x, y) {
                                let _ = PostMessageW(
                                    st.owner_hwnd,
                                    WM_SETTINGS_ACTION_OPEN_TRIGGER_OVERLAY,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            } else if rect_contains(screen, x, y) {
                                let ratio = ((x - screen.left) / (screen.right - screen.left).max(1.0))
                                    .clamp(0.05, 0.95);
                                let mut pct = (ratio * 100.0).round() as i32;
                                if (pct - 50).abs() <= 3 {
                                    pct = 50;
                                }
                                st.config.trigger.anchor_percent = pct.clamp(5, 95);
                                changed = true;
                            } else {
                                let trig_row =
                                    ((y - TRIGGER_ROWS_START_Y) / TRIGGER_ROW_H).floor() as isize;
                                if let Some(choice) =
                                    trigger_choice(&st.config.trigger, trig_row, cr, x, y)
                                {
                                    (TRIGGER_ROWS[trig_row as usize].apply)(
                                        &mut st.config.trigger,
                                        choice,
                                    );
                                    changed = true;
                                }
                            }
                        }
                        SettingsTab::Shortcuts => match row {
                            0 | 1 => {
                                let field = if row == 0 {
                                    HotkeyField::Open
                                } else {
                                    HotkeyField::Pause
                                };
                                let ry = hotkey_row_y(field);
                                let drop_r = hotkey_dropdown_rect(cr, ry);
                                let custom_r = hotkey_custom_btn_rect(cr, ry);
                                if rect_contains(custom_r, x, y) {
                                    let next = if st.recording_hotkey == Some(field) {
                                        None
                                    } else {
                                        Some(field)
                                    };
                                    set_hotkey_recording(st, next);
                                    let _ = InvalidateRect(hwnd, None, false);
                                } else if rect_contains(drop_r, x, y) {
                                    set_hotkey_recording(st, None);
                                    st.open_dropdown = Some(field);
                                    st.dropdown_hover_idx = None;
                                    let _ = InvalidateRect(hwnd, None, false);
                                } else if st.recording_hotkey.is_some() {
                                    set_hotkey_recording(st, None);
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                            2 => {
                                set_hotkey_recording(st, None);
                                st.config.hotkey.auto_paste = !st.config.hotkey.auto_paste;
                                changed = true;
                            }
                            3 => {
                                set_hotkey_recording(st, None);
                                st.config.performance.ocr_enabled =
                                    !st.config.performance.ocr_enabled;
                                changed = true;
                            }
                            _ => {
                                if st.recording_hotkey.is_some() {
                                    set_hotkey_recording(st, None);
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                        },
                        SettingsTab::Appearance => match row {
                            0 => {
                                // Segmented control [竖版列表 | 横版卡片] at [cr - 168 .. cr]
                                let seg_left = cr - 168.0;
                                let seg_mid = cr - 84.0;
                                st.config.appearance.layout_mode = if x >= seg_left && x < seg_mid {
                                    LayoutMode::Vertical
                                } else if x >= seg_mid && x <= cr {
                                    LayoutMode::Horizontal
                                } else {
                                    match st.config.appearance.layout_mode {
                                        LayoutMode::Vertical => LayoutMode::Horizontal,
                                        LayoutMode::Horizontal => LayoutMode::Vertical,
                                    }
                                };
                                changed = true;
                            }
                            1 => {
                                // 3-choice theme segmented control [浅色 | 深色 | 跟随系统]
                                let left = cr - THEME_SEGMENT_W;
                                let cell_w = THEME_SEGMENT_W / 3.0;
                                st.config.appearance.theme = if x >= left && x <= cr {
                                    match ((x - left) / cell_w).floor() as usize {
                                        0 => ThemeMode::Light,
                                        1 => ThemeMode::Dark,
                                        _ => ThemeMode::System,
                                    }
                                } else {
                                    match st.config.appearance.theme {
                                        ThemeMode::Light => ThemeMode::Dark,
                                        ThemeMode::Dark => ThemeMode::System,
                                        ThemeMode::System => ThemeMode::Light,
                                    }
                                };
                                apply_window_material(hwnd, resolve_dark(&st.config), false);
                                changed = true;
                            }
                            2 => {
                                // Background opacity slider [40% .. 100%]
                                if rect_contains(opacity_hit_rect(cr, 174.0), x, y) {
                                    st.dragging_opacity = true;
                                    let _ = SetCapture(hwnd);
                                    let next = opacity_percent_from_x(cr, x);
                                    if st.config.appearance.bg_opacity_percent != next {
                                        st.config.appearance.bg_opacity_percent = next;
                                        changed = true;
                                    }
                                }
                            }
                            3 => {
                                st.config.performance.low_power = !st.config.performance.low_power;
                                changed = true;
                            }
                            4 => {
                                st.config.autostart = !st.config.autostart;
                                changed = true;
                            }
                            _ => {}
                        },
                        SettingsTab::DesktopWidgets => {
                            let win_h_dip = st.d2d.as_ref().map(|d| d.rt.GetSize().height).unwrap_or(CLIENT_H_DIP as f32);
                            if !widget_detail_view::is_open() {
                                let cards_len = st.config.desktop_widgets.widgets.len();
                                let rpp = card_rows_per_page(win_h_dip);
                                match classify_widget_list_click(cr, win_h_dip, y, x, cards_len, st.widget_page) {
                                    WidgetListClick::ToggleGlobal => {
                                        st.config.desktop_widgets.enabled = !st.config.desktop_widgets.enabled;
                                        changed = true;
                                    }
                                    WidgetListClick::AddCard(kind) => {
                                        if cards_len < MAX_DESKTOP_WIDGETS {
                                            pending_launch = Some(WidgetLaunch::NewCard(kind));
                                        }
                                    }
                                    WidgetListClick::ToggleFixedVisible => {
                                        st.config.desktop_widgets.network_card.visible =
                                            !st.config.desktop_widgets.network_card.visible;
                                        changed = true;
                                    }
                                    WidgetListClick::OpenFixedDetail => {
                                        pending_launch = Some(WidgetLaunch::EditNetwork);
                                    }
                                    WidgetListClick::ToggleCardVisible(idx) => {
                                        if let Some(w) = st.config.desktop_widgets.widgets.get_mut(idx) {
                                            w.visible = !w.visible;
                                            changed = true;
                                        }
                                    }
                                    WidgetListClick::OpenCardDetail(idx) => {
                                        pending_launch = Some(WidgetLaunch::EditCard(idx));
                                    }
                                    WidgetListClick::DeleteCard(idx) => {
                                        st.config.desktop_widgets.widgets.remove(idx);
                                        let new_pages = st.config.desktop_widgets.widgets.len().div_ceil(rpp).max(1);
                                        st.widget_page = st.widget_page.min(new_pages - 1);
                                        changed = true;
                                    }
                                    WidgetListClick::NextPage => {
                                        let pages = cards_len.div_ceil(rpp).max(1);
                                        st.widget_page = (st.widget_page + 1) % pages;
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    WidgetListClick::None => {}
                                }
                            }
                        }
                        SettingsTab::DesktopZones => match row {
                            0 => {
                                let was_enabled = st.config.desktop_zones.enabled;
                                st.config.desktop_zones.enabled = !was_enabled;
                                if !was_enabled {
                                    // Clean up native desktop clutter immediately when turning on organizer.
                                    st.config.desktop_zones.hide_native_icons = true;
                                }
                                changed = true;
                            }
                            1 => {
                                st.config.desktop_zones.hide_native_icons =
                                    !st.config.desktop_zones.hide_native_icons;
                                changed = true;
                            }
                            2 => {
                                st.config.desktop_zones.hover_peek_rolled_up =
                                    !st.config.desktop_zones.hover_peek_rolled_up;
                                changed = true;
                            }
                            3 => {
                                st.config.shelf.enabled = !st.config.shelf.enabled;
                                changed = true;
                            }
                            4 => {
                                st.config.shelf.auto_clear_after_drag =
                                    !st.config.shelf.auto_clear_after_drag;
                                changed = true;
                            }
                            5 => {
                                let _ = PostMessageW(
                                    st.owner_hwnd,
                                    WM_SETTINGS_ACTION_RESET_ZONES,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                            6 => {
                                let _ = PostMessageW(
                                    st.owner_hwnd,
                                    WM_SETTINGS_ACTION_RESTORE_DESKTOP_ICONS,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                            _ => {}
                        },
                        SettingsTab::Notifications => match row {
                            0 => {
                                st.config.notifications.enabled = !st.config.notifications.enabled;
                                changed = true;
                            }
                            1 => {
                                st.config.notifications.island_banner =
                                    !st.config.notifications.island_banner;
                                changed = true;
                            }
                            2 => {
                                let left = cr - NOTIF_DURATION_SEGMENT_W;
                                let cell_w =
                                    NOTIF_DURATION_SEGMENT_W / NOTIF_DURATION_OPTIONS.len() as f32;
                                let next_ms = if x >= left && x <= cr {
                                    let idx = ((x - left) / cell_w).floor() as usize;
                                    NOTIF_DURATION_OPTIONS
                                        .get(idx.min(NOTIF_DURATION_OPTIONS.len() - 1))
                                        .map(|(_, ms)| *ms)
                                        .unwrap_or(4500)
                                } else {
                                    let cur = st.config.notifications.banner_duration_ms;
                                    let next_idx = NOTIF_DURATION_OPTIONS
                                        .iter()
                                        .position(|(_, ms)| *ms == cur)
                                        .map(|i| (i + 1) % NOTIF_DURATION_OPTIONS.len())
                                        .unwrap_or(1);
                                    NOTIF_DURATION_OPTIONS[next_idx].1
                                };
                                st.config.notifications.banner_duration_ms = next_ms;
                                changed = true;
                            }
                            3 => {
                                st.config.notifications.mute_in_fullscreen =
                                    !st.config.notifications.mute_in_fullscreen;
                                changed = true;
                            }
                            4 => {
                                st.config.notifications.do_not_disturb =
                                    !st.config.notifications.do_not_disturb;
                                changed = true;
                            }
                            5 => {
                                st.config.notifications.group_duplicates =
                                    !st.config.notifications.group_duplicates;
                                changed = true;
                            }
                            6 => {
                                let _ = PostMessageW(
                                    st.owner_hwnd,
                                    WM_SETTINGS_ACTION_TEST_NOTIFICATION,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                            _ => {}
                        },
                        SettingsTab::Storage => match row {
                            0 => {
                                st.config.history.total_limit = match st.config.history.total_limit {
                                    0..=99 => 100,
                                    100..=199 => 200,
                                    200..=499 => 500,
                                    500..=999 => 1000,
                                    _ => 50,
                                };
                                changed = true;
                            }
                            1 => {
                                st.config.history.save_rich_text = !st.config.history.save_rich_text;
                                changed = true;
                            }
                            2 => {
                                let _ = PostMessageW(
                                    st.owner_hwnd,
                                    WM_SETTINGS_ACTION_EXPORT_CSV,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                            3 => {
                                let _ = PostMessageW(
                                    st.owner_hwnd,
                                    WM_SETTINGS_ACTION_REBUILD_FTS,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                            _ => {}
                        },
                        SettingsTab::Privacy => match row {
                            0 => {
                                st.config.privacy.mask_by_default = !st.config.privacy.mask_by_default;
                                changed = true;
                            }
                            1 => {
                                st.config.privacy.encrypt_db = !st.config.privacy.encrypt_db;
                                changed = true;
                            }
                            2 => {
                                st.config.privacy.secure_delete_temp =
                                    !st.config.privacy.secure_delete_temp;
                                changed = true;
                            }
                            _ => {}
                        },
                        SettingsTab::Perf => {
                            if row == 4 {
                                let _ = PostMessageW(
                                    st.owner_hwnd,
                                    WM_SETTINGS_ACTION_CLEAR_THUMBS,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        }
                        SettingsTab::About => {
                            let busy = matches!(
                                st.update_state,
                                UpdateState::Checking
                                    | UpdateState::Downloading { .. }
                                    | UpdateState::Applying { .. }
                            );
                            let has_avail = matches!(
                                st.update_state,
                                UpdateState::Available(_) | UpdateState::ReadyToRestart { .. }
                            );
                            // Action buttons inside Version Card: y in [158..190]
                            if (156.0..=194.0).contains(&y) {
                                if x >= cx + 16.0 && x <= cx + 156.0 && !busy {
                                    let msg = if has_avail {
                                        WM_SETTINGS_ACTION_APPLY_UPDATE
                                    } else {
                                        WM_SETTINGS_ACTION_CHECK_UPDATE
                                    };
                                    let _ = PostMessageW(st.owner_hwnd, msg, WPARAM(0), LPARAM(0));
                                } else if x >= cx + 166.0 && x <= cx + 276.0 {
                                    if has_avail && !busy {
                                        let _ = PostMessageW(
                                            st.owner_hwnd,
                                            WM_SETTINGS_ACTION_CHECK_UPDATE,
                                            WPARAM(0),
                                            LPARAM(0),
                                        );
                                    } else if !has_avail {
                                        let _ = PostMessageW(
                                            st.owner_hwnd,
                                            WM_SETTINGS_ACTION_OPEN_RELEASES,
                                            WPARAM(0),
                                            LPARAM(0),
                                        );
                                    }
                                } else if has_avail && x >= cx + 286.0 && x <= cx + 396.0 {
                                    let _ = PostMessageW(
                                        st.owner_hwnd,
                                        WM_SETTINGS_ACTION_OPEN_RELEASES,
                                        WPARAM(0),
                                        LPARAM(0),
                                    );
                                }
                            } else if (224.0..280.0).contains(&y) {
                                st.config.auto_check_updates = !st.config.auto_check_updates;
                                changed = true;
                            } else if (336.0..392.0).contains(&y) {
                                let _ = PostMessageW(
                                    st.owner_hwnd,
                                    WM_SETTINGS_ACTION_OPEN_RELEASES,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        }
                    }

                    if changed {
                        push_config_update(st);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            });
            if pending_close_detail {
                widget_detail_view::close(hwnd);
            }
            if let Some(launch) = pending_launch {
                apply_widget_launch(hwnd, launch);
            }
            LRESULT(0)
        }
        WM_WIDGET_DETAIL_ACTION => {
            if wparam.0 == 1 {
                if let Some((target, cfg)) = widget_detail_view::take_save_request() {
                    SETTINGS_WIN.with(|slot| {
                        if let Some(st) = slot.borrow_mut().as_mut() {
                            let win_h = st.d2d.as_ref().map(|d| unsafe { d.rt.GetSize().height }).unwrap_or(CLIENT_H_DIP as f32);
                            match target {
                                widget_detail_view::DetailTarget::FixedNetwork => {
                                    st.config.desktop_widgets.network_card = cfg;
                                }
                                widget_detail_view::DetailTarget::UserCard(i) => {
                                    let n = st.config.desktop_widgets.widgets.len();
                                    if i < n {
                                        st.config.desktop_widgets.widgets[i] = cfg;
                                        st.widget_page = i / card_rows_per_page(win_h);
                                    }
                                }
                                widget_detail_view::DetailTarget::NewCard(_) => {
                                    let n = st.config.desktop_widgets.widgets.len();
                                    if n < MAX_DESKTOP_WIDGETS {
                                        st.config.desktop_widgets.widgets.push(cfg);
                                        st.config.desktop_widgets.enabled = true;
                                        let pages = st.config.desktop_widgets.widgets.len().div_ceil(card_rows_per_page(win_h)).max(1);
                                        st.widget_page = pages - 1;
                                    }
                                }
                            }
                            push_config_update(st);
                        }
                    });
                }
            }
            widget_detail_view::close(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            SETTINGS_WIN.with(|slot| {
                if let Some(ref st) = *slot.borrow() {
                    paint_settings(st);
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_CLOSE => {
            widget_detail_view::close(hwnd);
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            widget_detail_view::close(hwnd);
            SETTINGS_WIN.with(|slot| {
                if let Some(mut st) = slot.borrow_mut().take() {
                    set_hotkey_recording(&mut st, None);
                    if let Some(ref d2d) = st.d2d {
                        icons::release_factory_cache(&d2d._d2d);
                    }
                }
            });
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

unsafe fn mk_brush(rt: &ID2D1HwndRenderTarget, rgba: [f32; 4]) -> Option<ID2D1SolidColorBrush> {
    rt.CreateSolidColorBrush(&c(rgba), None).ok()
}

fn paint_settings(st: &SettingsState) {
    let Some(ref d2d) = st.d2d else {
        return;
    };
    let dark = resolve_dark(&st.config);
    let pal = if dark {
        ThemePalette::DARK
    } else {
        ThemePalette::LIGHT
    };
    let rt = &d2d.rt;
    d2d.typo.apply_render_target_tuning(rt, dark);

    unsafe {
        let rt_size = rt.GetSize();
        let win_w = rt_size.width.max(CLIENT_W_DIP as f32 * 0.7);
        let win_h = rt_size.height.max(CLIENT_H_DIP as f32 * 0.7);

        rt.BeginDraw();
        rt.Clear(Some(&c(pal.island_bg)));

        let Some(b_ink1) = mk_brush(rt, pal.ink_primary) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_ink2) = mk_brush(rt, pal.ink_secondary) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_ink3) = mk_brush(rt, pal.ink_muted) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_hair) = mk_brush(rt, pal.hairline) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_sel) = mk_brush(rt, pal.row_selected) else {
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
        let b_ok = mk_brush(rt, pal.status_ok).unwrap_or_else(|| b_accent.clone());
        let b_warn = mk_brush(rt, pal.status_warn).unwrap_or_else(|| b_accent.clone());

        // Sidebar divider
        rt.DrawLine(
            D2D_POINT_2F { x: SIDEBAR_W, y: 0.0 },
            D2D_POINT_2F { x: SIDEBAR_W, y: win_h },
            &b_hair,
            1.0,
            None,
        );

        let stroke = d2d.round_stroke.as_ref();
        icons::draw_brand_mark_sized(rt, 18.0, 18.5, 14.5, &b_ink1, &b_accent, &b_ink2, stroke);
        draw_str(
            rt,
            &d2d.font_small,
            "布吉岛 设置",
            D2D_RECT_F { left: 38.0, top: 18.0, right: SIDEBAR_W - 10.0, bottom: 38.0 },
            &b_ink3,
        );

        for (i, tab) in SettingsTab::ALL.iter().enumerate() {
            let ty = 46.0 + i as f32 * 34.0;
            let active = *tab == st.tab;
            if active {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 10.0,
                        top: ty,
                        right: SIDEBAR_W - 10.0,
                        bottom: ty + 28.0,
                    },
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                };
                rt.FillRoundedRectangle(&rr, &b_sel);
            }
            icons::draw_kubai_icon(
                rt,
                tab.icon(),
                19.0,
                ty + 6.5,
                15.0,
                if active { &b_accent } else { &b_ink2 },
                stroke,
                false,
            );
            draw_str(
                rt,
                if active { &d2d.font_bold } else { &d2d.font_body },
                tab.label(),
                D2D_RECT_F {
                    left: 41.0,
                    top: ty + 5.0,
                    right: SIDEBAR_W - 18.0,
                    bottom: ty + 26.0,
                },
                if active { &b_ink1 } else { &b_ink2 },
            );
            if *tab == SettingsTab::About && st.update_state.has_available_update() {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: SIDEBAR_W - 22.0,
                            y: ty + 14.0,
                        },
                        radiusX: 3.5,
                        radiusY: 3.5,
                    },
                    &b_accent,
                );
            }
        }

        // Bottom-left persistent version badge (clickable -> jumps to About & Update tab)
        let ver_badge_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 12.0,
                top: win_h - 38.0,
                right: SIDEBAR_W - 12.0,
                bottom: win_h - 12.0,
            },
            radiusX: UiRadius::CONTROL,
            radiusY: UiRadius::CONTROL,
        };
        rt.FillRoundedRectangle(&ver_badge_rr, &b_sel);
        let badge_txt = if st.update_state.has_available_update() {
            format!("v{CURRENT_VERSION} · 有新版本")
        } else {
            format!("版本 v{CURRENT_VERSION}")
        };
        draw_str(
            rt,
            &d2d.font_small,
            &badge_txt,
            D2D_RECT_F {
                left: 20.0,
                top: win_h - 33.0,
                right: SIDEBAR_W - 16.0,
                bottom: win_h - 14.0,
            },
            if st.update_state.has_available_update() {
                &b_accent
            } else {
                &b_ink3
            },
        );

        // Section Header
        let cx = SIDEBAR_W + 24.0;
        let cr = win_w - 28.0;
        draw_str(
            rt,
            &d2d.font_title,
            if st.save_failed { "未能保存，已恢复原设置" } else { st.tab.label() },
            D2D_RECT_F { left: cx, top: 18.0, right: cr, bottom: 46.0 },
            &b_ink1,
        );
        rt.DrawLine(
            D2D_POINT_2F { x: cx, y: 50.0 },
            D2D_POINT_2F { x: cr, y: 50.0 },
            &b_hair,
            1.0,
            None,
        );

        match st.tab {
            SettingsTab::Trigger => {
                let cfg = &st.config.trigger;
                let hero_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx,
                        top: TRIGGER_PREVIEW_TOP,
                        right: cr,
                        bottom: TRIGGER_PREVIEW_TOP + TRIGGER_PREVIEW_H,
                    },
                    radiusX: UiRadius::CARD,
                    radiusY: UiRadius::CARD,
                };
                rt.FillRoundedRectangle(&hero_rr, &b_sel);
                rt.DrawRoundedRectangle(&hero_rr, &b_hair, 1.0, None);

                // Left: Interactive Mini Desktop Monitor Preview (click anywhere to position anchor)
                let screen = trigger_preview_screen_rect(cx, cr);
                let screen_w = screen.right - screen.left;
                let screen_rr = D2D1_ROUNDED_RECT {
                    rect: screen,
                    radiusX: UiRadius::ITEM,
                    radiusY: UiRadius::ITEM,
                };
                if let Some(b_desk) = mk_brush(
                    rt,
                    if resolve_dark(&st.config) {
                        [0.095, 0.108, 0.138, 1.0]
                    } else {
                        [0.915, 0.935, 0.968, 1.0]
                    },
                ) {
                    rt.FillRoundedRectangle(&screen_rr, &b_desk);
                }
                rt.DrawRoundedRectangle(&screen_rr, &b_hair, 1.0, None);

                // Subtle browser-tab silhouettes inside the mini desktop so clearance is obvious
                if let Some(b_tab) = mk_brush(
                    rt,
                    if resolve_dark(&st.config) {
                        [1.0, 1.0, 1.0, 0.06]
                    } else {
                        [0.08, 0.12, 0.22, 0.07]
                    },
                ) {
                    for t in 0..3 {
                        let tl = screen.left + 10.0 + t as f32 * 48.0;
                        if tl + 42.0 < screen.right - 12.0 {
                            let tab_rr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: tl,
                                    top: screen.top + 9.0,
                                    right: tl + 42.0,
                                    bottom: screen.top + 21.0,
                                },
                                radiusX: 4.0,
                                radiusY: 4.0,
                            };
                            rt.FillRoundedRectangle(&tab_rr, &b_tab);
                        }
                    }
                }

                // Glowing blue trigger zone bar matching `edge_bounds(1920)` proportionally
                if edge_available(cfg) {
                    let (zl_px, span_px) = cfg.edge_bounds(1920);
                    let zl = screen.left + (zl_px as f32 / 1920.0) * screen_w;
                    let zw = ((span_px as f32 / 1920.0) * screen_w).max(16.0);
                    let zh = ((cfg.edge_height_px as f32) * 0.65).clamp(3.0, 12.0);
                    if let Some(b_zone) =
                        mk_brush(rt, [pal.accent[0], pal.accent[1], pal.accent[2], 0.34])
                    {
                        let z_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: zl + 1.0,
                                top: screen.top + 1.0,
                                right: (zl + zw - 1.0).min(screen.right - 1.0),
                                bottom: screen.top + 1.0 + zh,
                            },
                            radiusX: 2.5,
                            radiusY: 2.5,
                        };
                        rt.FillRoundedRectangle(&z_rr, &b_zone);
                        rt.DrawRoundedRectangle(&z_rr, &b_accent, 1.0, stroke);
                    }
                }

                // Live collapsed preview (64x32 scaled pill OR luminous blue edge indicator bar)
                let anchor_x =
                    screen.left + (cfg.anchor_percent.clamp(5, 95) as f32 / 100.0) * screen_w;
                if cfg.show_icon {
                    let pw = 28.0;
                    let pl = (anchor_x - pw * 0.5).clamp(screen.left + 4.0, screen.right - pw - 4.0);
                    let pill_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: pl,
                            top: screen.top + 8.0,
                            right: pl + pw,
                            bottom: screen.top + 21.0,
                        },
                        radiusX: 6.5,
                        radiusY: 6.5,
                    };
                    if let Some(b_pill) = mk_brush(rt, [0.05, 0.055, 0.07, 0.96]) {
                        rt.FillRoundedRectangle(&pill_rr, &b_pill);
                    }
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F {
                                x: pl + pw * 0.5,
                                y: screen.top + 14.5,
                            },
                            radiusX: 2.4,
                            radiusY: 2.4,
                        },
                        &b_accent,
                    );
                } else if cfg.show_edge_bar {
                    let bw = if cfg.edge_width_px <= 0 {
                        36.0
                    } else {
                        ((cfg.edge_width_px as f32 / 1920.0) * screen_w * 0.65).clamp(22.0, 48.0)
                    };
                    let bl = (anchor_x - bw * 0.5).clamp(screen.left + 4.0, screen.right - bw - 4.0);
                    let bar_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: bl,
                            top: screen.top + 2.0,
                            right: bl + bw,
                            bottom: screen.top + 5.5,
                        },
                        radiusX: 1.75,
                        radiusY: 1.75,
                    };
                    rt.FillRoundedRectangle(&bar_rr, &b_accent);
                }

                // Subtle helper caption at bottom of mini desktop
                draw_str(
                    rt,
                    &d2d.font_small,
                    "点击屏幕可快速定位 · 支持桌面 1:1 拖拽宽高",
                    D2D_RECT_F {
                        left: screen.left + 8.0,
                        top: screen.bottom - 20.0,
                        right: screen.right - 6.0,
                        bottom: screen.bottom - 3.0,
                    },
                    &b_ink3,
                );

                // Right: Live summary + Launch 1:1 Desktop Visual Overlay button
                let btn = trigger_overlay_btn_rect(cx, cr);
                let span_label = if !cfg.enabled {
                    "边缘关闭".to_string()
                } else if cfg.show_icon && cfg.icon_only {
                    "仅图标".to_string()
                } else if cfg.edge_width_px <= 0 {
                    "全宽".to_string()
                } else {
                    format!("{}px", cfg.edge_width_px)
                };
                draw_str(
                    rt,
                    &d2d.font_bold,
                    &format!("位置 {}% · {}", cfg.anchor_percent, span_label),
                    D2D_RECT_F {
                        left: btn.left,
                        top: TRIGGER_PREVIEW_TOP + 10.0,
                        right: btn.right,
                        bottom: TRIGGER_PREVIEW_TOP + 30.0,
                    },
                    &b_ink1,
                );
                let sub_info = if !cfg.show_icon {
                    format!(
                        "高 {}px · {}",
                        cfg.edge_height_px,
                        if cfg.show_edge_bar { "蓝条提示开" } else { "完全无痕" }
                    )
                } else {
                    format!("热区高度 {}px", cfg.edge_height_px)
                };
                draw_str(
                    rt,
                    &d2d.font_small,
                    &sub_info,
                    D2D_RECT_F {
                        left: btn.left,
                        top: TRIGGER_PREVIEW_TOP + 29.0,
                        right: btn.right,
                        bottom: TRIGGER_PREVIEW_TOP + 47.0,
                    },
                    &b_ink3,
                );
                let btn_rr = D2D1_ROUNDED_RECT {
                    rect: btn,
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                };
                rt.FillRoundedRectangle(&btn_rr, &b_accent);
                icons::draw_kubai_icon(
                    rt,
                    KubaiIcon::LayoutPanelTop,
                    btn.left + 12.0,
                    btn.top + 9.5,
                    15.0,
                    &b_white,
                    stroke,
                    false,
                );
                draw_str(
                    rt,
                    &d2d.font_seg_center,
                    "桌面 1:1 拖拽调整",
                    D2D_RECT_F {
                        left: btn.left + 26.0,
                        top: btn.top,
                        right: btn.right - 4.0,
                        bottom: btn.bottom,
                    },
                    &b_white,
                );

                // 6 Compact Trigger Controls below preview card
                for (index, option) in TRIGGER_ROWS.iter().enumerate() {
                    let y = TRIGGER_ROWS_START_Y + index as f32 * TRIGGER_ROW_H;
                    let enabled = option.enabled(cfg);
                    let left = cr - CHOICES_WIDTH;
                    let ink = if enabled { &b_ink1 } else { &b_ink3 };
                    draw_str(
                        rt,
                        &d2d.font_bold,
                        (option.title)(cfg),
                        D2D_RECT_F { left: cx, top: y + 5.0, right: left - 6.0, bottom: y + 23.0 },
                        ink,
                    );
                    let note = if enabled {
                        (option.note)(cfg)
                    } else if index == 5 && !cfg.show_icon {
                        "需开启「显示悬停」或「显示点击」"
                    } else if cfg.enabled {
                        "仅悬停图标时不生效"
                    } else {
                        "悬停模式下可用"
                    };
                    draw_str(
                        rt,
                        &d2d.font_small,
                        note,
                        D2D_RECT_F { left: cx, top: y + 25.0, right: left - 6.0, bottom: y + 43.0 },
                        &b_ink3,
                    );
                    let width = option.cell_width(cfg);
                    let track = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F { left, top: y + 8.0, right: cr, bottom: y + 42.0 },
                        radiusX: UiRadius::CONTROL,
                        radiusY: UiRadius::CONTROL,
                    };
                    rt.FillRoundedRectangle(&track, &b_sel);
                    for (i, (label, value)) in option.options(cfg).iter().enumerate() {
                        let start = left + i as f32 * width;
                        let rect = D2D_RECT_F {
                            left: start + 2.0,
                            top: y + 10.0,
                            right: start + width - 2.0,
                            bottom: y + 40.0,
                        };
                        let selected = enabled && *value == (option.value)(cfg);
                        if selected {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect,
                                    radiusX: UiRadius::CONTROL_INNER,
                                    radiusY: UiRadius::CONTROL_INNER,
                                },
                                &b_accent,
                            );
                        }
                        draw_str(
                            rt,
                            &d2d.font_seg_center,
                            label,
                            rect,
                            if selected {
                                &b_white
                            } else if enabled {
                                &b_ink2
                            } else {
                                &b_ink3
                            },
                        );
                    }
                }
            }
            SettingsTab::Shortcuts => {
                let open_recording = st.recording_hotkey == Some(HotkeyField::Open);
                let open_note = if open_recording {
                    "请直接按下目标组合键（如 Ctrl+Shift+Q），Esc 取消"
                } else if st.hotkey_status.open_registered {
                    "已生效 · 推荐 Alt+V 避免占用纯文本粘贴"
                } else {
                    "当前组合已被其他软件占用，请下拉切换或自定义"
                };
                draw_hotkey_dropdown_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    hotkey_row_y(HotkeyField::Open),
                    "呼出灵动岛",
                    open_note,
                    &hotkey_display_label(&st.config.hotkey.open),
                    st.open_dropdown == Some(HotkeyField::Open),
                    open_recording,
                    &b_ink1,
                    &b_ink2,
                    &b_ink3,
                    &b_hair,
                    &b_sel,
                    &b_accent,
                    &b_white,
                    stroke,
                );

                let pause_recording = st.recording_hotkey == Some(HotkeyField::Pause);
                let pause_off = st.config.hotkey.pause.trim().is_empty()
                    || st.config.hotkey.pause.eq_ignore_ascii_case("off")
                    || st.config.hotkey.pause == "禁用";
                let pause_note = if pause_recording {
                    "请按下组合键，按 Backspace/Delete 禁用，Esc 取消"
                } else if pause_off {
                    "已禁用 · 仍可通过托盘或面板顶部按钮暂停记录"
                } else if st.hotkey_status.pause_registered {
                    "已生效 · 一键暂停或恢复剪贴板记录"
                } else {
                    "当前组合已被占用，请下拉切换、自定义或禁用"
                };
                draw_hotkey_dropdown_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    hotkey_row_y(HotkeyField::Pause),
                    "暂停 / 恢复记录",
                    pause_note,
                    &hotkey_display_label(&st.config.hotkey.pause),
                    st.open_dropdown == Some(HotkeyField::Pause),
                    pause_recording,
                    &b_ink1,
                    &b_ink2,
                    &b_ink3,
                    &b_hair,
                    &b_sel,
                    &b_accent,
                    &b_white,
                    stroke,
                );

                draw_switch_row(
                    rt, d2d, cx, cr, 174.0,
                    "选中后直接粘贴",
                    "点击或回车后切回原窗口并自动发送 Ctrl+V",
                    st.config.hotkey.auto_paste,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );

                draw_switch_row(
                    rt, d2d, cx, cr, 230.0,
                    "截图离线 OCR 搜图",
                    "使用 Windows 原生 OCR 后台识别截图文字并建索引",
                    st.config.performance.ocr_enabled,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );

                draw_value_row(
                    rt, d2d, cx, cr, 286.0,
                    "面板内效率快捷键",
                    "Alt+1~9 直选 · Tab 切分类 · Ctrl+P 固定 · Ctrl+D 收藏",
                    "已内置",
                    &b_ink1, &b_ink3, &b_hair, &b_ink2,
                );
            }
            SettingsTab::Appearance => {
                draw_segment_row(
                    rt, d2d, cx, cr, 62.0,
                    "窗口排版方向",
                    "竖版列表或横版卡片",
                    "竖版列表",
                    "横版卡片",
                    st.config.appearance.layout_mode == LayoutMode::Horizontal,
                    &b_ink1, &b_ink2, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_theme_segment_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    118.0,
                    "界面主题",
                    "默认纯白浅色，也支持黑曜石深色与跟随系统",
                    &st.config.appearance.theme,
                    &b_ink1,
                    &b_ink2,
                    &b_ink3,
                    &b_hair,
                    &b_sel,
                    &b_accent,
                    &b_white,
                );
                draw_opacity_slider_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    174.0,
                    "背景不透明度",
                    "支持拖拽调节（40%–100%，默认 100% 完全不透明）",
                    st.config.appearance.bg_opacity_percent,
                    &b_ink1,
                    &b_ink3,
                    &b_hair,
                    &b_sel,
                    &b_accent,
                    &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 230.0,
                    "低功耗模式",
                    "关闭柔和阴影与过渡动画，进一步降低资源占用",
                    st.config.performance.low_power,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 286.0,
                    "开机自动启动",
                    "注册到当前用户 Run 项（默认关闭）",
                    st.config.autostart,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
            }
            SettingsTab::DesktopWidgets => {
                if widget_detail_view::is_open() {
                    // Embedded detail child HWND paints this content area.
                } else {
                    draw_switch_row(
                        rt, d2d, cx, cr, 62.0,
                        "启用桌面卡",
                        "控制所有桌面卡显示；每张卡还可通过右侧开关单独控制显隐",
                        st.config.desktop_widgets.enabled,
                        &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                    );
                    // Quick-Add 4-Card Gallery Bar (SystemMonitor / Weather / StickyNote / Text)
                    draw_str(
                        rt,
                        &d2d.font_small,
                        "快速添加桌面卡（点击打开可视化编辑器与实时预览）",
                        D2D_RECT_F { left: cx, top: 121.0, right: cr, bottom: 137.0 },
                        &b_ink3,
                    );
                    let at_cap = st.config.desktop_widgets.widgets.len() >= MAX_DESKTOP_WIDGETS;
                    for (kind, label, rect) in quick_add_card_rects(cx, cr) {
                        let (bg_rgba, fg_rgba) = widget_kind_tint(kind, dark);
                        let fill = if at_cap { pal.row_selected } else { bg_rgba };
                        let border = if at_cap { pal.hairline } else { [fg_rgba[0], fg_rgba[1], fg_rgba[2], if dark { 0.34 } else { 0.24 }] };
                        let rr = D2D1_ROUNDED_RECT { rect, radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL };
                        if let Some(b_bg) = mk_brush(rt, fill) {
                            rt.FillRoundedRectangle(&rr, &b_bg);
                        }
                        if let Some(b_bd) = mk_brush(rt, border) {
                            rt.DrawRoundedRectangle(&rr, &b_bd, 1.0, None);
                        }
                        if let Some(b_fg) = mk_brush(rt, if at_cap { pal.ink_muted } else { fg_rgba }) {
                            draw_str(rt, &d2d.font_seg_center, label, rect, &b_fg);
                        }
                    }

                    let dw = &st.config.desktop_widgets;
                    // Fixed built-in network card section
                    draw_str(
                        rt,
                        &d2d.font_small,
                        "内置固定卡片（实时网络卡，不可删除）",
                        D2D_RECT_F { left: cx, top: 182.0, right: cr, bottom: 199.0 },
                        &b_ink3,
                    );
                    let z = widget_row_zones(cr);
                    draw_card_row_chrome(rt, cx, FIXED_ROW_Y, cr, z, true, dw.network_card.visible, &pal, &b_sel);
                    draw_widget_kind_badge(rt, d2d, cx + 10.0, FIXED_ROW_Y + 5.0, WidgetKind::Network, dark);
                    let fixed_title = if dw.network_card.title.trim().is_empty() {
                        "实时网络".to_string()
                    } else {
                        dw.network_card.title.trim().to_string()
                    };
                    draw_str(
                        rt,
                        &d2d.font_bold,
                        &fixed_title,
                        D2D_RECT_F { left: cx + 58.0, top: FIXED_ROW_Y + 3.0, right: z.vis_l - 8.0, bottom: FIXED_ROW_Y + 21.0 },
                        if dw.network_card.visible { &b_ink1 } else { &b_ink3 },
                    );
                    let fmeta = widget_list_meta(&dw.network_card);
                    draw_str(
                        rt,
                        &d2d.font_small,
                        &fmeta,
                        D2D_RECT_F { left: cx + 12.0, top: FIXED_ROW_Y + 21.0, right: z.vis_l - 8.0, bottom: FIXED_ROW_Y + 37.0 },
                        &b_ink3,
                    );
                    draw_mini_switch(rt, z, FIXED_ROW_Y, dw.network_card.visible, &pal, &b_sel);
                    draw_row_buttons(rt, d2d, z, FIXED_ROW_Y, true, false, &b_sel, &b_ink1, &b_ink2, &pal);

                    // User desktop cards section (SystemMonitor / Weather / StickyNote / Text)
                    let cards = &dw.widgets;
                    let shown_cnt = cards.iter().filter(|w| w.visible).count() + if dw.network_card.visible { 1 } else { 0 };
                    draw_str(
                        rt,
                        &d2d.font_small,
                        &format!("我的桌面卡（{} / {} 张） · 当前共 {} 张显示中", cards.len(), MAX_DESKTOP_WIDGETS, shown_cnt),
                        D2D_RECT_F { left: cx, top: 254.0, right: cr, bottom: 272.0 },
                        &b_ink3,
                    );
                    if cards.is_empty() {
                        draw_str(
                            rt,
                            &d2d.font_small,
                            "还没有自定义桌面卡。点击上方「监测卡 / 天气卡 / 便签 / 文字卡」一键添加。",
                            D2D_RECT_F { left: cx, top: 286.0, right: cr, bottom: 310.0 },
                            &b_ink3,
                        );
                    } else {
                        let rpp = card_rows_per_page(win_h);
                        let pages = cards.len().div_ceil(rpp).max(1);
                        let page = st.widget_page.min(pages - 1);
                        for i in 0..rpp {
                            let idx = page * rpp + i;
                            let Some(w) = cards.get(idx) else { break };
                            let y = CUSTOM_LIST_Y + i as f32 * CUSTOM_ROW_H;
                            draw_card_row_chrome(rt, cx, y, cr, z, false, w.visible, &pal, &b_sel);
                            draw_widget_kind_badge(rt, d2d, cx + 10.0, y + 5.0, w.kind, dark);
                            let title = if w.title.trim().is_empty() {
                                w.kind.label().to_string()
                            } else {
                                w.title.trim().to_string()
                            };
                            let short_title: String = title.chars().take(16).collect();
                            draw_str(
                                rt,
                                &d2d.font_bold,
                                &short_title,
                                D2D_RECT_F { left: cx + 58.0, top: y + 3.0, right: z.vis_l - 8.0, bottom: y + 21.0 },
                                if w.visible { &b_ink1 } else { &b_ink3 },
                            );
                            let meta = widget_list_meta(w);
                            draw_str(
                                rt,
                                &d2d.font_small,
                                &meta,
                                D2D_RECT_F { left: cx + 12.0, top: y + 21.0, right: z.vis_l - 8.0, bottom: y + 37.0 },
                                &b_ink3,
                            );
                            draw_mini_switch(rt, z, y, w.visible, &pal, &b_sel);
                            draw_row_buttons(rt, d2d, z, y, true, true, &b_sel, &b_ink1, &b_ink2, &pal);
                        }
                        if pages > 1 {
                            draw_str(
                                rt,
                                &d2d.font_small,
                                &format!("第 {}/{} 页 · 点击翻页", page + 1, pages),
                                D2D_RECT_F { left: cr - 210.0, top: win_h - 30.0, right: cr, bottom: win_h - 10.0 },
                                &b_ink3,
                            );
                        }
                    }
                }
            }
            SettingsTab::DesktopZones => {
                draw_switch_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    62.0,
                    "启用桌面智能分区",
                    "自动按「常用应用 / 文档资料 / 图片素材 / 文件夹与其它」归拢桌面，不移动原文件",
                    st.config.desktop_zones.enabled,
                    &b_ink1,
                    &b_ink3,
                    &b_hair,
                    &b_sel,
                    &b_accent,
                    &b_white,
                );
                draw_switch_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    118.0,
                    "隐藏系统原生桌面图标",
                    "仅展示干净分区；关闭此项或退出布吉岛时自动恢复系统桌面图标",
                    st.config.desktop_zones.hide_native_icons,
                    &b_ink1,
                    &b_ink3,
                    &b_hair,
                    &b_sel,
                    &b_accent,
                    &b_white,
                );
                draw_switch_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    174.0,
                    "卷帘折叠悬停预览",
                    "双击分区标题或点击箭头卷帘收起，鼠标悬停标题栏临时展开",
                    st.config.desktop_zones.hover_peek_rolled_up,
                    &b_ink1,
                    &b_ink3,
                    &b_hair,
                    &b_sel,
                    &b_accent,
                    &b_white,
                );
                draw_switch_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    230.0,
                    "启用顶部文件中转站",
                    "拖拽任意临时文件到屏幕顶部即可暂存，支持单项或「全部拖出」",
                    st.config.shelf.enabled,
                    &b_ink1,
                    &b_ink3,
                    &b_hair,
                    &b_sel,
                    &b_accent,
                    &b_white,
                );
                draw_switch_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    286.0,
                    "拖出中转站后自动清空",
                    "文件成功拖放到目标应用后，自动从顶部中转站移除对应条目",
                    st.config.shelf.auto_clear_after_drag,
                    &b_ink1,
                    &b_ink3,
                    &b_hair,
                    &b_sel,
                    &b_accent,
                    &b_white,
                );
                draw_value_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    342.0,
                    "重置默认 4 分区布局",
                    "将常用应用、文档资料、图片素材、文件夹与其它恢复默认位置并展开",
                    "立即重置",
                    &b_ink1,
                    &b_ink3,
                    &b_hair,
                    &b_accent,
                );
                draw_value_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    398.0,
                    "紧急恢复系统原生桌面图标",
                    "如系统桌面图标被隐藏，点击立即强制恢复显示",
                    "立即恢复",
                    &b_ink1,
                    &b_ink3,
                    &b_hair,
                    &b_accent,
                );
            }
            SettingsTab::Notifications => {
                draw_switch_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    62.0,
                    "接入 Windows 消息通知",
                    "零轮询监听系统通知中心（微信、浏览器、邮件等），自动提取验证码",
                    st.config.notifications.enabled,
                    &b_ink1,
                    &b_ink3,
                    &b_hair,
                    &b_sel,
                    &b_accent,
                    &b_white,
                );
                draw_switch_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    118.0,
                    "灵动岛顶部弹窗提醒",
                    "新通知到达时从屏幕顶部平滑展开轻提示胶囊，点击可一键复制",
                    st.config.notifications.island_banner,
                    &b_ink1,
                    &b_ink3,
                    &b_hair,
                    &b_sel,
                    &b_accent,
                    &b_white,
                );
                draw_notif_duration_segment_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    174.0,
                    "顶部提醒停留时长",
                    "胶囊自动收起前的展示时间（悬停或展开面板时暂停倒计时）",
                    st.config.notifications.banner_duration_ms,
                    &b_ink1,
                    &b_ink2,
                    &b_ink3,
                    &b_hair,
                    &b_sel,
                    &b_accent,
                    &b_white,
                );
                draw_switch_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    230.0,
                    "全屏时自动静默",
                    "游戏、演示或全屏观影时仅同步到消息列表，不弹出顶部提醒",
                    st.config.notifications.mute_in_fullscreen,
                    &b_ink1,
                    &b_ink3,
                    &b_hair,
                    &b_sel,
                    &b_accent,
                    &b_white,
                );
                draw_switch_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    286.0,
                    "勿扰模式（暂停顶部弹窗）",
                    "临时屏蔽顶部灵动岛提醒，仍可在面板右上角铃铛内查看历史消息",
                    st.config.notifications.do_not_disturb,
                    &b_ink1,
                    &b_ink3,
                    &b_hair,
                    &b_sel,
                    &b_accent,
                    &b_white,
                );
                draw_switch_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    342.0,
                    "重复通知自动重叠归集",
                    "同一应用与主题的连续重复消息自动堆叠为单卡并标注 ×N，点击或删除整组同步处理",
                    st.config.notifications.group_duplicates,
                    &b_ink1,
                    &b_ink3,
                    &b_hair,
                    &b_sel,
                    &b_accent,
                    &b_white,
                );
                let status_desc = st.notif_status.summary();
                draw_value_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    398.0,
                    "系统通知监听状态与体验测试",
                    &status_desc,
                    "发送测试通知",
                    &b_ink1,
                    &b_ink3,
                    &b_hair,
                    &b_accent,
                );
            }
            SettingsTab::Storage => {
                let lim = format!("{} 条", st.config.history.total_limit);
                draw_value_row(
                    rt, d2d, cx, cr, 62.0,
                    "总历史条数上限",
                    "超出时自动淘汰未固定、未收藏且最旧的条目（点击切换）",
                    &lim,
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 118.0,
                    "保存富文本格式 (HTML/RTF)",
                    "保留 Word、网页复制样式，粘贴时自动还原",
                    st.config.history.save_rich_text,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 174.0,
                    "导出历史为 CSV",
                    "导出至本地 exports/ 目录（含 UTF-8 BOM）",
                    "立即导出",
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 230.0,
                    "重建 FTS5 中文搜索索引",
                    "遇到检索异常时可重新构建全量 bigram 索引",
                    "立即重建",
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
            }
            SettingsTab::Privacy => {
                draw_switch_row(
                    rt, d2d, cx, cr, 62.0,
                    "敏感条目默认脱敏",
                    "识别凭证或密钥后列表隐藏明文，预览需手动确认",
                    st.config.privacy.mask_by_default,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 118.0,
                    "正文与缩略图加密",
                    "数据库及备份中的预览、路径和搜索索引仍为明文",
                    st.config.privacy.encrypt_db,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 174.0,
                    "删除时安全覆写本地文件",
                    "删除敏感或临时外置文件前以零字节覆写",
                    st.config.privacy.secure_delete_temp,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                let excluded = st.config.privacy.excluded_processes.join(", ");
                draw_value_row(
                    rt, d2d, cx, cr, 230.0,
                    "默认排除的敏感进程",
                    &excluded,
                    "生效中",
                    &b_ink1, &b_ink3, &b_hair, &b_ink2,
                );
            }
            SettingsTab::Perf => {
                let mem_mb = st.perf.working_set_bytes as f64 / (1024.0 * 1024.0);
                let db_kb = st.perf.db_size_bytes as f64 / 1024.0;
                let blob_mb = st.perf.blob_size_bytes as f64 / (1024.0 * 1024.0);
                let thumb_kb = st.perf.thumb_cache_bytes as f64 / 1024.0;

                draw_value_row(
                    rt, d2d, cx, cr, 62.0,
                    "当前工作集内存",
                    "PRD 目标：空闲 ≤ 60 MB，理想 ≤ 35 MB",
                    &format!("{mem_mb:.1} MB"),
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 118.0,
                    "句柄数 / 历史条目数",
                    "事件驱动零轮询，无 Electron / WebView2 进程",
                    &format!("{} 句柄 · {} 条", st.perf.handle_count, st.perf.item_count),
                    &b_ink1, &b_ink3, &b_hair, &b_ink1,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 174.0,
                    "触发首帧 / 最近搜索耗时",
                    "PRD 目标：触发 ≤ 120 ms，搜索 ≤ 300 ms",
                    &format!("{} ms / {} ms", st.perf.last_trigger_ms, st.perf.last_search_ms),
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 230.0,
                    "数据库 / 外置 Blob / 缩略图缓存",
                    "SQLite WAL + Blobs 外置存储",
                    &format!("{db_kb:.0} KB / {blob_mb:.1} MB / {thumb_kb:.0} KB"),
                    &b_ink1, &b_ink3, &b_hair, &b_ink1,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 286.0,
                    "清空磁盘缩略图缓存",
                    "不影响原图，下次查看图片时按需重新生成",
                    "立即清理",
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
            }
            SettingsTab::About => {
                // Hero Version & Hot-Update Card
                let card_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx,
                        top: 64.0,
                        right: cr,
                        bottom: 206.0,
                    },
                    radiusX: UiRadius::CARD,
                    radiusY: UiRadius::CARD,
                };
                rt.FillRoundedRectangle(&card_rr, &b_sel);
                rt.DrawRoundedRectangle(&card_rr, &b_hair, 1.0, None);

        let ver_title = format!("布吉岛 v{CURRENT_VERSION}");
                draw_str(
                    rt,
                    &d2d.font_title,
                    &ver_title,
                    D2D_RECT_F { left: cx + 16.0, top: 76.0, right: cr - 150.0, bottom: 102.0 },
                    &b_ink1,
                );

                let (status_badge, badge_brush) = match &st.update_state {
                    UpdateState::Idle => ("未检查更新".to_string(), &b_ink3),
                    UpdateState::Checking => ("正在检查…".to_string(), &b_accent),
                    UpdateState::UpToDate { .. } => ("已是最新版本".to_string(), &b_ok),
                    UpdateState::Available(info) => (format!("新版本 v{}", info.version), &b_accent),
                    UpdateState::Downloading { downloaded, total, .. } => {
                        if *total > 0 {
                            let pct = ((*downloaded as f64 / *total as f64) * 100.0).round() as u32;
                            (format!("下载中 {pct}%"), &b_accent)
                        } else {
                            ("下载中…".to_string(), &b_accent)
                        }
                    }
                    UpdateState::Applying { .. } => ("正在热重启…".to_string(), &b_accent),
                    UpdateState::ReadyToRestart { version, .. } => {
                        (format!("v{version} 就绪"), &b_ok)
                    }
                    UpdateState::Error(_) => ("检查/更新失败".to_string(), &b_warn),
                };
                draw_str(
                    rt,
                    &d2d.font_val_right,
                    &status_badge,
                    D2D_RECT_F { left: cr - 160.0, top: 80.0, right: cr - 16.0, bottom: 102.0 },
                    badge_brush,
                );

                draw_str(
                    rt,
                    &d2d.font_small,
                    "Windows x64 原生 Direct2D · 零 WebView2 · 支持在线热更新",
                    D2D_RECT_F { left: cx + 16.0, top: 104.0, right: cr - 16.0, bottom: 124.0 },
                    &b_ink3,
                );

                // Status Detail or Live Progress Bar
                match &st.update_state {
                    UpdateState::Downloading {
                        version,
                        downloaded,
                        total,
                    } => {
                        let bar_l = cx + 16.0;
                        let bar_r = cr - 16.0;
                        let track_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: bar_l,
                                top: 130.0,
                                right: bar_r,
                                bottom: 136.0,
                            },
                            radiusX: 3.0,
                            radiusY: 3.0,
                        };
                        rt.FillRoundedRectangle(&track_rr, &b_hair);
                        let frac = if *total > 0 {
                            (*downloaded as f32 / *total as f32).clamp(0.04, 1.0)
                        } else {
                            0.35
                        };
                        let fill_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: bar_l,
                                top: 130.0,
                                right: bar_l + (bar_r - bar_l) * frac,
                                bottom: 136.0,
                            },
                            radiusX: 3.0,
                            radiusY: 3.0,
                        };
                        rt.FillRoundedRectangle(&fill_rr, &b_accent);
                        let prog_txt = if *total > 0 {
                            format!(
                                "正在下载 v{version}：{} / {}",
                                format_bytes(*downloaded as usize),
                                format_bytes(*total as usize)
                            )
                        } else {
                            format!("正在下载 v{version}：{}", format_bytes(*downloaded as usize))
                        };
                        draw_str(
                            rt,
                            &d2d.font_small,
                            &prog_txt,
                            D2D_RECT_F { left: cx + 16.0, top: 139.0, right: cr - 16.0, bottom: 156.0 },
                            &b_ink2,
                        );
                    }
                    other => {
                        let (detail, detail_brush) = match other {
                            UpdateState::Idle => (
                                "点击「手动检查更新」从 GitHub Releases 获取最新正式版".to_string(),
                                &b_ink2,
                            ),
                            UpdateState::Checking => (
                                "正在连接 GitHub Releases（自动适配系统代理）…".to_string(),
                                &b_ink2,
                            ),
                            UpdateState::UpToDate { checked_at } => (
                                format!("当前 v{CURRENT_VERSION} 已是最新正式版（上次检查 {checked_at}）"),
                                &b_ink2,
                            ),
                            UpdateState::Available(info) => (
                                format!(
                                    "v{}（{}）：{}",
                                    info.version,
                                    if info.asset_size == 0 { "Windows x64".into() } else { format_bytes(info.asset_size as usize) },
                                    info.release_notes
                                ),
                                &b_ink1,
                            ),
                            UpdateState::Applying { version } => (
                                format!("正在热替换 v{version} 并自动重启，所有历史数据将完整保留…"),
                                &b_accent,
                            ),
                            UpdateState::ReadyToRestart { version, .. } => (
                                format!("v{version} 已校验完成，点击「立即热更新重启」生效"),
                                &b_ok,
                            ),
                            UpdateState::Error(msg) => (msg.clone(), &b_warn),
                            UpdateState::Downloading { .. } => unreachable!(),
                        };
                        draw_str(
                            rt,
                            &d2d.font_small,
                            &detail,
                            D2D_RECT_F { left: cx + 16.0, top: 128.0, right: cr - 16.0, bottom: 150.0 },
                            detail_brush,
                        );
                    }
                }

                // Action Buttons Row (y = 158..190)
                let busy = matches!(
                    st.update_state,
                    UpdateState::Checking
                        | UpdateState::Downloading { .. }
                        | UpdateState::Applying { .. }
                );
                let has_avail = matches!(
                    st.update_state,
                    UpdateState::Available(_) | UpdateState::ReadyToRestart { .. }
                );
                let primary_lbl = match &st.update_state {
                    UpdateState::Available(_) => "立即下载并热更新",
                    UpdateState::ReadyToRestart { .. } => "立即热更新重启",
                    UpdateState::Checking => "检查中…",
                    UpdateState::Downloading { .. } => "下载中…",
                    UpdateState::Applying { .. } => "热重启中…",
                    _ => "手动检查更新",
                };
                let btn1 = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx + 16.0,
                        top: 158.0,
                        right: cx + 156.0,
                        bottom: 190.0,
                    },
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                };
                rt.FillRoundedRectangle(&btn1, if busy { &b_hair } else { &b_accent });
                draw_str(
                    rt,
                    &d2d.font_seg_center,
                    primary_lbl,
                    btn1.rect,
                    if busy { &b_ink3 } else { &b_white },
                );

                let btn2_lbl = if has_avail { "重新检查" } else { "打开发布页" };
                let btn2 = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx + 166.0,
                        top: 158.0,
                        right: cx + 276.0,
                        bottom: 190.0,
                    },
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                };
                rt.DrawRoundedRectangle(&btn2, &b_hair, 1.0, None);
                draw_str(rt, &d2d.font_seg_center, btn2_lbl, btn2.rect, &b_ink2);

                if has_avail {
                    let btn3 = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: cx + 286.0,
                            top: 158.0,
                            right: cx + 396.0,
                            bottom: 190.0,
                        },
                        radiusX: UiRadius::CONTROL,
                        radiusY: UiRadius::CONTROL,
                    };
                    rt.DrawRoundedRectangle(&btn3, &b_hair, 1.0, None);
                    draw_str(rt, &d2d.font_seg_center, "打开发布页", btn3.rect, &b_ink2);
                }

                // Auto-check toggle & safety details below card
                draw_switch_row(
                    rt, d2d, cx, cr, 224.0,
                    "启动时自动检查更新",
                    "启动后在后台静默检查 GitHub Releases，有新版本时轻提示",
                    st.config.auto_check_updates,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 280.0,
                    "热更新与数据安全",
                    "升级前自动备份数据库，完整保留历史与便携模式配置，失败自动回滚",
                    "PE 原子热替换",
                    &b_ink1, &b_ink3, &b_hair, &b_ink2,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 336.0,
                    "开源项目仓库",
                    "github.com/xiaomaolu/clipisland（点击前往 Releases）",
                    "查看更新日志",
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
            }
        }

        // Render floating hotkey dropdown popup LAST so it cleanly overlays lower rows.
        if st.tab == SettingsTab::Shortcuts {
            if let Some(field) = st.open_dropdown {
                let current_spec = match field {
                    HotkeyField::Open => st.config.hotkey.open.as_str(),
                    HotkeyField::Pause => st.config.hotkey.pause.as_str(),
                };
                draw_hotkey_dropdown_menu(
                    rt,
                    d2d,
                    cr,
                    field,
                    current_spec,
                    st.dropdown_hover_idx,
                    dark,
                    &b_ink1,
                    &b_ink2,
                    &b_hair,
                    &b_sel,
                    &b_accent,
                    &b_white,
                );
            }
        }

        let _ = rt.EndDraw(None, None);
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_hotkey_dropdown_row(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    x: f32,
    r: f32,
    y: f32,
    title: &str,
    desc: &str,
    current_label: &str,
    dropdown_open: bool,
    recording: bool,
    b_ink1: &ID2D1SolidColorBrush,
    b_ink2: &ID2D1SolidColorBrush,
    b_ink3: &ID2D1SolidColorBrush,
    b_hair: &ID2D1SolidColorBrush,
    b_track: &ID2D1SolidColorBrush,
    b_accent: &ID2D1SolidColorBrush,
    b_white: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    let drop_r = hotkey_dropdown_rect(r, y);
    let custom_r = hotkey_custom_btn_rect(r, y);

    draw_str(
        rt,
        &d2d.font_bold,
        title,
        D2D_RECT_F {
            left: x,
            top: y + 6.0,
            right: drop_r.left - 12.0,
            bottom: y + 26.0,
        },
        b_ink1,
    );
    draw_str(
        rt,
        &d2d.font_small,
        desc,
        D2D_RECT_F {
            left: x,
            top: y + 28.0,
            right: drop_r.left - 12.0,
            bottom: y + 48.0,
        },
        if recording { b_accent } else { b_ink3 },
    );

    // Dropdown trigger box
    let drop_rr = D2D1_ROUNDED_RECT {
        rect: drop_r,
        radiusX: UiRadius::CONTROL,
        radiusY: UiRadius::CONTROL,
    };
    rt.FillRoundedRectangle(&drop_rr, b_track);
    rt.DrawRoundedRectangle(
        &drop_rr,
        if dropdown_open || recording { b_accent } else { b_hair },
        if dropdown_open || recording { 1.4 } else { 1.0 },
        None,
    );
    let box_text = if recording { "请按下组合键…" } else { current_label };
    draw_str(
        rt,
        &d2d.font_bold,
        box_text,
        D2D_RECT_F {
            left: drop_r.left + 12.0,
            top: drop_r.top + 8.0,
            right: drop_r.right - 28.0,
            bottom: drop_r.bottom - 4.0,
        },
        if recording { b_accent } else { b_ink1 },
    );
    icons::draw_kubai_icon(
        rt,
        if dropdown_open {
            KubaiIcon::ChevronUp
        } else {
            KubaiIcon::ChevronDown
        },
        drop_r.right - 22.0,
        drop_r.top + 10.0,
        14.0,
        if dropdown_open { b_accent } else { b_ink2 },
        stroke,
        false,
    );

    // Custom keybinding button ("自定义" / "取消")
    let custom_rr = D2D1_ROUNDED_RECT {
        rect: custom_r,
        radiusX: UiRadius::CONTROL,
        radiusY: UiRadius::CONTROL,
    };
    if recording {
        rt.FillRoundedRectangle(&custom_rr, b_accent);
        draw_str(rt, &d2d.font_seg_center, "取消", custom_r, b_white);
    } else {
        rt.FillRoundedRectangle(&custom_rr, b_track);
        rt.DrawRoundedRectangle(&custom_rr, b_hair, 1.0, None);
        draw_str(rt, &d2d.font_seg_center, "自定义", custom_r, b_ink1);
    }

    rt.DrawLine(
        D2D_POINT_2F { x, y: y + 55.0 },
        D2D_POINT_2F { x: r, y: y + 55.0 },
        b_hair,
        1.0,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_hotkey_dropdown_menu(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    cr: f32,
    field: HotkeyField,
    current_spec: &str,
    hover_idx: Option<usize>,
    dark: bool,
    b_ink1: &ID2D1SolidColorBrush,
    b_ink2: &ID2D1SolidColorBrush,
    b_hair: &ID2D1SolidColorBrush,
    b_sel: &ID2D1SolidColorBrush,
    b_accent: &ID2D1SolidColorBrush,
    b_white: &ID2D1SolidColorBrush,
) {
    let menu = hotkey_menu_rect(cr, field);
    let shadow_rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: menu.left - 1.0,
            top: menu.top + 2.0,
            right: menu.right + 1.0,
            bottom: menu.bottom + 4.0,
        },
        radiusX: UiRadius::CARD + 1.0,
        radiusY: UiRadius::CARD + 1.0,
    };
    if let Some(b_shadow) = mk_brush(
        rt,
        if dark {
            [0.0, 0.0, 0.0, 0.42]
        } else {
            [0.059, 0.090, 0.165, 0.12]
        },
    ) {
        rt.FillRoundedRectangle(&shadow_rr, &b_shadow);
    }

    let menu_rr = D2D1_ROUNDED_RECT {
        rect: menu,
        radiusX: UiRadius::CARD,
        radiusY: UiRadius::CARD,
    };
    if let Some(b_popup_bg) = mk_brush(
        rt,
        if dark {
            [0.105, 0.115, 0.145, 1.0]
        } else {
            [1.0, 1.0, 1.0, 1.0]
        },
    ) {
        rt.FillRoundedRectangle(&menu_rr, &b_popup_bg);
    }
    rt.DrawRoundedRectangle(&menu_rr, b_hair, 1.0, None);

    let presets = hotkey_presets(field);
    for (i, (label, spec)) in presets.iter().enumerate() {
        let iy = menu.top + HOTKEY_MENU_PAD_Y + i as f32 * HOTKEY_MENU_ITEM_H;
        let item_r = D2D_RECT_F {
            left: menu.left + 4.0,
            top: iy + 1.0,
            right: menu.right - 4.0,
            bottom: iy + HOTKEY_MENU_ITEM_H - 1.0,
        };
        let is_custom = *spec == HOTKEY_CUSTOM_SENTINEL;
        let is_selected = !is_custom && current_spec.eq_ignore_ascii_case(spec);
        let is_hovered = hover_idx == Some(i);

        if is_selected {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: item_r,
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                },
                b_accent,
            );
        } else if is_hovered {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: item_r,
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                },
                b_sel,
            );
        }

        if is_custom && i > 0 {
            rt.DrawLine(
                D2D_POINT_2F { x: menu.left + 8.0, y: iy },
                D2D_POINT_2F { x: menu.right - 8.0, y: iy },
                b_hair,
                1.0,
                None,
            );
        }

        draw_str(
            rt,
            if is_selected { &d2d.font_bold } else { &d2d.font_body },
            label,
            D2D_RECT_F {
                left: item_r.left + 10.0,
                top: item_r.top + 5.0,
                right: item_r.right - 8.0,
                bottom: item_r.bottom - 2.0,
            },
            if is_selected {
                b_white
            } else if is_custom {
                b_accent
            } else if is_hovered {
                b_ink1
            } else {
                b_ink2
            },
        );
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_theme_segment_row(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    x: f32,
    r: f32,
    y: f32,
    title: &str,
    desc: &str,
    current: &ThemeMode,
    b_ink1: &ID2D1SolidColorBrush,
    b_ink2: &ID2D1SolidColorBrush,
    b_ink3: &ID2D1SolidColorBrush,
    b_hair: &ID2D1SolidColorBrush,
    b_track: &ID2D1SolidColorBrush,
    b_accent: &ID2D1SolidColorBrush,
    b_white: &ID2D1SolidColorBrush,
) {
    let left = r - THEME_SEGMENT_W;
    draw_str(
        rt,
        &d2d.font_bold,
        title,
        D2D_RECT_F { left: x, top: y + 6.0, right: left - 12.0, bottom: y + 26.0 },
        b_ink1,
    );
    draw_str(
        rt,
        &d2d.font_small,
        desc,
        D2D_RECT_F { left: x, top: y + 28.0, right: left - 12.0, bottom: y + 48.0 },
        b_ink3,
    );

    let seg_t = y + 12.0;
    let seg_h = 30.0;
    let track = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left, top: seg_t, right: r, bottom: seg_t + seg_h },
        radiusX: UiRadius::CONTROL,
        radiusY: UiRadius::CONTROL,
    };
    rt.FillRoundedRectangle(&track, b_track);

    let options = [
        ("浅色", ThemeMode::Light),
        ("深色", ThemeMode::Dark),
        ("跟随系统", ThemeMode::System),
    ];
    let cell_w = THEME_SEGMENT_W / options.len() as f32;
    for (i, (label, mode)) in options.iter().enumerate() {
        let start = left + i as f32 * cell_w;
        let rect = D2D_RECT_F {
            left: start + 2.0,
            top: seg_t + 2.0,
            right: start + cell_w - 2.0,
            bottom: seg_t + seg_h - 2.0,
        };
        let selected = current == mode;
        if selected {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect,
                    radiusX: UiRadius::CONTROL_INNER,
                    radiusY: UiRadius::CONTROL_INNER,
                },
                b_accent,
            );
        }
        draw_str(
            rt,
            &d2d.font_seg_center,
            label,
            rect,
            if selected { b_white } else { b_ink2 },
        );
    }

    rt.DrawLine(
        D2D_POINT_2F { x, y: y + 55.0 },
        D2D_POINT_2F { x: r, y: y + 55.0 },
        b_hair,
        1.0,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_notif_duration_segment_row(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    x: f32,
    r: f32,
    y: f32,
    title: &str,
    desc: &str,
    current_ms: u64,
    b_ink1: &ID2D1SolidColorBrush,
    b_ink2: &ID2D1SolidColorBrush,
    b_ink3: &ID2D1SolidColorBrush,
    b_hair: &ID2D1SolidColorBrush,
    b_track: &ID2D1SolidColorBrush,
    b_accent: &ID2D1SolidColorBrush,
    b_white: &ID2D1SolidColorBrush,
) {
    let left = r - NOTIF_DURATION_SEGMENT_W;
    draw_str(
        rt,
        &d2d.font_bold,
        title,
        D2D_RECT_F {
            left: x,
            top: y + 6.0,
            right: left - 12.0,
            bottom: y + 26.0,
        },
        b_ink1,
    );
    draw_str(
        rt,
        &d2d.font_small,
        desc,
        D2D_RECT_F {
            left: x,
            top: y + 28.0,
            right: left - 12.0,
            bottom: y + 48.0,
        },
        b_ink3,
    );

    let seg_t = y + 12.0;
    let seg_h = 30.0;
    rt.FillRoundedRectangle(
        &D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left,
                top: seg_t,
                right: r,
                bottom: seg_t + seg_h,
            },
            radiusX: UiRadius::CONTROL,
            radiusY: UiRadius::CONTROL,
        },
        b_track,
    );

    let cell_w = NOTIF_DURATION_SEGMENT_W / NOTIF_DURATION_OPTIONS.len() as f32;
    let nearest_idx = NOTIF_DURATION_OPTIONS
        .iter()
        .enumerate()
        .min_by_key(|(_, (_, ms))| ms.abs_diff(current_ms))
        .map(|(i, _)| i)
        .unwrap_or(1);

    for (i, (label, _)) in NOTIF_DURATION_OPTIONS.iter().enumerate() {
        let start = left + i as f32 * cell_w;
        let rect = D2D_RECT_F {
            left: start + 2.0,
            top: seg_t + 2.0,
            right: start + cell_w - 2.0,
            bottom: seg_t + seg_h - 2.0,
        };
        let selected = i == nearest_idx;
        if selected {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect,
                    radiusX: UiRadius::CONTROL_INNER,
                    radiusY: UiRadius::CONTROL_INNER,
                },
                b_accent,
            );
        }
        draw_str(
            rt,
            &d2d.font_seg_center,
            label,
            rect,
            if selected { b_white } else { b_ink2 },
        );
    }

    rt.DrawLine(
        D2D_POINT_2F { x, y: y + 55.0 },
        D2D_POINT_2F { x: r, y: y + 55.0 },
        b_hair,
        1.0,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_opacity_slider_row(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    x: f32,
    r: f32,
    y: f32,
    title: &str,
    desc: &str,
    percent: u8,
    b_ink1: &ID2D1SolidColorBrush,
    b_ink3: &ID2D1SolidColorBrush,
    b_hair: &ID2D1SolidColorBrush,
    b_track: &ID2D1SolidColorBrush,
    b_accent: &ID2D1SolidColorBrush,
    b_white: &ID2D1SolidColorBrush,
) {
    let pct = percent.clamp(OPACITY_MIN, OPACITY_MAX);
    let tr = opacity_track_rect(r, y);

    draw_str(
        rt,
        &d2d.font_bold,
        title,
        D2D_RECT_F { left: x, top: y + 6.0, right: tr.left - 14.0, bottom: y + 26.0 },
        b_ink1,
    );
    draw_str(
        rt,
        &d2d.font_small,
        desc,
        D2D_RECT_F { left: x, top: y + 28.0, right: tr.left - 14.0, bottom: y + 48.0 },
        b_ink3,
    );

    let track_rr = D2D1_ROUNDED_RECT {
        rect: tr,
        radiusX: 3.0,
        radiusY: 3.0,
    };
    rt.FillRoundedRectangle(&track_rr, b_track);

    let frac = ((pct - OPACITY_MIN) as f32 / (OPACITY_MAX - OPACITY_MIN) as f32).clamp(0.0, 1.0);
    let knob_x = tr.left + (tr.right - tr.left) * frac;
    let knob_y = (tr.top + tr.bottom) * 0.5;
    let fill_rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: tr.left,
            top: tr.top,
            right: knob_x.max(tr.left + 6.0),
            bottom: tr.bottom,
        },
        radiusX: 3.0,
        radiusY: 3.0,
    };
    rt.FillRoundedRectangle(&fill_rr, b_accent);

    let knob = D2D1_ELLIPSE {
        point: D2D_POINT_2F { x: knob_x, y: knob_y },
        radiusX: 8.0,
        radiusY: 8.0,
    };
    rt.FillEllipse(&knob, b_white);
    rt.DrawEllipse(&knob, b_accent, 2.0, None);

    draw_str(
        rt,
        &d2d.font_val_right,
        &format!("{pct}%"),
        D2D_RECT_F { left: tr.right + 4.0, top: y + 18.0, right: r, bottom: y + 38.0 },
        b_accent,
    );

    rt.DrawLine(
        D2D_POINT_2F { x, y: y + 55.0 },
        D2D_POINT_2F { x: r, y: y + 55.0 },
        b_hair,
        1.0,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_segment_row(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    x: f32,
    r: f32,
    y: f32,
    title: &str,
    desc: &str,
    left_label: &str,
    right_label: &str,
    right_selected: bool,
    b_ink1: &ID2D1SolidColorBrush,
    b_ink2: &ID2D1SolidColorBrush,
    b_ink3: &ID2D1SolidColorBrush,
    b_hair: &ID2D1SolidColorBrush,
    b_track: &ID2D1SolidColorBrush,
    b_accent: &ID2D1SolidColorBrush,
    b_white: &ID2D1SolidColorBrush,
) {
    draw_str(rt, &d2d.font_bold, title, D2D_RECT_F { left: x, top: y + 6.0, right: r - 180.0, bottom: y + 26.0 }, b_ink1);
    draw_str(rt, &d2d.font_small, desc, D2D_RECT_F { left: x, top: y + 28.0, right: r - 180.0, bottom: y + 48.0 }, b_ink3);

    let seg_l = r - 168.0;
    let seg_t = y + 12.0;
    let seg_h = 30.0;
    let track = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: seg_l, top: seg_t, right: r, bottom: seg_t + seg_h },
        radiusX: UiRadius::CONTROL,
        radiusY: UiRadius::CONTROL,
    };
    rt.FillRoundedRectangle(&track, b_track);

    let active_rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: if right_selected { seg_l + 84.0 } else { seg_l + 2.0 },
            top: seg_t + 2.0,
            right: if right_selected { r - 2.0 } else { seg_l + 84.0 },
            bottom: seg_t + seg_h - 2.0,
        },
        radiusX: UiRadius::CONTROL_INNER,
        radiusY: UiRadius::CONTROL_INNER,
    };
    rt.FillRoundedRectangle(&active_rr, b_accent);

    draw_str(
        rt,
        &d2d.font_seg_center,
        left_label,
        D2D_RECT_F { left: seg_l + 2.0, top: seg_t, right: seg_l + 84.0, bottom: seg_t + seg_h },
        if !right_selected { b_white } else { b_ink2 },
    );
    draw_str(
        rt,
        &d2d.font_seg_center,
        right_label,
        D2D_RECT_F { left: seg_l + 84.0, top: seg_t, right: r - 2.0, bottom: seg_t + seg_h },
        if right_selected { b_white } else { b_ink2 },
    );

    rt.DrawLine(
        D2D_POINT_2F { x, y: y + 55.0 },
        D2D_POINT_2F { x: r, y: y + 55.0 },
        b_hair,
        1.0,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_switch_row(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    x: f32,
    r: f32,
    y: f32,
    title: &str,
    desc: &str,
    checked: bool,
    b_ink1: &ID2D1SolidColorBrush,
    b_ink3: &ID2D1SolidColorBrush,
    b_hair: &ID2D1SolidColorBrush,
    b_off: &ID2D1SolidColorBrush,
    b_on: &ID2D1SolidColorBrush,
    b_knob: &ID2D1SolidColorBrush,
) {
    draw_str(rt, &d2d.font_bold, title, D2D_RECT_F { left: x, top: y + 6.0, right: r - 56.0, bottom: y + 26.0 }, b_ink1);
    draw_str(rt, &d2d.font_small, desc, D2D_RECT_F { left: x, top: y + 28.0, right: r - 56.0, bottom: y + 48.0 }, b_ink3);

    let sx = r - 40.0;
    let sy = y + 16.0;
    let track = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: sx, top: sy, right: sx + 38.0, bottom: sy + 22.0 },
        radiusX: 11.0,
        radiusY: 11.0,
    };
    rt.FillRoundedRectangle(&track, if checked { b_on } else { b_off });
    let knob_x = if checked { sx + 27.0 } else { sx + 11.0 };
    rt.FillEllipse(
        &D2D1_ELLIPSE {
            point: D2D_POINT_2F { x: knob_x, y: sy + 11.0 },
            radiusX: 7.5,
            radiusY: 7.5,
        },
        b_knob,
    );

    rt.DrawLine(
        D2D_POINT_2F { x, y: y + 55.0 },
        D2D_POINT_2F { x: r, y: y + 55.0 },
        b_hair,
        1.0,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_value_row(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    x: f32,
    r: f32,
    y: f32,
    title: &str,
    desc: &str,
    value: &str,
    b_ink1: &ID2D1SolidColorBrush,
    b_ink3: &ID2D1SolidColorBrush,
    b_hair: &ID2D1SolidColorBrush,
    b_val: &ID2D1SolidColorBrush,
) {
    let measured_val_w = d2d
        .typo
        .measure_text_width(&d2d.font_val_right, value, 224.0)
        .ceil()
        .clamp(56.0, 224.0);
    let val_left = (r - measured_val_w - 6.0).max(x + 180.0);
    let text_right = (val_left - 14.0).max(x + 120.0);
    draw_str(
        rt,
        &d2d.font_bold,
        title,
        D2D_RECT_F {
            left: x,
            top: y + 6.0,
            right: text_right,
            bottom: y + 26.0,
        },
        b_ink1,
    );
    draw_str(
        rt,
        &d2d.font_small,
        desc,
        D2D_RECT_F {
            left: x,
            top: y + 28.0,
            right: text_right,
            bottom: y + 48.0,
        },
        b_ink3,
    );
    draw_str(
        rt,
        &d2d.font_val_right,
        value,
        D2D_RECT_F {
            left: val_left,
            top: y + 17.0,
            right: r,
            bottom: y + 39.0,
        },
        b_val,
    );
    rt.DrawLine(
        D2D_POINT_2F { x, y: y + 55.0 },
        D2D_POINT_2F { x: r, y: y + 55.0 },
        b_hair,
        1.0,
        None,
    );
}

unsafe fn draw_str(
    rt: &ID2D1HwndRenderTarget,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: D2D_RECT_F,
    brush: &ID2D1SolidColorBrush,
) {
    with_wide_scratch(text, |w| {
        rt.DrawText(
            w,
            fmt,
            &rect,
            brush,
            windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        );
    });
}

unsafe fn draw_card_row_chrome(
    rt: &ID2D1HwndRenderTarget,
    cx: f32,
    y: f32,
    cr: f32,
    _z: WidgetRowZones,
    _is_fixed: bool,
    _visible: bool,
    pal: &ThemePalette,
    _b_sel: &ID2D1SolidColorBrush,
) {
    let dark = pal.island_bg[0] < 0.5;
    let fill = if dark { [1.0, 1.0, 1.0, 0.035] } else { [0.972, 0.978, 0.988, 1.0] };
    let row_rect = D2D_RECT_F { left: cx, top: y + 1.0, right: cr, bottom: y + 39.0 };
    let rr = D2D1_ROUNDED_RECT { rect: row_rect, radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL };
    if let Some(b_bg) = mk_brush(rt, fill) {
        rt.FillRoundedRectangle(&rr, &b_bg);
    }
    if let Some(b_bd) = mk_brush(rt, pal.hairline) {
        rt.DrawRoundedRectangle(&rr, &b_bd, 1.0, None);
    }
}

unsafe fn draw_mini_switch(
    rt: &ID2D1HwndRenderTarget,
    z: WidgetRowZones,
    y: f32,
    visible: bool,
    pal: &ThemePalette,
    _b_sel: &ID2D1SolidColorBrush,
) {
    let sx = z.vis_l + (WIDGET_VIS_ZONE_W - 36.0) * 0.5;
    let sy = y + 10.0;
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: sx, top: sy, right: sx + 36.0, bottom: sy + 20.0 },
        radiusX: 10.0,
        radiusY: 10.0,
    };
    if let Some(b_sw) = mk_brush(rt, if visible { pal.accent } else { pal.row_selected }) {
        rt.FillRoundedRectangle(&rr, &b_sw);
    }
    if !visible {
        if let Some(b_bd) = mk_brush(rt, pal.hairline) {
            rt.DrawRoundedRectangle(&rr, &b_bd, 1.0, None);
        }
    }
    if let Some(b_k) = mk_brush(rt, [1.0, 1.0, 1.0, 1.0]) {
        let kx = if visible { sx + 25.0 } else { sx + 11.0 };
        rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: kx, y: sy + 10.0 }, radiusX: 7.0, radiusY: 7.0 }, &b_k);
    }
}

unsafe fn draw_row_buttons(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    z: WidgetRowZones,
    y: f32,
    show_edit: bool,
    show_del: bool,
    b_sel: &ID2D1SolidColorBrush,
    _b_ink1: &ID2D1SolidColorBrush,
    b_ink2: &ID2D1SolidColorBrush,
    pal: &ThemePalette,
) {
    if show_edit {
        let edit_rect = D2D_RECT_F { left: z.edit_l, top: y + 7.0, right: z.edit_l + WIDGET_BTN_W, bottom: y + 32.0 };
        if let Some(b_acc) = mk_brush(rt, pal.accent) {
            draw_str(rt, &d2d.font_seg_center, "编辑", edit_rect, &b_acc);
        }
    }
    if show_del {
        let del_rect = D2D_RECT_F { left: z.del_l, top: y + 7.0, right: z.right, bottom: y + 32.0 };
        let _ = b_sel;
        if let Some(bd) = mk_brush(rt, pal.status_danger) {
            draw_str(rt, &d2d.font_seg_center, "删除", del_rect, &bd);
        }
    } else {
        draw_str(rt, &d2d.font_seg_center, "内置", D2D_RECT_F { left: z.del_l, top: y + 7.0, right: z.right, bottom: y + 32.0 }, b_ink2);
    }
}

fn widget_kind_tint(kind: WidgetKind, dark: bool) -> ([f32; 4], [f32; 4]) {
    if dark {
        match kind {
            WidgetKind::Network => ([0.14, 0.25, 0.42, 0.45], [0.56, 0.78, 1.00, 1.0]),
            WidgetKind::SystemMonitor => ([0.20, 0.22, 0.46, 0.48], [0.68, 0.74, 1.00, 1.0]),
            WidgetKind::Weather => ([0.12, 0.28, 0.38, 0.48], [0.46, 0.84, 0.98, 1.0]),
            WidgetKind::StickyNote => ([0.36, 0.28, 0.12, 0.48], [0.98, 0.82, 0.42, 1.0]),
            WidgetKind::Text => ([0.22, 0.24, 0.29, 0.55], [0.84, 0.88, 0.96, 1.0]),
        }
    } else {
        match kind {
            WidgetKind::Network => ([0.90, 0.95, 1.00, 1.0], [0.11, 0.42, 0.82, 1.0]),
            WidgetKind::SystemMonitor => ([0.92, 0.93, 1.00, 1.0], [0.27, 0.31, 0.78, 1.0]),
            WidgetKind::Weather => ([0.89, 0.96, 0.99, 1.0], [0.06, 0.47, 0.67, 1.0]),
            WidgetKind::StickyNote => ([0.99, 0.95, 0.84, 1.0], [0.65, 0.42, 0.04, 1.0]),
            WidgetKind::Text => ([0.93, 0.95, 0.98, 1.0], [0.24, 0.30, 0.40, 1.0]),
        }
    }
}

unsafe fn draw_widget_kind_badge(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    x: f32,
    y: f32,
    kind: WidgetKind,
    dark: bool,
) {
    let (bg, fg) = widget_kind_tint(kind, dark);
    let rect = D2D_RECT_F {
        left: x,
        top: y,
        right: x + 42.0,
        bottom: y + 17.0,
    };
    if let Some(b_bg) = mk_brush(rt, bg) {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect, radiusX: 5.0, radiusY: 5.0 },
            &b_bg,
        );
    }
    if let Some(b_fg) = mk_brush(rt, fg) {
        draw_str(rt, &d2d.font_seg_center, kind.short_badge(), rect, &b_fg);
    }
}

fn widget_list_meta(w: &DesktopWidgetConfig) -> String {
    let layer = if w.layer == WidgetLayer::TopMost { "置顶" } else { "桌面层" };
    let through = if w.click_through { " · 穿透" } else { "" };
    match w.kind {
        WidgetKind::Text => {
            let n = w.body.chars().count();
            let el = if w.elements.is_empty() { String::new() } else { format!(" · {}个贴纸", w.elements.len()) };
            format!("正文 {n} 字{el} · {layer}{through}")
        }
        WidgetKind::Network => {
            let mut parts: Vec<String> = Vec::new();
            if w.has_speed_metrics() { parts.push("实时网速".into()); }
            if w.show_chart { parts.push(format!("曲线 {}", crate::platform_win::widget_card_view::chart_window_label(w.chart_window_secs))); }
            if w.show_traffic { parts.push(format!("流量 {}", crate::platform_win::widget_card_view::traffic_mode_badge(w))); }
            format!("{} · {layer}{through}", parts.join(" + "))
        }
        WidgetKind::Weather => {
            let city = if w.weather_city.trim().is_empty() { "自动定位" } else { w.weather_city.trim() };
            let unit = if w.weather_fahrenheit { "°F" } else { "°C" };
            let mut parts = vec![format!("{city} ({unit})")];
            if w.show_weather_details { parts.push("湿度/风速".into()); }
            if w.show_weather_forecast { parts.push("3日预报".into()); }
            format!("{} · {layer}{through}", parts.join(" · "))
        }
        WidgetKind::StickyNote => {
            let mut total_tasks = 0usize;
            let mut done_tasks = 0usize;
            for line in w.body.lines() {
                let t = line.trim_start();
                if t.starts_with("- [x] ") || t.starts_with("- [X] ") {
                    total_tasks += 1;
                    done_tasks += 1;
                } else if t.starts_with("- [ ] ") {
                    total_tasks += 1;
                }
            }
            if total_tasks > 0 {
                format!("待办 {done_tasks}/{total_tasks} · 支持桌面勾选 · {layer}{through}")
            } else {
                format!("便签 {} 字 · 双击编辑 · {layer}{through}", w.body.chars().count())
            }
        }
        WidgetKind::SystemMonitor => {
            let mut parts: Vec<&str> = Vec::new();
            if w.show_cpu { parts.push("CPU"); }
            if w.show_mem { parts.push("内存"); }
            if w.show_disk { parts.push("磁盘"); }
            if w.show_sys_chart { parts.push("实时曲线"); }
            let summary = if parts.is_empty() { "系统监测".to_string() } else { parts.join(" + ") };
            format!("{summary} · {layer}{through}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_controls_match_their_drawn_bounds_and_ignore_disabled_rows() {
        let mut cfg = TriggerConfig::default();
        let right = CLIENT_W_DIP as f32 - 28.0;
        for (idx, row) in TRIGGER_ROWS.iter().enumerate() {
            let y = TRIGGER_ROWS_START_Y + TRIGGER_ROW_H * idx as f32 + 25.0;
            assert_eq!(
                trigger_choice(&cfg, idx as isize, right, right - 1.0, y - 22.0),
                None
            );
            let opts = row.options(&cfg);
            for (i, (_, value)) in opts.iter().enumerate() {
                let x = right - CHOICES_WIDTH + row.cell_width(&cfg) * (i as f32 + 0.5);
                let choice = trigger_choice(&cfg, idx as isize, right, x, y).unwrap();
                assert_eq!(choice, *value);
                (row.apply)(&mut cfg, choice);
                assert_eq!((row.value)(&cfg), choice);
            }
            if idx == 0 {
                // After iterating all 4 modes, last mode is ShortcutOnly (!show_icon && !enabled)
                assert!(!cfg.enabled && !cfg.show_icon);
                // In hidden/shortcut-only mode, row 1 toggles show_edge_bar cleanly
                let r1_y = TRIGGER_ROWS_START_Y + TRIGGER_ROW_H + 25.0;
                let r1_x = right - CHOICES_WIDTH * 0.25;
                let bar_off = trigger_choice(&cfg, 1, right, r1_x, r1_y).unwrap();
                assert_eq!(bar_off, 0);
                (TRIGGER_ROWS[1].apply)(&mut cfg, bar_off);
                assert!(!cfg.show_edge_bar);
                // Dwell row (row 2) is disabled when !enabled
                let r2_y = TRIGGER_ROWS_START_Y + TRIGGER_ROW_H * 2.0 + 25.0;
                assert_eq!(trigger_choice(&cfg, 2, right, right - 20.0, r2_y), None);
                // Pill mode row (row 5) is disabled when !show_icon
                let r5_y = TRIGGER_ROWS_START_Y + TRIGGER_ROW_H * 5.0 + 25.0;
                assert_eq!(trigger_choice(&cfg, 5, right, right - 20.0, r5_y), None);
                // Switch back to ShowHover for remaining row checks
                (row.apply)(&mut cfg, 1);
            }
        }
    }

    #[test]
    fn opacity_slider_maps_track_edges_and_midpoint_cleanly() {
        let cr = CLIENT_W_DIP as f32 - 28.0;
        let tr = opacity_track_rect(cr, 174.0);
        assert_eq!(opacity_percent_from_x(cr, tr.left - 20.0), 40);
        assert_eq!(opacity_percent_from_x(cr, tr.left), 40);
        assert_eq!(opacity_percent_from_x(cr, (tr.left + tr.right) * 0.5), 70);
        assert_eq!(opacity_percent_from_x(cr, tr.right), 100);
        assert_eq!(opacity_percent_from_x(cr, tr.right + 40.0), 100);
    }

    #[test]
    fn hotkey_dropdown_hit_testing_matches_menu_geometry() {
        let cr = CLIENT_W_DIP as f32 - 28.0;
        for field in [HotkeyField::Open, HotkeyField::Pause] {
            let menu = hotkey_menu_rect(cr, field);
            let mid_x = (menu.left + menu.right) * 0.5;
            assert_eq!(hotkey_menu_item_at(cr, field, mid_x, menu.top - 1.0), None);
            let presets = hotkey_presets(field);
            for i in 0..presets.len() {
                let y = menu.top + HOTKEY_MENU_PAD_Y + (i as f32 + 0.5) * HOTKEY_MENU_ITEM_H;
                assert_eq!(hotkey_menu_item_at(cr, field, mid_x, y), Some(i));
            }
            assert_eq!(hotkey_menu_item_at(cr, field, mid_x, menu.bottom + 2.0), None);
            assert_eq!(presets.last().unwrap().1, HOTKEY_CUSTOM_SENTINEL);
        }
    }

    #[test]
    fn card_rows_per_page_scales_with_window_height() {
        assert!(card_rows_per_page(600.0) >= 5);
        assert!(card_rows_per_page(900.0) > card_rows_per_page(520.0));
        assert!(card_rows_per_page(1400.0) <= 12);
    }

    #[test]
    fn fixed_card_row_has_no_delete_action_and_switches_work() {
        let cr = CLIENT_W_DIP as f32 - 28.0;
        let fy = FIXED_ROW_Y + 20.0;
        let z = widget_row_zones(cr);
        assert_eq!(classify_widget_list_click(cr, 600.0, fy, (z.vis_l + z.edit_l) * 0.5, 3, 0), WidgetListClick::ToggleFixedVisible);
        assert_eq!(classify_widget_list_click(cr, 600.0, fy, (z.edit_l + z.del_l) * 0.5, 3, 0), WidgetListClick::OpenFixedDetail);
        assert_eq!(classify_widget_list_click(cr, 600.0, fy, (z.del_l + z.right) * 0.5, 3, 0), WidgetListClick::None);
    }

    #[test]
    fn text_card_rows_and_add_button_dispatch_correctly() {
        let cr = CLIENT_W_DIP as f32 - 28.0;
        let cx = SIDEBAR_W + 24.0;
        let z = widget_row_zones(cr);
        let cy = CUSTOM_LIST_Y + 20.0;
        assert_eq!(classify_widget_list_click(cr, 600.0, cy, (z.del_l + z.right) * 0.5, 3, 0), WidgetListClick::DeleteCard(0));
        assert_eq!(classify_widget_list_click(cr, 600.0, cy, (z.edit_l + z.del_l) * 0.5, 3, 0), WidgetListClick::OpenCardDetail(0));
        assert_eq!(classify_widget_list_click(cr, 600.0, cy, (z.vis_l + z.edit_l) * 0.5, 3, 0), WidgetListClick::ToggleCardVisible(0));
        for (kind, _, rect) in quick_add_card_rects(cx, cr) {
            let mid_x = (rect.left + rect.right) * 0.5;
            let mid_y = (rect.top + rect.bottom) * 0.5;
            assert_eq!(classify_widget_list_click(cr, 600.0, mid_y, mid_x, 0, 0), WidgetListClick::AddCard(kind));
        }
        assert_eq!(classify_widget_list_click(cr, 600.0, 90.0, 300.0, 0, 0), WidgetListClick::ToggleGlobal);
    }

    #[test]
    fn widget_list_meta_summarizes_cards() {
        let net = DesktopWidgetConfig::for_kind(WidgetKind::Network, 0);
        assert!(widget_list_meta(&net).contains("实时网速"));
        let mut text = DesktopWidgetConfig::for_kind(WidgetKind::Text, 0);
        text.elements.push(Default::default());
        assert!(widget_list_meta(&text).contains("贴纸"));
        let weather = DesktopWidgetConfig::for_kind(WidgetKind::Weather, 0);
        assert!(widget_list_meta(&weather).contains("自动定位"));
        let sticky = DesktopWidgetConfig::for_kind(WidgetKind::StickyNote, 0);
        assert!(widget_list_meta(&sticky).contains("待办"));
        let sys = DesktopWidgetConfig::for_kind(WidgetKind::SystemMonitor, 0);
        assert!(widget_list_meta(&sys).contains("CPU"));
    }
}
