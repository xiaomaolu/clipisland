use crate::i18n::ZH;
use crate::kubai_icons::KubaiIcon;
use crate::platform_win::d2d_kit;
use crate::platform_win::dwm::{apply_window_material, is_system_dark_mode};
use crate::platform_win::hotkey::{format_hotkey_from_vk, HotkeyRegistrationStatus};
use crate::platform_win::icons;
pub use crate::platform_win::messages::{
    WM_SETTINGS_ACTION_APPLY_UPDATE, WM_SETTINGS_ACTION_CHECK_UPDATE,
    WM_SETTINGS_ACTION_CLEAR_EXECUTE, WM_SETTINGS_ACTION_CLEAR_PREVIEW,
    WM_SETTINGS_ACTION_CLEAR_THUMBS, WM_SETTINGS_ACTION_EXPORT_CSV,
    WM_SETTINGS_ACTION_FILE_SEARCH, WM_SETTINGS_ACTION_OPEN_RELEASES,
    WM_SETTINGS_ACTION_OPEN_TRIGGER_OVERLAY, WM_SETTINGS_ACTION_PICK_POPUP,
    WM_SETTINGS_ACTION_REBUILD_FTS, WM_SETTINGS_ACTION_RESET_ZONES,
    WM_SETTINGS_ACTION_RESTORE_DESKTOP_ICONS, WM_SETTINGS_ACTION_TEST_NOTIFICATION,
    WM_SETTINGS_APPLIED, WM_SETTINGS_HOTKEY_RECORDING,
};
use crate::platform_win::popup_blocker::PopupBlockerWorker;
use crate::platform_win::shell_icons::{self, WM_SHELL_ICON_READY};
use crate::platform_win::typography::{with_wide_scratch, TypographyContext};
use crate::platform_win::notes_view;
use crate::platform_win::widget_detail_view::{self, WM_WIDGET_DETAIL_ACTION};
use crate::platform_win::zone_editor_view::{self, WM_ZONE_EDITOR_ACTION};
use crate::ui_model::{format_bytes, friendly_app_name, ThemePalette, UiRadius};
use clipisland_core::calendar::format_local_hhmm;
use clipisland_core::config::{
    AppConfig, IslandPillMode, LayoutMode, NotificationAppFilterMode, ThemeMode, TriggerConfig,
    EDGE_BAR_MAX_HEIGHT, EDGE_BAR_MAX_WIDTH, EDGE_BAR_MIN_HEIGHT, EDGE_BAR_MIN_WIDTH,
};
use clipisland_core::desktop_zones::DesktopZonesConfig;
use clipisland_core::file_search::FileSearchStatus;
use clipisland_core::model::{
    ClearFilter, ClearPreview, ClearSourceFilter, ClearTimePreset, ClearTypeFilter, PerfSnapshot,
    SourceAppStat,
};
use clipisland_core::notifications::NotificationListenerStatus;
use clipisland_core::updater::{UpdateState, CURRENT_VERSION};
use clipisland_core::widgets::{
    parse_hex_color, DesktopWidgetConfig, WidgetKind, WidgetLayer, MAX_DESKTOP_WIDGETS,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use windows::core::{w, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
    ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_BACK,
    VK_CONTROL, VK_DELETE, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos, IsIconic,
    KillTimer, LoadCursorW, LoadIconW, PostMessageW, RegisterClassW, SendMessageW,
    SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW, ICON_BIG,
    ICON_SMALL, IDC_ARROW, MINMAXINFO, SWP_NOACTIVATE, SWP_NOZORDER, SW_RESTORE, SW_SHOW,
    WINDOW_EX_STYLE, WA_INACTIVE, WM_ACTIVATE, WM_CAPTURECHANGED, WM_CLOSE, WM_DESTROY,
    WM_DPICHANGED, WM_ERASEBKGND,
    WM_GETMINMAXINFO, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_PAINT, WM_SETICON, WM_SIZE, WM_SYSKEYDOWN, WM_TIMER, WNDCLASSW, WS_CAPTION,
    WS_CLIPCHILDREN, WS_EX_APPWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
    WS_THICKFRAME,
};

const TIMER_CLEAR_CONFIRM: usize = 9001;

/// Logical DIP client dimensions (scaled by Per-Monitor V2 DPI and freely resizable down to 380×420).
const CLIENT_W_DIP: i32 = 760;
const CLIENT_H_DIP: i32 = 640;
const MIN_CLIENT_W_DIP: i32 = 380;
const MIN_CLIENT_H_DIP: i32 = 420;
const SIDEBAR_W: f32 = 166.0;
const COMPACT_RAIL_W: f32 = 52.0;
const NARROW_TOP_BAR_H: f32 = 44.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SettingsViewport {
    /// >= 680 DIP: full 166px sidebar + spacious content
    Wide,
    /// 480..679 DIP: 52px icon-only rail + content
    Compact,
    /// < 480 DIP: 44px top horizontal icon bar + full-width content
    Narrow,
}

#[derive(Clone, Copy, Debug)]
struct SettingsLayoutMetrics {
    viewport: SettingsViewport,
    nav_w: f32,
    top_bar_h: f32,
    cx: f32,
    cr: f32,
}

fn compute_settings_layout(win_w: f32) -> SettingsLayoutMetrics {
    let w = win_w.max(MIN_CLIENT_W_DIP as f32);
    if w >= 680.0 {
        SettingsLayoutMetrics {
            viewport: SettingsViewport::Wide,
            nav_w: SIDEBAR_W,
            top_bar_h: 0.0,
            cx: SIDEBAR_W + 24.0,
            cr: (w - 28.0).max(SIDEBAR_W + 220.0),
        }
    } else if w >= 480.0 {
        SettingsLayoutMetrics {
            viewport: SettingsViewport::Compact,
            nav_w: COMPACT_RAIL_W,
            top_bar_h: 0.0,
            cx: COMPACT_RAIL_W + 16.0,
            cr: (w - 16.0).max(COMPACT_RAIL_W + 220.0),
        }
    } else {
        SettingsLayoutMetrics {
            viewport: SettingsViewport::Narrow,
            nav_w: 0.0,
            top_bar_h: NARROW_TOP_BAR_H,
            cx: 14.0,
            cr: (w - 14.0).max(240.0),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SettingsTab {
    Trigger,
    Shortcuts,
    Appearance,
    DesktopZones,
    DesktopWidgets,
    Notes,
    FileSearch,
    Notifications,
    PopupBlocker,
    Storage,
    Privacy,
    Perf,
    About,
}

const ALL_TABS_ORDERED: [SettingsTab; 13] = [
    SettingsTab::Appearance,
    SettingsTab::Trigger,
    SettingsTab::Shortcuts,
    SettingsTab::DesktopWidgets,
    SettingsTab::Notes,
    SettingsTab::DesktopZones,
    SettingsTab::FileSearch,
    SettingsTab::Notifications,
    SettingsTab::PopupBlocker,
    SettingsTab::Storage,
    SettingsTab::Privacy,
    SettingsTab::Perf,
    SettingsTab::About,
];

const SIDEBAR_GROUPS: [(&str, &[SettingsTab]); 3] = [
    (
        ZH.grp_basic,
        &[SettingsTab::Appearance, SettingsTab::Trigger, SettingsTab::Shortcuts],
    ),
    (
        ZH.grp_desktop,
        &[
            SettingsTab::DesktopWidgets,
            SettingsTab::Notes,
            SettingsTab::DesktopZones,
            SettingsTab::FileSearch,
            SettingsTab::Notifications,
            SettingsTab::PopupBlocker,
        ],
    ),
    (
        ZH.grp_system,
        &[SettingsTab::Storage, SettingsTab::Privacy, SettingsTab::Perf, SettingsTab::About],
    ),
];

const SIDEBAR_GROUP_HEADER_H: f32 = 16.0;
const SIDEBAR_ITEM_H: f32 = 29.0;
const SIDEBAR_GROUP_GAP: f32 = 11.0;

fn tab_content_height(tab: SettingsTab) -> f32 {
    match tab {
        SettingsTab::Trigger => 540.0,
        SettingsTab::Shortcuts => 542.0,
        SettingsTab::Appearance => 380.0,
        SettingsTab::DesktopWidgets => 560.0,
        SettingsTab::Notes => 520.0,
        SettingsTab::DesktopZones => 530.0,
        SettingsTab::FileSearch => 468.0,
        SettingsTab::Notifications => 490.0,
        SettingsTab::PopupBlocker => 580.0,
        SettingsTab::Storage => 560.0,
        SettingsTab::Privacy => 320.0,
        SettingsTab::Perf => 370.0,
        SettingsTab::About => 460.0,
    }
}

const FILE_SEARCH_DRIVES_HEADER_Y: f32 = 352.0;
const FILE_SEARCH_DRIVE_PILLS_Y: f32 = 400.0;

fn file_search_drive_list(status: &FileSearchStatus, excluded: &[char]) -> Vec<char> {
    let mut drives: Vec<char> = status
        .available_volumes
        .iter()
        .chain(status.volumes.iter())
        .chain(excluded.iter())
        .copied()
        .filter(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    drives.sort_unstable();
    drives.dedup();
    drives
}

fn file_search_drive_pill_rects(cx: f32, cr: f32, drives: &[char]) -> Vec<(char, D2D_RECT_F)> {
    const PILL_W: f32 = 60.0;
    const PILL_H: f32 = 28.0;
    const GAP: f32 = 8.0;
    let mut out = Vec::with_capacity(drives.len());
    let mut x = cx;
    let mut y = FILE_SEARCH_DRIVE_PILLS_Y;
    for &d in drives {
        if x > cx && x + PILL_W > cr {
            x = cx;
            y += PILL_H + GAP;
        }
        out.push((
            d,
            D2D_RECT_F {
                left: x,
                top: y,
                right: x + PILL_W,
                bottom: y + PILL_H,
            },
        ));
        x += PILL_W + GAP;
    }
    out
}

const NOTIF_FILTER_HEADER_Y: f32 = 468.0;
const NOTIF_MODE_TOP: f32 = 496.0;
const NOTIF_MODE_H: f32 = 30.0;
const NOTIF_APPS_GRID_TOP: f32 = 538.0;
const NOTIF_APPS_ROW_H: f32 = 36.0;
const NOTIF_APPS_COL_GAP: f32 = 8.0;
const NOTIF_APPS_ROW_GAP: f32 = 6.0;
const NOTIF_APPS_STRIDE_Y: f32 = NOTIF_APPS_ROW_H + NOTIF_APPS_ROW_GAP;

fn tab_content_height_for(tab: SettingsTab, cfg: &AppConfig) -> f32 {
    if tab == SettingsTab::Trigger && edge_bar_style_visible(&cfg.trigger) {
        690.0
    } else if tab == SettingsTab::Notifications {
        let count = notification_known_apps(cfg).len();
        let rows = count.div_ceil(2).max(1) as f32;
        (NOTIF_APPS_GRID_TOP + rows * NOTIF_APPS_STRIDE_Y + 24.0).max(580.0)
    } else if tab == SettingsTab::PopupBlocker {
        let rules_n = cfg.popup_blocker.rules.len().min(8) as f32;
        let rules_h = if rules_n == 0.0 { 36.0 } else { rules_n * 34.0 };
        let log_n = PopupBlockerWorker::recent_log_len().min(6) as f32;
        let log_h = if log_n == 0.0 { 32.0 } else { log_n * 32.0 };
        (320.0 + rules_h + 44.0 + log_h + 24.0).max(520.0)
    } else {
        tab_content_height(tab)
    }
}

#[allow(dead_code)]
fn max_scroll_for_tab(tab: SettingsTab, win_h: f32, top_bar_h: f32) -> f32 {
    let visible_h = (win_h - top_bar_h).max(160.0);
    (tab_content_height(tab) - visible_h).max(0.0)
}

fn max_scroll_for_tab_cfg(tab: SettingsTab, cfg: &AppConfig, win_h: f32, top_bar_h: f32) -> f32 {
    let visible_h = (win_h - top_bar_h).max(160.0);
    (tab_content_height_for(tab, cfg) - visible_h).max(0.0)
}

fn sidebar_layout() -> (Vec<(&'static str, f32)>, Vec<(SettingsTab, D2D_RECT_F)>) {
    let mut headers = Vec::with_capacity(SIDEBAR_GROUPS.len());
    let mut items = Vec::with_capacity(10);
    let mut y = 46.0f32;
    for (gi, (title, tabs)) in SIDEBAR_GROUPS.iter().enumerate() {
        if gi > 0 {
            y += SIDEBAR_GROUP_GAP;
        }
        headers.push((*title, y));
        y += SIDEBAR_GROUP_HEADER_H + 3.0;
        for &tab in *tabs {
            items.push((
                tab,
                D2D_RECT_F {
                    left: 10.0,
                    top: y,
                    right: SIDEBAR_W - 10.0,
                    bottom: y + 27.0,
                },
            ));
            y += SIDEBAR_ITEM_H;
        }
    }
    (headers, items)
}

fn compact_rail_items() -> Vec<(SettingsTab, D2D_RECT_F)> {
    let mut items = Vec::with_capacity(10);
    let mut y = 48.0f32;
    for &tab in &ALL_TABS_ORDERED {
        items.push((
            tab,
            D2D_RECT_F {
                left: 8.0,
                top: y,
                right: COMPACT_RAIL_W - 8.0,
                bottom: y + 32.0,
            },
        ));
        y += 36.0;
    }
    items
}

fn narrow_top_bar_items(win_w: f32) -> Vec<(SettingsTab, D2D_RECT_F)> {
    let n = ALL_TABS_ORDERED.len() as f32;
    let pad = 8.0;
    let cell_w = (win_w - pad * 2.0) / (n + 1.0);
    ALL_TABS_ORDERED
        .iter()
        .enumerate()
        .map(|(i, &tab)| {
            let l = pad + (i + 1) as f32 * cell_w + 2.0;
            (
                tab,
                D2D_RECT_F {
                    left: l,
                    top: 6.0,
                    right: l + cell_w - 4.0,
                    bottom: NARROW_TOP_BAR_H - 6.0,
                },
            )
        })
        .collect()
}

fn nav_tab_at(win_w: f32, x: f32, y: f32) -> Option<SettingsTab> {
    let layout = compute_settings_layout(win_w);
    match layout.viewport {
        SettingsViewport::Wide => {
            if x >= layout.nav_w {
                return None;
            }
            let (_, items) = sidebar_layout();
            items
                .into_iter()
                .find(|(_, r)| y >= r.top && y <= r.bottom + 2.0)
                .map(|(tab, _)| tab)
        }
        SettingsViewport::Compact => {
            if x >= layout.nav_w {
                return None;
            }
            compact_rail_items()
                .into_iter()
                .find(|(_, r)| y >= r.top && y <= r.bottom + 2.0)
                .map(|(tab, _)| tab)
        }
        SettingsViewport::Narrow => {
            if y >= layout.top_bar_h {
                return None;
            }
            narrow_top_bar_items(win_w)
                .into_iter()
                .find(|(_, r)| x >= r.left && x <= r.right && y >= r.top && y <= r.bottom)
                .map(|(tab, _)| tab)
        }
    }
}

impl SettingsTab {
    fn label(&self) -> &'static str {
        match self {
            SettingsTab::Trigger => ZH.tab_trigger,
            SettingsTab::Shortcuts => ZH.tab_shortcuts,
            SettingsTab::Appearance => ZH.tab_appearance,
            SettingsTab::DesktopZones => ZH.tab_zones,
            SettingsTab::DesktopWidgets => ZH.tab_widgets,
            SettingsTab::Notes => "便签",
            SettingsTab::FileSearch => "文件搜索",
            SettingsTab::Notifications => ZH.tab_notifications,
            SettingsTab::PopupBlocker => "弹窗拦截",
            SettingsTab::Storage => ZH.tab_storage,
            SettingsTab::Privacy => ZH.tab_privacy,
            SettingsTab::Perf => ZH.tab_perf,
            SettingsTab::About => ZH.tab_about,
        }
    }

    fn icon(&self) -> KubaiIcon {
        match self {
            SettingsTab::Trigger => KubaiIcon::LayoutPanelTop,
            SettingsTab::Shortcuts => KubaiIcon::Keyboard,
            SettingsTab::Appearance => KubaiIcon::Palette,
            SettingsTab::DesktopZones => KubaiIcon::Folder,
            SettingsTab::DesktopWidgets => KubaiIcon::ListChecks,
            SettingsTab::Notes => KubaiIcon::FileText,
            SettingsTab::FileSearch => KubaiIcon::Search,
            SettingsTab::Notifications => KubaiIcon::Bell,
            SettingsTab::PopupBlocker => KubaiIcon::ShieldCheck,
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
/// Minimal Desktop-Widget list layout inside the settings page (logical DIPs).
const QUICK_ADD_TOP: f32 = 82.0;
const QUICK_ADD_BOTTOM: f32 = 136.0;
const FIXED_ROW_Y: f32 = 172.0;
const CUSTOM_ROW_H: f32 = 50.0;
const CUSTOM_LIST_Y: f32 = FIXED_ROW_Y + CUSTOM_ROW_H;

fn widget_global_switch_rect(cr: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: cr - 116.0,
        top: 14.0,
        right: cr,
        bottom: 44.0,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WidgetLaunch {
    /// Keep the tab chosen by the caller (used by non-widget settings entry points).
    KeepTab,
    List,
    NewCard(WidgetKind),
    EditNetwork,
    EditCard(usize),
}

struct QuickAddSpec {
    kind: WidgetKind,
    title: &'static str,
    subtitle: &'static str,
    icon: KubaiIcon,
}

const QUICK_ADD_SPECS: [QuickAddSpec; 5] = [
    QuickAddSpec {
        kind: WidgetKind::Calendar,
        title: "日历卡",
        subtitle: "本地时间轴与日标记",
        icon: KubaiIcon::Calendar,
    },
    QuickAddSpec {
        kind: WidgetKind::SystemMonitor,
        title: "监测卡",
        subtitle: "CPU · 内存曲线",
        icon: KubaiIcon::Activity,
    },
    QuickAddSpec {
        kind: WidgetKind::Weather,
        title: "天气卡",
        subtitle: "温度与 3 日预报",
        icon: KubaiIcon::CloudDownload,
    },
    QuickAddSpec {
        kind: WidgetKind::StickyNote,
        title: "便签卡",
        subtitle: "桌面可勾选待办",
        icon: KubaiIcon::ListChecks,
    },
    QuickAddSpec {
        kind: WidgetKind::Text,
        title: "文字卡",
        subtitle: "标语与装饰贴纸",
        icon: KubaiIcon::AlignLeft,
    },
];

fn quick_add_card_rects(cx: f32, cr: f32) -> [(WidgetKind, D2D_RECT_F); 5] {
    let gap = 7.0;
    let total_w = (cr - cx).max(240.0);
    let btn_w = (total_w - gap * 4.0) / 5.0;
    let mut out = [(
        WidgetKind::Text,
        D2D_RECT_F { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 },
    ); 5];
    for (i, spec) in QUICK_ADD_SPECS.iter().enumerate() {
        let l = cx + i as f32 * (btn_w + gap);
        out[i] = (
            spec.kind,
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

/// Hit-zone geometry shared by the unified card list rows: `[row body | hover Trash | toggle | chevron]`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct WidgetRowZones {
    del_l: f32,
    del_r: f32,
    vis_l: f32,
    vis_r: f32,
    chev_l: f32,
    right: f32,
}

fn widget_row_zones(cr: f32) -> WidgetRowZones {
    let chev_l = cr - 22.0;
    let vis_r = chev_l - 6.0;
    let vis_l = vis_r - 38.0;
    let del_r = vis_l - 8.0;
    let del_l = del_r - 28.0;
    WidgetRowZones { del_l, del_r, vis_l, vis_r, chev_l, right: cr }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WidgetListHover {
    QuickAdd(WidgetKind),
    FixedRow,
    UserRow(usize),
    UserRowDelete(usize),
}

fn classify_widget_list_hover(
    cx: f32,
    cr: f32,
    win_h: f32,
    y: f32,
    x: f32,
    cards_len: usize,
    page: usize,
) -> Option<WidgetListHover> {
    if x < cx || x > cr {
        return None;
    }
    if (QUICK_ADD_TOP..=QUICK_ADD_BOTTOM).contains(&y) {
        for (kind, rect) in quick_add_card_rects(cx, cr) {
            if x >= rect.left && x <= rect.right {
                return Some(WidgetListHover::QuickAdd(kind));
            }
        }
        return None;
    }
    if y >= FIXED_ROW_Y && y < FIXED_ROW_Y + CUSTOM_ROW_H {
        return Some(WidgetListHover::FixedRow);
    }
    let rpp = card_rows_per_page(win_h);
    if y >= CUSTOM_LIST_Y && y < CUSTOM_LIST_Y + CUSTOM_ROW_H * rpp as f32 {
        let row = ((y - CUSTOM_LIST_Y) / CUSTOM_ROW_H).floor() as usize;
        let pages = cards_len.div_ceil(rpp).max(1);
        let idx = page.min(pages - 1) * rpp + row;
        if idx < cards_len {
            let z = widget_row_zones(cr);
            if x >= z.del_l && x <= z.del_r {
                return Some(WidgetListHover::UserRowDelete(idx));
            }
            return Some(WidgetListHover::UserRow(idx));
        }
    }
    None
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

fn classify_widget_list_click(cx: f32, cr: f32, win_h: f32, y: f32, x: f32, cards_len: usize, page: usize) -> WidgetListClick {
    let rpp = card_rows_per_page(win_h);
    if rect_contains(widget_global_switch_rect(cr), x, y) {
        return WidgetListClick::ToggleGlobal;
    }
    if (QUICK_ADD_TOP - 2.0..=QUICK_ADD_BOTTOM + 2.0).contains(&y) {
        for (kind, rect) in quick_add_card_rects(cx, cr) {
            if x >= rect.left && x <= rect.right {
                return WidgetListClick::AddCard(kind);
            }
        }
        return WidgetListClick::None;
    }
    let z = widget_row_zones(cr);
    if y >= FIXED_ROW_Y && y < FIXED_ROW_Y + CUSTOM_ROW_H {
        if x >= z.vis_l && x <= z.vis_r {
            return WidgetListClick::ToggleFixedVisible;
        }
        if x >= cx && x <= z.right {
            return WidgetListClick::OpenFixedDetail;
        }
        return WidgetListClick::None;
    }
    if y >= CUSTOM_LIST_Y && y < CUSTOM_LIST_Y + CUSTOM_ROW_H * rpp as f32 {
        let row = ((y - CUSTOM_LIST_Y) / CUSTOM_ROW_H).floor() as usize;
        let pages = cards_len.div_ceil(rpp).max(1);
        let idx = page.min(pages - 1) * rpp + row;
        if idx < cards_len {
            if x >= z.del_l && x <= z.del_r {
                return WidgetListClick::DeleteCard(idx);
            }
            if x >= z.vis_l && x <= z.vis_r {
                return WidgetListClick::ToggleCardVisible(idx);
            }
            if x >= cx && x <= z.right {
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
    FileSearch,
    QuickNote,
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

const FILE_SEARCH_HOTKEY_PRESETS: [(&str, &str); 6] = [
    ("Ctrl+Alt+F（推荐）", "Ctrl+Alt+F"),
    ("Alt+Shift+F", "Alt+Shift+F"),
    ("Ctrl+Shift+F", "Ctrl+Shift+F"),
    ("Alt+F", "Alt+F"),
    ("禁用", "Off"),
    ("自定义按键…", HOTKEY_CUSTOM_SENTINEL),
];

const QUICK_NOTE_PRESETS: [(&str, &str); 4] = [
    ("Ctrl+Alt+N", "Ctrl+Alt+N"),
    ("Alt+Shift+N", "Alt+Shift+N"),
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
        HotkeyField::FileSearch => &FILE_SEARCH_HOTKEY_PRESETS,
        HotkeyField::QuickNote => &QUICK_NOTE_PRESETS,
    }
}

fn hotkey_row_y(field: HotkeyField) -> f32 {
    match field {
        HotkeyField::Open => 62.0,
        HotkeyField::Pause => 118.0,
        HotkeyField::FileSearch => 174.0,
        HotkeyField::QuickNote => 230.0,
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
const EDGE_BAR_CHOICES: &[(&str, i32)] = &[("提示条 · 动效", 1), ("完全无痕", 0)];
const EDGE_BAR_COLOR_PRESETS: &[(&str, &str)] = &[
    ("#3D91FF", "电光蓝"),
    ("#06B6D4", "冰川青"),
    ("#10B981", "翡翠绿"),
    ("#F59E0B", "琥珀金"),
    ("#F43F5E", "珊瑚红"),
    ("#8B5CF6", "极光紫"),
    ("#94A3B8", "银曜灰"),
];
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
                "隐藏态顶边光条 · 悬停光晕与进度动效"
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

#[inline]
fn edge_bar_style_visible(cfg: &TriggerConfig) -> bool {
    !cfg.show_icon && cfg.show_edge_bar
}

const EDGE_BAR_WIDTH_ROW_Y: f32 = TRIGGER_ROWS_START_Y + 2.0 * TRIGGER_ROW_H;
const EDGE_BAR_HEIGHT_ROW_Y: f32 = TRIGGER_ROWS_START_Y + 3.0 * TRIGGER_ROW_H;
const EDGE_BAR_COLOR_ROW_Y: f32 = TRIGGER_ROWS_START_Y + 4.0 * TRIGGER_ROW_H;
const EDGE_BAR_SLIDER_VAL_W: f32 = 54.0;

fn trigger_row_y(cfg: &TriggerConfig, row_idx: usize) -> f32 {
    let extra = if row_idx >= 2 && edge_bar_style_visible(cfg) {
        3.0 * TRIGGER_ROW_H
    } else {
        0.0
    };
    TRIGGER_ROWS_START_Y + row_idx as f32 * TRIGGER_ROW_H + extra
}

fn trigger_row_at_y(cfg: &TriggerConfig, y: f32) -> Option<isize> {
    (0..TRIGGER_ROWS.len())
        .find(|&idx| {
            let ry = trigger_row_y(cfg, idx);
            y >= ry && y < ry + TRIGGER_ROW_H
        })
        .map(|idx| idx as isize)
}

fn edge_bar_slider_track_rect(cr: f32, row_y: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: cr - CHOICES_WIDTH + 6.0,
        top: row_y + 22.0,
        right: cr - EDGE_BAR_SLIDER_VAL_W,
        bottom: row_y + 28.0,
    }
}

fn edge_bar_slider_hit_rect(cr: f32, row_y: f32) -> D2D_RECT_F {
    let tr = edge_bar_slider_track_rect(cr, row_y);
    D2D_RECT_F {
        left: tr.left - 10.0,
        top: row_y + 6.0,
        right: tr.right + 10.0,
        bottom: row_y + 44.0,
    }
}

fn edge_bar_width_from_x(cr: f32, x: f32) -> i32 {
    let tr = edge_bar_slider_track_rect(cr, EDGE_BAR_WIDTH_ROW_Y);
    let t = ((x - tr.left) / (tr.right - tr.left).max(1.0)).clamp(0.0, 1.0);
    let v = EDGE_BAR_MIN_WIDTH as f32 + t * (EDGE_BAR_MAX_WIDTH - EDGE_BAR_MIN_WIDTH) as f32;
    (v.round() as i32).clamp(EDGE_BAR_MIN_WIDTH, EDGE_BAR_MAX_WIDTH)
}

fn edge_bar_height_from_x(cr: f32, x: f32) -> i32 {
    let tr = edge_bar_slider_track_rect(cr, EDGE_BAR_HEIGHT_ROW_Y);
    let t = ((x - tr.left) / (tr.right - tr.left).max(1.0)).clamp(0.0, 1.0);
    let v = EDGE_BAR_MIN_HEIGHT as f32 + t * (EDGE_BAR_MAX_HEIGHT - EDGE_BAR_MIN_HEIGHT) as f32;
    (v.round() as i32).clamp(EDGE_BAR_MIN_HEIGHT, EDGE_BAR_MAX_HEIGHT)
}

fn edge_bar_swatch_center(cr: f32, idx: usize) -> (f32, f32) {
    let start_x = cr - CHOICES_WIDTH + 12.0;
    (start_x + idx as f32 * 31.5, EDGE_BAR_COLOR_ROW_Y + 25.0)
}

fn edge_bar_custom_color_btn_rect(cr: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: cr - 74.0,
        top: EDGE_BAR_COLOR_ROW_Y + 11.0,
        right: cr,
        bottom: EDGE_BAR_COLOR_ROW_Y + 39.0,
    }
}

fn edge_bar_preset_at(cr: f32, x: f32, y: f32) -> Option<&'static str> {
    for (i, &(hex, _)) in EDGE_BAR_COLOR_PRESETS.iter().enumerate() {
        let (sx, sy) = edge_bar_swatch_center(cr, i);
        let dx = x - sx;
        let dy = y - sy;
        if dx * dx + dy * dy <= 13.5 * 13.5 {
            return Some(hex);
        }
    }
    None
}

fn pick_edge_bar_color_hex(hwnd: HWND, current: &str) -> Option<String> {
    let dark = SETTINGS_WIN.with(|slot| {
        slot.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().map(|s| resolve_dark(&s.config)))
            .unwrap_or_else(is_system_dark_mode)
    });
    crate::platform_win::color_picker::pick_color_modal(hwnd, current, dark)
}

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
    if row < 0 {
        return None;
    }
    let option = TRIGGER_ROWS.get(row as usize)?;
    let offset = x - (right - CHOICES_WIDTH);
    let dy = y - trigger_row_y(cfg, row as usize);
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

const ABOUT_CARD_BOTTOM: f32 = 222.0;
const ABOUT_BTN_TOP: f32 = 174.0;
const ABOUT_BTN_BOTTOM: f32 = 206.0;
const ABOUT_AUTOCHECK_Y: f32 = 240.0;
const ABOUT_SAFETY_Y: f32 = 296.0;
const ABOUT_REPO_Y: f32 = 352.0;

// Storage tab & flat "清理历史" precision-clear card geometry (shared by paint, hit-testing, and tests).
const STORAGE_ROW_TOP: f32 = 58.0;
const STORAGE_ROW_H: f32 = 44.0;
const CLEAR_CARD_TOP: f32 = 248.0;
const CLEAR_CARD_HEADER_BOTTOM: f32 = 284.0;
const CLEAR_TIME_TOP: f32 = 296.0;
const CLEAR_TIME_H: f32 = 30.0;
const CLEAR_TYPE_TOP: f32 = 336.0;
const CLEAR_TYPE_H: f32 = 30.0;
const CLEAR_SOURCE_TOP: f32 = 376.0;
const CLEAR_SOURCE_H: f32 = 34.0;
const CLEAR_PROTECT_TOP: f32 = 420.0;
const CLEAR_PROTECT_H: f32 = 32.0;
const CLEAR_FOOTER_DIV_Y: f32 = 462.0;
const CLEAR_FOOTER_BTN_TOP: f32 = 474.0;
const CLEAR_FOOTER_BTN_H: f32 = 32.0;
const CLEAR_FEEDBACK_TOP: f32 = 514.0;
const CLEAR_CARD_BOTTOM: f32 = 544.0;
const CLEAR_LABEL_W: f32 = 46.0;
const CLEAR_SOURCE_MENU_ITEM_H: f32 = 32.0;
const CLEAR_SOURCE_MENU_MAX_ROWS: usize = 6;

/// Interactive filter draft inside Settings → Storage → 清理历史.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClearDraftFilter {
    pub time: ClearTimePreset,
    pub type_filter: ClearTypeFilter,
    pub source: ClearSourceFilter,
    pub protect_pinned_fav: bool,
}

impl Default for ClearDraftFilter {
    fn default() -> Self {
        Self {
            time: ClearTimePreset::OlderThan30Days,
            type_filter: ClearTypeFilter::All,
            source: ClearSourceFilter::All,
            protect_pinned_fav: true,
        }
    }
}

impl ClearDraftFilter {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn to_core_filter(&self, now_ms: i64, local_midnight_ms: i64) -> ClearFilter {
        let (from_ts_ms, to_ts_ms) = self.time.to_bounds(now_ms, local_midnight_ms);
        ClearFilter {
            from_ts_ms,
            to_ts_ms,
            type_filter: self.type_filter,
            source_filter: self.source.clone(),
            keyword: None,
            include_protected: !self.protect_pinned_fav,
        }
    }
}

/// Live preview & source stats snapshot pushed from the core engine to Settings → Storage.
#[derive(Clone, Debug, Default)]
pub struct ClearStorageSnapshot {
    pub preview: ClearPreview,
    pub sources: Vec<SourceAppStat>,
    pub total_items: usize,
    pub total_bytes: u64,
    pub feedback: Option<String>,
}

fn clear_ctrl_left(cx: f32) -> f32 {
    cx + 16.0 + CLEAR_LABEL_W
}

fn clear_ctrl_right(cr: f32) -> f32 {
    cr - 16.0
}

fn clear_reset_btn_rect(cr: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: cr - 58.0,
        top: CLEAR_CARD_TOP + 6.0,
        right: cr - 14.0,
        bottom: CLEAR_CARD_HEADER_BOTTOM - 6.0,
    }
}

/// Proportional widths for the 6 time presets (`全部` | `1 小时内` `今天` | `超过 7 天` `超过 30 天` `超过 90 天`).
fn clear_time_cell_rects(cx: f32, cr: f32) -> [(ClearTimePreset, D2D_RECT_F); 6] {
    const WEIGHTS: [f32; 6] = [0.75, 1.12, 0.78, 1.12, 1.18, 1.18];
    const GROUP_GAP: f32 = 9.0;
    let l = clear_ctrl_left(cx) + 2.0;
    let r = clear_ctrl_right(cr) - 2.0;
    let usable = (r - l - GROUP_GAP * 2.0).max(240.0);
    let w_sum: f32 = WEIGHTS.iter().sum();
    let mut cur = l;
    let mut out = [(
        ClearTimePreset::All,
        D2D_RECT_F { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 },
    ); 6];
    for (i, preset) in ClearTimePreset::ALL.iter().enumerate() {
        if i == 1 || i == 3 {
            cur += GROUP_GAP;
        }
        let w = usable * (WEIGHTS[i] / w_sum);
        out[i] = (
            *preset,
            D2D_RECT_F {
                left: cur,
                top: CLEAR_TIME_TOP + 2.0,
                right: cur + w,
                bottom: CLEAR_TIME_TOP + CLEAR_TIME_H - 2.0,
            },
        );
        cur += w;
    }
    out
}

fn clear_type_cell_rects(cx: f32, cr: f32) -> [(ClearTypeFilter, D2D_RECT_F); 6] {
    let l = clear_ctrl_left(cx) + 2.0;
    let r = clear_ctrl_right(cr) - 2.0;
    let cell_w = ((r - l) / 6.0).max(36.0);
    let mut out = [(
        ClearTypeFilter::All,
        D2D_RECT_F { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 },
    ); 6];
    for (i, ty) in ClearTypeFilter::ALL.iter().enumerate() {
        let x0 = l + i as f32 * cell_w;
        out[i] = (
            *ty,
            D2D_RECT_F {
                left: x0,
                top: CLEAR_TYPE_TOP + 2.0,
                right: x0 + cell_w,
                bottom: CLEAR_TYPE_TOP + CLEAR_TYPE_H - 2.0,
            },
        );
    }
    out
}

fn clear_source_trigger_rect(cx: f32, cr: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: clear_ctrl_left(cx),
        top: CLEAR_SOURCE_TOP,
        right: clear_ctrl_right(cr),
        bottom: CLEAR_SOURCE_TOP + CLEAR_SOURCE_H,
    }
}

fn clear_source_menu_rect(cx: f32, cr: f32, win_h: f32, total_rows: usize) -> D2D_RECT_F {
    let trig = clear_source_trigger_rect(cx, cr);
    let vis = total_rows.clamp(1, CLEAR_SOURCE_MENU_MAX_ROWS);
    let h = vis as f32 * CLEAR_SOURCE_MENU_ITEM_H + 8.0;
    let down_top = trig.bottom + 4.0;
    let top = if down_top + h <= win_h - 10.0 {
        down_top
    } else {
        (trig.top - 4.0 - h).max(16.0)
    };
    D2D_RECT_F {
        left: trig.left,
        top,
        right: trig.right,
        bottom: top + h,
    }
}

fn clear_source_menu_row_at(
    cx: f32,
    cr: f32,
    win_h: f32,
    total_rows: usize,
    scroll: usize,
    x: f32,
    y: f32,
) -> Option<usize> {
    let mr = clear_source_menu_rect(cx, cr, win_h, total_rows);
    if x < mr.left || x > mr.right || y < mr.top + 4.0 || y >= mr.bottom - 4.0 {
        return None;
    }
    let rel = ((y - (mr.top + 4.0)) / CLEAR_SOURCE_MENU_ITEM_H).floor() as usize;
    let idx = scroll + rel;
    if idx < total_rows {
        Some(idx)
    } else {
        None
    }
}

fn clear_protect_switch_rect(cr: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: clear_ctrl_right(cr) - 38.0,
        top: CLEAR_PROTECT_TOP + 5.0,
        right: clear_ctrl_right(cr),
        bottom: CLEAR_PROTECT_TOP + 27.0,
    }
}

fn clear_exec_btn_rect(cr: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: clear_ctrl_right(cr) - 134.0,
        top: CLEAR_FOOTER_BTN_TOP,
        right: clear_ctrl_right(cr),
        bottom: CLEAR_FOOTER_BTN_TOP + CLEAR_FOOTER_BTN_H,
    }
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
    font_small_wrap: IDWriteTextFormat,
    icon_bitmaps: RefCell<HashMap<PathBuf, ID2D1Bitmap>>,
}

/// Mutually-exclusive interactive modal/capture state for the Settings window.
/// Eliminates impossible flag combinations (e.g. recording a hotkey while a dropdown is open).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SettingsInteraction {
    #[default]
    Idle,
    HotkeyMenu {
        field: HotkeyField,
        hover_idx: Option<usize>,
    },
    HotkeyRecording(HotkeyField),
    OpacityDrag,
    EdgeBarWidthDrag,
    EdgeBarHeightDrag,
    SourceMenu {
        scroll: usize,
        hover_idx: Option<usize>,
    },
    ClearConfirm,
}

struct SettingsState {
    hwnd: HWND,
    owner_hwnd: HWND,
    tab: SettingsTab,
    scroll_y: f32,
    widget_page: usize,
    hover_tab: Option<SettingsTab>,
    hover_widget: Option<WidgetListHover>,
    tracking_mouse: bool,
    interaction: SettingsInteraction,
    clear_draft: ClearDraftFilter,
    clear_snap: ClearStorageSnapshot,
    clear_preview_rev: u64,
    config: AppConfig,
    save_failed: bool,
    hotkey_status: HotkeyRegistrationStatus,
    update_state: UpdateState,
    notif_status: NotificationListenerStatus,
    file_search_status: FileSearchStatus,
    perf: PerfSnapshot,
    d2d: Option<SettingsD2d>,
}

impl SettingsState {
    #[inline]
    fn hotkey_menu_field(&self) -> Option<HotkeyField> {
        match self.interaction {
            SettingsInteraction::HotkeyMenu { field, .. } => Some(field),
            _ => None,
        }
    }

    #[inline]
    fn hotkey_menu_hover(&self) -> Option<usize> {
        match self.interaction {
            SettingsInteraction::HotkeyMenu { hover_idx, .. } => hover_idx,
            _ => None,
        }
    }

    #[inline]
    fn recording_hotkey(&self) -> Option<HotkeyField> {
        match self.interaction {
            SettingsInteraction::HotkeyRecording(f) => Some(f),
            _ => None,
        }
    }

    #[inline]
    fn is_dragging_opacity(&self) -> bool {
        matches!(self.interaction, SettingsInteraction::OpacityDrag)
    }

    #[inline]
    fn is_dragging_edge_bar_width(&self) -> bool {
        matches!(self.interaction, SettingsInteraction::EdgeBarWidthDrag)
    }

    #[inline]
    fn is_dragging_edge_bar_height(&self) -> bool {
        matches!(self.interaction, SettingsInteraction::EdgeBarHeightDrag)
    }

    #[inline]
    fn is_dragging_any_slider(&self) -> bool {
        matches!(
            self.interaction,
            SettingsInteraction::OpacityDrag
                | SettingsInteraction::EdgeBarWidthDrag
                | SettingsInteraction::EdgeBarHeightDrag
        )
    }

    #[inline]
    fn is_source_menu_open(&self) -> bool {
        matches!(self.interaction, SettingsInteraction::SourceMenu { .. })
    }

    #[inline]
    fn source_menu_scroll(&self) -> usize {
        match self.interaction {
            SettingsInteraction::SourceMenu { scroll, .. } => scroll,
            _ => 0,
        }
    }

    #[inline]
    fn source_menu_hover(&self) -> Option<usize> {
        match self.interaction {
            SettingsInteraction::SourceMenu { hover_idx, .. } => hover_idx,
            _ => None,
        }
    }

    #[inline]
    fn is_clear_confirming(&self) -> bool {
        matches!(self.interaction, SettingsInteraction::ClearConfirm)
    }
}

fn set_interaction(st: &mut SettingsState, next: SettingsInteraction) {
    let prev_recording = st.recording_hotkey().is_some();
    let prev_confirm = st.is_clear_confirming();
    let next_recording = matches!(next, SettingsInteraction::HotkeyRecording(_));
    let next_confirm = matches!(next, SettingsInteraction::ClearConfirm);

    st.interaction = next;

    if prev_confirm && !next_confirm {
        unsafe {
            let _ = KillTimer(st.hwnd, TIMER_CLEAR_CONFIRM);
        }
    }
    if prev_recording != next_recording {
        unsafe {
            let _ = PostMessageW(
                st.owner_hwnd,
                WM_SETTINGS_HOTKEY_RECORDING,
                WPARAM(usize::from(next_recording)),
                LPARAM(0),
            );
        }
    }
    unsafe {
        let _ = InvalidateRect(st.hwnd, None, false);
    }
}

fn cancel_clear_confirm(st: &mut SettingsState) {
    if st.is_clear_confirming() {
        set_interaction(st, SettingsInteraction::Idle);
    }
}

fn request_clear_preview(st: &mut SettingsState) {
    st.clear_preview_rev = st.clear_preview_rev.wrapping_add(1);
    unsafe {
        let _ = PostMessageW(
            st.owner_hwnd,
            WM_SETTINGS_ACTION_CLEAR_PREVIEW,
            WPARAM(st.clear_preview_rev as usize),
            LPARAM(0),
        );
    }
}

fn set_hotkey_recording(st: &mut SettingsState, next: Option<HotkeyField>) {
    match next {
        Some(field) => set_interaction(st, SettingsInteraction::HotkeyRecording(field)),
        None => {
            if st.recording_hotkey().is_some() {
                set_interaction(st, SettingsInteraction::Idle);
            }
        }
    }
}

thread_local! {
    static SETTINGS_WIN: RefCell<Option<SettingsState>> = const { RefCell::new(None) };
    static LAST_UPDATED_CONFIG: RefCell<Option<AppConfig>> = const { RefCell::new(None) };
    static LAST_NOTIF_STATUS: RefCell<NotificationListenerStatus> = RefCell::new(NotificationListenerStatus::default());
    static LAST_NOTIF_APPS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static LAST_FILE_SEARCH_STATUS: RefCell<FileSearchStatus> = RefCell::new(FileSearchStatus::default());
}

fn notification_known_apps(cfg: &AppConfig) -> Vec<String> {
    LAST_NOTIF_APPS.with(|slot| cfg.notifications.merged_known_apps(&slot.borrow()))
}

pub fn take_updated_config() -> Option<AppConfig> {
    LAST_UPDATED_CONFIG.with(|slot| slot.borrow_mut().take())
}

/// Returns the currently selected clipboard clear filter draft in the Settings window.
pub fn peek_clear_draft_filter() -> ClearDraftFilter {
    SETTINGS_WIN.with(|slot| {
        slot.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().map(|st| st.clear_draft.clone()))
            .unwrap_or_default()
    })
}

/// Returns true only when the Settings window is open on the Storage tab.
pub fn is_storage_tab_open() -> bool {
    SETTINGS_WIN.with(|slot| {
        slot.try_borrow()
            .ok()
            .is_some_and(|g| g.as_ref().is_some_and(|st| st.tab == SettingsTab::Storage))
    })
}

/// Pushes refreshed preview counts, per-source stats, and optional completion feedback to Settings → Storage.
pub fn update_clear_storage_snapshot(mut snapshot: ClearStorageSnapshot) {
    SETTINGS_WIN.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some(st) = guard.as_mut() {
                let stale_source = match &st.clear_draft.source {
                    ClearSourceFilter::All => false,
                    ClearSourceFilter::Unknown => !snapshot.sources.iter().any(|s| s.key.is_empty()),
                    ClearSourceFilter::App(k) => !snapshot.sources.iter().any(|s| s.key == *k),
                };
                if stale_source {
                    st.clear_draft.source = ClearSourceFilter::All;
                    request_clear_preview(st);
                }
                if snapshot.preview.match_count == 0 {
                    cancel_clear_confirm(st);
                }
                if snapshot.feedback.is_none() {
                    snapshot.feedback = st.clear_snap.feedback.clone();
                }
                st.clear_snap = snapshot;
                let total_rows = 1 + st.clear_snap.sources.len();
                let max_scroll = total_rows.saturating_sub(CLEAR_SOURCE_MENU_MAX_ROWS);
                if let SettingsInteraction::SourceMenu { ref mut scroll, .. } = st.interaction {
                    if *scroll > max_scroll {
                        *scroll = max_scroll;
                    }
                }
                unsafe {
                    let _ = InvalidateRect(st.hwnd, None, false);
                }
            }
        }
    });
}

/// Updates performance metrics asynchronously after background disk stats finish scanning.
pub fn update_perf_snapshot(perf: PerfSnapshot) {
    SETTINGS_WIN.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some(st) = guard.as_mut() {
                st.perf = perf;
                if st.tab == SettingsTab::Perf {
                    unsafe {
                        let _ = InvalidateRect(st.hwnd, None, false);
                    }
                }
            }
        }
    });
}

pub fn update_hotkey_status(status: HotkeyRegistrationStatus) {
    SETTINGS_WIN.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some(st) = guard.as_mut() {
                st.hotkey_status = status;
                unsafe {
                    let _ = InvalidateRect(st.hwnd, None, false);
                }
            }
        }
    });
}

pub fn update_updater_state(state: UpdateState) {
    SETTINGS_WIN.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some(st) = guard.as_mut() {
                st.update_state = state;
                unsafe {
                    let _ = InvalidateRect(st.hwnd, None, false);
                }
            }
        }
    });
}

pub fn update_notification_status(status: NotificationListenerStatus) {
    LAST_NOTIF_STATUS.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            *guard = status.clone();
        }
    });
    SETTINGS_WIN.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some(st) = guard.as_mut() {
                st.notif_status = status;
                unsafe {
                    let _ = InvalidateRect(st.hwnd, None, false);
                }
            }
        }
    });
}

pub fn update_file_search_status(status: FileSearchStatus) {
    LAST_FILE_SEARCH_STATUS.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            *guard = status.clone();
        }
    });
    SETTINGS_WIN.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some(st) = guard.as_mut() {
                st.file_search_status = status;
                if st.tab == SettingsTab::FileSearch {
                    unsafe {
                        let _ = InvalidateRect(st.hwnd, None, false);
                    }
                }
            }
        }
    });
}

pub fn update_notification_seen_apps(apps: Vec<String>) {
    let changed = LAST_NOTIF_APPS.with(|slot| {
        let mut guard = slot.borrow_mut();
        if *guard == apps {
            false
        } else {
            *guard = apps;
            true
        }
    });
    if !changed {
        return;
    }
    SETTINGS_WIN.with(|slot| {
        if let Ok(guard) = slot.try_borrow() {
            if let Some(st) = guard.as_ref() {
                if st.tab == SettingsTab::Notifications {
                    unsafe {
                        let _ = InvalidateRect(st.hwnd, None, false);
                    }
                }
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

/// Opens settings directly on the "存储" tab for multi-dimensional clipboard clearing.
pub fn open_storage_settings(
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
        SettingsTab::Storage,
        WidgetLaunch::KeepTab,
    );
}

/// Opens settings directly on the "便签" tab.
pub fn open_notes_settings(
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
        SettingsTab::Notes,
        WidgetLaunch::KeepTab,
    );
}

fn sync_notes_view_for_current_tab(hwnd: HWND) {
    let info = SETTINGS_WIN.with(|slot| {
        slot.borrow().as_ref().map(|st| {
            let client_w = st
                .d2d
                .as_ref()
                .map(|d| unsafe { d.rt.GetSize().width })
                .unwrap_or(CLIENT_W_DIP as f32);
            (st.owner_hwnd, st.tab, resolve_dark(&st.config), client_w)
        })
    });
    let Some((owner_hwnd, tab, dark, client_w)) = info else {
        notes_view::close(hwnd);
        return;
    };
    if tab == SettingsTab::Notes {
        let layout = compute_settings_layout(client_w);
        notes_view::open(hwnd, owner_hwnd, dark, layout.nav_w, layout.top_bar_h);
    } else {
        notes_view::close(hwnd);
    }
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
        zone_editor_view::close(hwnd);
        SETTINGS_WIN.with(|slot| {
            if let Some(ref mut st) = *slot.borrow_mut() {
                st.tab = initial_tab;
                st.scroll_y = 0.0;
                st.config = config;
                st.perf = perf;
                st.hotkey_status = hotkey_status;
                st.update_state = update_state;
                st.notif_status = LAST_NOTIF_STATUS.with(|s| s.borrow().clone());
                st.file_search_status = LAST_FILE_SEARCH_STATUS.with(|s| s.borrow().clone());
                set_interaction(st, SettingsInteraction::Idle);
                if initial_tab == SettingsTab::Storage {
                    st.clear_snap.feedback = None;
                    request_clear_preview(st);
                }
            }
        });
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
        }
        apply_widget_launch(hwnd, launch);
        sync_notes_view_for_current_tab(hwnd);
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
        // Unowned WS_EX_APPWINDOW ensures Settings gets a real Taskbar button and minimizes
        // cleanly into the Taskbar rather than turning into a floating Win3.1 minimized bar.
        let ex_style = WS_EX_APPWINDOW;

        // Create hidden first so we can query exact Per-Monitor V2 DPI and size client rect cleanly!
        let Ok(hwnd) = CreateWindowExW(
            ex_style,
            class_name,
            w!("布吉岛 设置"),
            style,
            100,
            100,
            CLIENT_W_DIP,
            CLIENT_H_DIP,
            None,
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
                scroll_y: 0.0,
                widget_page: 0,
                hover_tab: None,
                hover_widget: None,
                tracking_mouse: false,
                interaction: SettingsInteraction::Idle,
                clear_draft: ClearDraftFilter::default(),
                clear_snap: ClearStorageSnapshot::default(),
                clear_preview_rev: 0,
                config,
                save_failed: false,
                hotkey_status,
                update_state,
                notif_status: LAST_NOTIF_STATUS.with(|s| s.borrow().clone()),
                file_search_status: LAST_FILE_SEARCH_STATUS.with(|s| s.borrow().clone()),
                perf,
                d2d,
            });
            if initial_tab == SettingsTab::Storage {
                if let Some(ref mut st) = *slot.borrow_mut() {
                    request_clear_preview(st);
                }
            }
        });

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(hwnd, None, false);
        apply_widget_launch(hwnd, launch);
        sync_notes_view_for_current_tab(hwnd);
    }
}

/// Refreshes the settings window's copy of the config after an external change (e.g. a widget
/// dragged/resized directly on the desktop) so later clicks never push stale values.
pub fn refresh_settings_config(config: &AppConfig) {
    let dark = resolve_dark(config);
    SETTINGS_WIN.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some(st) = guard.as_mut() {
                st.config = config.clone();
                st.save_failed = false;
                unsafe {
                    let _ = InvalidateRect(st.hwnd, None, false);
                }
            }
        }
    });
    notes_view::set_dark(dark);
}

/// Switches the "桌面卡" page between its list view and embedded detail editor.
pub fn apply_widget_launch(settings_hwnd: HWND, launch: WidgetLaunch) {
    if launch == WidgetLaunch::KeepTab {
        return;
    }
    notes_view::close(settings_hwnd);
    widget_detail_view::close(settings_hwnd);
    let target: Option<(widget_detail_view::DetailTarget, DesktopWidgetConfig, bool)> = SETTINGS_WIN.with(|slot| {
        let Ok(mut slot_ref) = slot.try_borrow_mut() else {
            return None;
        };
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
                        DesktopWidgetConfig::for_kind_with_theme(kind, count, dark),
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
        let (nav_w, detail_target, draft, dark) = {
            let win_w = SETTINGS_WIN
                .with(|slot| {
                    slot.try_borrow().ok().and_then(|g| {
                        g.as_ref()
                            .and_then(|st| st.d2d.as_ref().map(|d| unsafe { d.rt.GetSize().width }))
                    })
                })
                .unwrap_or(CLIENT_W_DIP as f32);
            (compute_settings_layout(win_w).nav_w, detail_target, draft, dark)
        };
        widget_detail_view::open(settings_hwnd, detail_target, draft, dark, nav_w);
    }
    unsafe {
        let _ = InvalidateRect(settings_hwnd, None, false);
    }
}

pub fn current_settings_hwnd() -> Option<HWND> {
    SETTINGS_WIN.with(|slot| slot.try_borrow().ok().and_then(|g| g.as_ref().map(|s| s.hwnd)))
}

pub fn close_settings_window() {
    let existing = SETTINGS_WIN.with(|slot| {
        slot.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().map(|s| s.hwnd))
    });
    if let Some(hwnd) = existing {
        notes_view::close(hwnd);
        widget_detail_view::close(hwnd);
        zone_editor_view::close(hwnd);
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

        let font_small_wrap = typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 12.0)?;
        let _ = font_small_wrap.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
        typo.apply_ellipsis_trimming(&font_small_wrap);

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
            font_small_wrap,
            icon_bitmaps: RefCell::new(HashMap::new()),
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

// The native edit keeps Chinese IME composition, selection and clipboard shortcuts intact.
mod settings_find {
    use super::{
        c, compute_settings_layout, draw_str, mk_brush, resolve_dark, SettingsTab, ALL_TABS_ORDERED,
        SETTINGS_WIN,
    };
    use crate::kubai_icons::KubaiIcon;
    use crate::platform_win::{d2d_kit, icons, sticky_editor, typography::TypographyContext};
    use crate::ui_model::{ThemePalette, UiRadius};
    use windows::core::{w, PCWSTR};
    use windows::Foundation::Numerics::Matrix3x2;
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U};
    use windows::Win32::Graphics::Direct2D::{
        D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
        D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
        D2D1_PRESENT_OPTIONS_IMMEDIATELY, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
    };
    use windows::Win32::Graphics::DirectWrite::{
        IDWriteTextFormat, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
        DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
        DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_WORD_WRAPPING_NO_WRAP,
    };
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, GetDC,
        InvalidateRect, ReleaseDC, SelectObject, SetBkColor, SetBkMode, SetTextColor,
        DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, HBRUSH, HDC, HFONT, PAINTSTRUCT, TRANSPARENT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Controls::{
        SetWindowTheme, EM_SETLIMITTEXT, EM_SETSEL, WM_MOUSELEAVE,
    };
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetFocus, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
    };
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetDlgItem,
        GetDlgItemTextW, GetParent, GetWindowLongPtrW, GetWindowTextLengthW, IsWindow, LoadCursorW,
        PostMessageW, RegisterClassW, SendMessageW, SetCursor, SetWindowLongPtrW, SetWindowPos,
        SetWindowTextW, ShowWindow, EN_CHANGE, EN_KILLFOCUS, ES_AUTOHSCROLL, GWLP_USERDATA,
        HMENU, HWND_TOP, IDC_ARROW, IDC_HAND, IDC_IBEAM, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SWP_SHOWWINDOW, SW_HIDE, SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CHAR,
        WM_COMMAND, WM_CTLCOLOREDIT, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE,
        WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT, WM_SETCURSOR, WM_SETFONT, WNDCLASSW, WS_CHILD,
        WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_TABSTOP, WS_VISIBLE,
    };

    const FIND_CLASS: PCWSTR = w!("ClipIslandSettingsFindClass");
    const EDIT: i32 = 9071;
    pub const PICK: u32 = WM_APP + 910;
    pub const CLOSE: u32 = WM_APP + 911;

    const POPUP_W: f32 = 286.0;
    const PAD: f32 = 10.0;
    const SEARCH_H: f32 = 32.0;
    const DIVIDER_Y: f32 = 48.0;
    const LIST_TOP: f32 = 54.0;
    const ROW_H: f32 = 33.0;
    const MAX_VISIBLE_ROWS: usize = 7;
    const FOOTER_PAD: f32 = 8.0;

    fn keywords(tab: SettingsTab) -> &'static str {
        use SettingsTab::*;
        match tab {
            Appearance => "外观 主题 深色 浅色 自启 开机 启动 布局",
            Trigger => "顶部 触发 鼠标 悬停 hover 点击 隐藏 图标 位置 热区 提示条 胶囊",
            Shortcuts => "快捷键 热键 粘贴 暂停 全局 hotkey 快速记录 OCR 截图",
            DesktopWidgets => "桌面卡 组件 天气 网络 监测 日历 文字卡",
            Notes => "便签 笔记 待办 markdown 回收站",
            DesktopZones => "桌面分区 图标 整理",
            FileSearch => "文件搜索 全盘 索引 磁盘 盘符 过滤 NTFS",
            Notifications => "通知 消息 横幅 验证码 监听",
            PopupBlocker => "弹窗 拦截 广告",
            Storage => "存储 清理 容量 清空 历史 缩略图 导出 配额",
            Privacy => "隐私 安全 加密 密码 敏感",
            Perf => "性能 诊断 内存 动画 节能",
            About => "关于 版本 更新 升级 下载 github",
        }
    }

    fn group_label(tab: SettingsTab) -> &'static str {
        use SettingsTab::*;
        match tab {
            Appearance | Trigger | Shortcuts => "基础设置",
            DesktopWidgets | Notes | DesktopZones | FileSearch | Notifications | PopupBlocker => {
                "桌面与效率"
            }
            Storage | Privacy | Perf | About => "系统与存储",
        }
    }

    fn matches(query: &str) -> Vec<SettingsTab> {
        let query = query.trim().to_lowercase();
        let mut tabs: Vec<_> = ALL_TABS_ORDERED
            .into_iter()
            .filter(|&tab| {
                let haystack = format!("{} {}", tab.label(), keywords(tab)).to_lowercase();
                query.split_whitespace().all(|term| haystack.contains(term))
            })
            .collect();
        tabs.sort_by_key(|tab| !tab.label().to_lowercase().contains(&query));
        tabs
    }

    #[test]
    fn find_matches_shortcuts_and_file_index_by_keywords() {
        assert_eq!(matches("快速记录"), vec![SettingsTab::Shortcuts]);
        assert_eq!(matches("ntfs 索引"), vec![SettingsTab::FileSearch]);
        assert!(matches("no-such-setting").is_empty());
    }

    struct FindD2d {
        _factory: ID2D1Factory,
        rt: ID2D1HwndRenderTarget,
        font_title: IDWriteTextFormat,
        font_small: IDWriteTextFormat,
        round_stroke: Option<windows::Win32::Graphics::Direct2D::ID2D1StrokeStyle>,
    }

    struct FindState {
        owner_hwnd: HWND,
        dark: bool,
        scale: f32,
        width_dip: f32,
        height_dip: f32,
        font: HFONT,
        field_brush: HBRUSH,
        query: String,
        results: Vec<SettingsTab>,
        selected_idx: usize,
        hover_idx: Option<usize>,
        hover_clear: bool,
        hover_search: bool,
        scroll: usize,
        tracking_mouse: bool,
        closing: bool,
        picked_tab: Option<SettingsTab>,
        d2d: Option<FindD2d>,
    }

    std::thread_local! {
        static FIND_HWND: std::cell::RefCell<Option<HWND>> = const { std::cell::RefCell::new(None) };
    }

    fn state(hwnd: HWND) -> Option<&'static FindState> {
        unsafe {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const FindState;
            if ptr.is_null() {
                None
            } else {
                Some(&*ptr)
            }
        }
    }

    fn state_mut(hwnd: HWND) -> Option<&'static mut FindState> {
        unsafe {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut FindState;
            if ptr.is_null() {
                None
            } else {
                Some(&mut *ptr)
            }
        }
    }

    fn search_bg_rgb(dark: bool) -> [f32; 3] {
        if dark {
            [0.145, 0.155, 0.178]
        } else {
            [0.955, 0.962, 0.975]
        }
    }

    fn rgb_to_colorref(rgb: [f32; 3]) -> COLORREF {
        let r = (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u32;
        let g = (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u32;
        let b = (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u32;
        COLORREF(r | (g << 8) | (b << 16))
    }

    fn popup_height_dip(results_len: usize) -> f32 {
        let vis_rows = results_len.clamp(1, MAX_VISIBLE_ROWS) as f32;
        LIST_TOP + vis_rows * ROW_H + FOOTER_PAD
    }

    unsafe fn init_find_d2d(hwnd: HWND) -> windows::core::Result<FindD2d> {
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
                presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY,
            },
        )?;
        let dpi = GetDpiForWindow(hwnd);
        if dpi > 0 {
            rt.SetDpi(dpi as f32, dpi as f32);
        }
        let mk = |size: f32, weight| -> windows::core::Result<IDWriteTextFormat> {
            let f = typo.create_ui_format(weight, size)?;
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            typo.apply_ellipsis_trimming(&f);
            Ok(f)
        };
        let font_title = mk(12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let font_small = mk(11.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        let round_stroke = icons::create_round_stroke_style(&factory);
        Ok(FindD2d {
            _factory: factory,
            rt,
            font_title,
            font_small,
            round_stroke,
        })
    }

    unsafe fn sync_popup_height_if_changed(hwnd: HWND) {
        let resize_info = state_mut(hwnd).and_then(|st| {
            let h_dip = popup_height_dip(st.results.len());
            if (h_dip - st.height_dip).abs() <= 0.5 {
                return None;
            }
            st.height_dip = h_dip;
            Some((st.scale, st.width_dip, h_dip))
        });
        let Some((scale, w_dip, h_dip)) = resize_info else {
            return;
        };
        let px = |dip: f32| (dip * scale).round() as i32;
        let _ = SetWindowPos(
            hwnd,
            HWND_TOP,
            px(10.0),
            px(10.0),
            px(w_dip),
            px(h_dip),
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        if let Some(st) = state(hwnd) {
            if let Some(ref d2d) = st.d2d {
                let _ = d2d.rt.Resize(&D2D_SIZE_U {
                    width: px(w_dip).max(1) as u32,
                    height: px(h_dip).max(1) as u32,
                });
            }
        }
    }

    unsafe fn refresh(hwnd: HWND) {
        if state(hwnd).is_none_or(|st| st.closing) {
            return;
        }
        let mut buf = [0u16; 81];
        let n = GetDlgItemTextW(hwnd, EDIT, &mut buf);
        let query = String::from_utf16_lossy(&buf[..n as usize]);
        let next_results = matches(&query);
        if let Some(st) = state_mut(hwnd) {
            st.query = query;
            st.results = next_results;
            st.selected_idx = 0;
            st.scroll = 0;
            st.hover_idx = None;
        }
        sync_popup_height_if_changed(hwnd);
        let _ = InvalidateRect(hwnd, None, false);
    }

    pub unsafe fn selected(owner_hwnd: HWND) -> Option<SettingsTab> {
        let find_hwnd = FIND_HWND.with(|s| s.try_borrow().ok().and_then(|g| *g))?;
        if !IsWindow(find_hwnd).as_bool() {
            return None;
        }
        let st = state(find_hwnd)?;
        if st.owner_hwnd != owner_hwnd {
            return None;
        }
        st.picked_tab.or_else(|| st.results.get(st.selected_idx).copied())
    }

    pub unsafe fn close(owner_hwnd: HWND) {
        let find_hwnd = FIND_HWND.with(|s| {
            let Ok(mut guard) = s.try_borrow_mut() else {
                return None;
            };
            let fh = (*guard)?;
            if !IsWindow(fh).as_bool() || state(fh).is_some_and(|st| st.owner_hwnd == owner_hwnd) {
                *guard = None;
                Some(fh)
            } else {
                None
            }
        });
        if let Some(fh) = find_hwnd {
            if IsWindow(fh).as_bool() {
                if let Some(st) = state_mut(fh) {
                    st.closing = true;
                }
                if let Ok(edit) = GetDlgItem(fh, EDIT) {
                    let _ = RemoveWindowSubclass(edit, Some(edit_proc), 1);
                }
                let _ = DestroyWindow(fh);
            }
        }
    }

    unsafe extern "system" fn edit_proc(
        edit: HWND,
        msg: u32,
        wp: WPARAM,
        lp: LPARAM,
        _: usize,
        find_hwnd_raw: usize,
    ) -> LRESULT {
        let find_hwnd = HWND(find_hwnd_raw as *mut _);
        if msg == WM_KEYDOWN {
            match wp.0 {
                13 => {
                    if let Some(st) = state_mut(find_hwnd) {
                        if !st.closing {
                            st.picked_tab = st.results.get(st.selected_idx).copied();
                            if st.picked_tab.is_some() {
                                st.closing = true;
                                let _ = PostMessageW(st.owner_hwnd, PICK, WPARAM(0), LPARAM(0));
                            }
                        }
                    }
                    return LRESULT(0);
                }
                27 => {
                    if let Some(st) = state_mut(find_hwnd) {
                        if !st.closing {
                            st.closing = true;
                            let _ = PostMessageW(st.owner_hwnd, CLOSE, WPARAM(0), LPARAM(0));
                        }
                    }
                    return LRESULT(0);
                }
                38 | 40 => {
                    if let Some(st) = state_mut(find_hwnd) {
                        let len = st.results.len();
                        if len > 0 {
                            if wp.0 == 38 {
                                st.selected_idx = st.selected_idx.saturating_sub(1);
                                if st.selected_idx < st.scroll {
                                    st.scroll = st.selected_idx;
                                }
                            } else {
                                st.selected_idx = (st.selected_idx + 1).min(len - 1);
                                if st.selected_idx >= st.scroll + MAX_VISIBLE_ROWS {
                                    st.scroll = st.selected_idx + 1 - MAX_VISIBLE_ROWS;
                                }
                            }
                            let _ = InvalidateRect(find_hwnd, None, false);
                        }
                    }
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        if msg == WM_CHAR && matches!(wp.0, 13 | 27) {
            return LRESULT(0);
        }
        let res = DefSubclassProc(edit, msg, wp, lp);
        if msg == WM_PAINT
            && GetWindowTextLengthW(edit) == 0
            && !sticky_editor::ime_composing(edit)
        {
            if let Some(st) = state(find_hwnd) {
                let hdc = GetDC(edit);
                if !hdc.0.is_null() {
                    let mut rc = RECT::default();
                    let _ = GetClientRect(edit, &mut rc);
                    rc.left += 2;
                    let old_font = SelectObject(hdc, st.font);
                    let _ = SetBkMode(hdc, TRANSPARENT);
                    let pal = if st.dark {
                        ThemePalette::DARK
                    } else {
                        ThemePalette::LIGHT
                    };
                    let _ = SetTextColor(
                        hdc,
                        rgb_to_colorref([pal.ink_muted[0], pal.ink_muted[1], pal.ink_muted[2]]),
                    );
                    let mut cue: Vec<u16> = "搜索设置，回车打开".encode_utf16().collect();
                    let _ = DrawTextW(
                        hdc,
                        &mut cue,
                        &mut rc,
                        DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
                    );
                    let _ = SelectObject(hdc, old_font);
                    let _ = ReleaseDC(edit, hdc);
                }
            }
        }
        res
    }

    unsafe fn paint_find(st: &FindState) -> bool {
        let Some(ref d2d) = st.d2d else {
            return false;
        };
        let rt = &d2d.rt;
        let sz = rt.GetSize();
        let w = sz.width.max(1.0);
        let h = sz.height.max(1.0);
        let pal = if st.dark {
            ThemePalette::DARK
        } else {
            ThemePalette::LIGHT
        };

        rt.BeginDraw();
        rt.SetTransform(&Matrix3x2::identity());
        let bg_col = if st.dark {
            [0.105, 0.112, 0.130, 1.0]
        } else {
            [0.992, 0.994, 0.998, 1.0]
        };
        rt.Clear(Some(&c(bg_col)));

        let Some(b_ink1) = mk_brush(rt, pal.ink_primary) else {
            return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
        };
        let Some(b_ink2) = mk_brush(rt, pal.ink_secondary) else {
            return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
        };
        let Some(b_ink3) = mk_brush(rt, pal.ink_muted) else {
            return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
        };
        let Some(b_hair) = mk_brush(rt, pal.hairline) else {
            return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
        };
        let Some(b_accent) = mk_brush(rt, pal.accent) else {
            return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
        };

        // Outer border
        let outer_border = if st.dark {
            [1.0, 1.0, 1.0, 0.16]
        } else {
            [0.059, 0.090, 0.165, 0.15]
        };
        if let Some(b_ob) = mk_brush(rt, outer_border) {
            rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 0.5,
                        top: 0.5,
                        right: w - 0.5,
                        bottom: h - 0.5,
                    },
                    radiusX: UiRadius::CARD,
                    radiusY: UiRadius::CARD,
                },
                &b_ob,
                1.0,
                None,
            );
        }

        // Search input box
        let s_rect = D2D_RECT_F {
            left: PAD,
            top: PAD,
            right: w - PAD,
            bottom: PAD + SEARCH_H,
        };
        let s_rr = D2D1_ROUNDED_RECT {
            rect: s_rect,
            radiusX: UiRadius::CONTROL,
            radiusY: UiRadius::CONTROL,
        };
        let [sr, sg, sb] = search_bg_rgb(st.dark);
        if let Some(b_sbg) = mk_brush(rt, [sr, sg, sb, 1.0]) {
            rt.FillRoundedRectangle(&s_rr, &b_sbg);
        }
        if let Some(b_sb) = mk_brush(rt, [pal.accent[0], pal.accent[1], pal.accent[2], 0.72]) {
            rt.DrawRoundedRectangle(&s_rr, &b_sb, 1.2, None);
        }
        let rt_base: ID2D1RenderTarget = rt.clone().into();
        icons::draw_kubai_icon(
            &rt_base,
            KubaiIcon::Search,
            PAD + 9.0,
            PAD + 9.0,
            14.0,
            &b_ink2,
            d2d.round_stroke.as_ref(),
            false,
        );
        if !st.query.is_empty() {
            let clr_brush = if st.hover_clear { &b_ink1 } else { &b_ink3 };
            icons::draw_kubai_icon(
                &rt_base,
                KubaiIcon::Close,
                w - PAD - 20.0,
                PAD + 9.5,
                13.0,
                clr_brush,
                d2d.round_stroke.as_ref(),
                false,
            );
        }

        // Hairline divider
        rt.DrawLine(
            D2D_POINT_2F { x: PAD, y: DIVIDER_Y },
            D2D_POINT_2F {
                x: w - PAD,
                y: DIVIDER_Y,
            },
            &b_hair,
            1.0,
            None,
        );

        // Results list
        if st.results.is_empty() {
            draw_str(
                rt,
                &d2d.font_small,
                "未找到匹配设置，请换个关键词",
                D2D_RECT_F {
                    left: PAD + 8.0,
                    top: LIST_TOP,
                    right: w - PAD - 8.0,
                    bottom: LIST_TOP + ROW_H,
                },
                &b_ink3,
            );
        } else {
            let need_sb = st.results.len() > MAX_VISIBLE_ROWS;
            let row_r = w - PAD - if need_sb { 7.0 } else { 0.0 };
            let end = (st.scroll + MAX_VISIBLE_ROWS).min(st.results.len());
            for (vis_i, &tab) in st.results[st.scroll..end].iter().enumerate() {
                let actual_idx = st.scroll + vis_i;
                let rt_top = LIST_TOP + vis_i as f32 * ROW_H;
                let row_rect = D2D_RECT_F {
                    left: PAD,
                    top: rt_top + 1.5,
                    right: row_r,
                    bottom: rt_top + ROW_H - 1.5,
                };
                let rr = D2D1_ROUNDED_RECT {
                    rect: row_rect,
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                };
                let selected = actual_idx == st.selected_idx;
                let hovered = st.hover_idx == Some(actual_idx);
                if selected {
                    if let Some(b_sel) = mk_brush(
                        rt,
                        [
                            pal.accent[0],
                            pal.accent[1],
                            pal.accent[2],
                            if st.dark { 0.18 } else { 0.12 },
                        ],
                    ) {
                        rt.FillRoundedRectangle(&rr, &b_sel);
                    }
                    if let Some(b_sb) =
                        mk_brush(rt, [pal.accent[0], pal.accent[1], pal.accent[2], 0.45])
                    {
                        rt.DrawRoundedRectangle(&rr, &b_sb, 1.0, None);
                    }
                } else if hovered {
                    if let Some(b_hov) = mk_brush(rt, pal.row_hover) {
                        rt.FillRoundedRectangle(&rr, &b_hov);
                    }
                }

                icons::draw_kubai_icon(
                    &rt_base,
                    tab.icon(),
                    row_rect.left + 9.0,
                    row_rect.top + 8.0,
                    14.0,
                    if selected { &b_accent } else { &b_ink2 },
                    d2d.round_stroke.as_ref(),
                    false,
                );
                draw_str(
                    rt,
                    &d2d.font_title,
                    tab.label(),
                    D2D_RECT_F {
                        left: row_rect.left + 30.0,
                        top: row_rect.top,
                        right: row_rect.right - 72.0,
                        bottom: row_rect.bottom,
                    },
                    &b_ink1,
                );
                let _ = d2d.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                draw_str(
                    rt,
                    &d2d.font_small,
                    group_label(tab),
                    D2D_RECT_F {
                        left: row_rect.right - 72.0,
                        top: row_rect.top,
                        right: row_rect.right - 8.0,
                        bottom: row_rect.bottom,
                    },
                    &b_ink3,
                );
                let _ = d2d.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            }

            if need_sb {
                let track_top = LIST_TOP + 2.0;
                let track_h = (MAX_VISIBLE_ROWS as f32 * ROW_H - 4.0).max(24.0);
                let total = st.results.len() as f32;
                let thumb_h =
                    ((MAX_VISIBLE_ROWS as f32 / total) * track_h).clamp(20.0, track_h * 0.8);
                let max_s = (st.results.len() - MAX_VISIBLE_ROWS) as f32;
                let frac = (st.scroll as f32 / max_s.max(1.0)).clamp(0.0, 1.0);
                let thumb_y = track_top + frac * (track_h - thumb_h);
                let thumb_rgba = if st.dark {
                    [1.0, 1.0, 1.0, 0.24]
                } else {
                    [0.06, 0.09, 0.16, 0.20]
                };
                if let Some(b_thumb) = mk_brush(rt, thumb_rgba) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: w - 6.5,
                                top: thumb_y,
                                right: w - 3.0,
                                bottom: thumb_y + thumb_h,
                            },
                            radiusX: 1.75,
                            radiusY: 1.75,
                        },
                        &b_thumb,
                    );
                }
            }
        }

        d2d_kit::is_device_lost(&rt.EndDraw(None, None))
    }

    unsafe extern "system" fn find_wnd_proc(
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
                let mut need_recreate = false;
                if let Some(st) = state(hwnd) {
                    if paint_find(st) {
                        need_recreate = true;
                    }
                }
                let _ = EndPaint(hwnd, &ps);
                if need_recreate {
                    if let Some(st) = state_mut(hwnd) {
                        if let Some(old) = st.d2d.take() {
                            let target: ID2D1RenderTarget = old.rt.clone().into();
                            d2d_kit::release_render_target_brushes(&target);
                            icons::release_factory_cache(&old._factory);
                        }
                        st.d2d = init_find_d2d(hwnd).ok();
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_CTLCOLOREDIT => {
                if let Some(st) = state(hwnd) {
                    let hdc = HDC(wparam.0 as *mut _);
                    let pal = if st.dark {
                        ThemePalette::DARK
                    } else {
                        ThemePalette::LIGHT
                    };
                    let _ = SetBkColor(hdc, rgb_to_colorref(search_bg_rgb(st.dark)));
                    let _ = SetTextColor(
                        hdc,
                        rgb_to_colorref([
                            pal.ink_primary[0],
                            pal.ink_primary[1],
                            pal.ink_primary[2],
                        ]),
                    );
                    return LRESULT(st.field_brush.0 as isize);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as i32;
                let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
                if id == EDIT && code == EN_CHANGE {
                    refresh(hwnd);
                } else if id == EDIT && code == EN_KILLFOCUS {
                    let focused = GetFocus();
                    let edit = GetDlgItem(hwnd, EDIT).unwrap_or_default();
                    let stayed_inside = focused == hwnd || focused == edit;
                    if !stayed_inside {
                        if let Some(st) = state_mut(hwnd) {
                            if !st.closing && st.picked_tab.is_none() {
                                st.closing = true;
                                let _ = PostMessageW(st.owner_hwnd, CLOSE, WPARAM(0), LPARAM(0));
                            }
                        }
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let mut need_track = false;
                let mut dirty = false;
                if let Some(st) = state_mut(hwnd) {
                    if !st.tracking_mouse {
                        st.tracking_mouse = true;
                        need_track = true;
                    }
                    let x = (lparam.0 & 0xFFFF) as i16 as f32 / st.scale;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / st.scale;
                    let next_clear = !st.query.is_empty()
                        && x >= st.width_dip - PAD - 26.0
                        && x <= st.width_dip - PAD
                        && y >= PAD
                        && y <= PAD + SEARCH_H;
                    let next_search = !next_clear
                        && x >= PAD
                        && x <= st.width_dip - PAD
                        && y >= PAD
                        && y <= PAD + SEARCH_H;
                    let next_row = if y >= LIST_TOP && x >= PAD && x <= st.width_dip - PAD {
                        let rel = ((y - LIST_TOP) / ROW_H).floor() as isize;
                        if rel >= 0 && (rel as usize) < MAX_VISIBLE_ROWS {
                            let idx = st.scroll + rel as usize;
                            if idx < st.results.len() {
                                Some(idx)
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if st.hover_clear != next_clear
                        || st.hover_search != next_search
                        || st.hover_idx != next_row
                    {
                        st.hover_clear = next_clear;
                        st.hover_search = next_search;
                        st.hover_idx = next_row;
                        dirty = true;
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
                if dirty {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                if let Some(st) = state_mut(hwnd) {
                    st.tracking_mouse = false;
                    if st.hover_idx.is_some() || st.hover_clear || st.hover_search {
                        st.hover_idx = None;
                        st.hover_clear = false;
                        st.hover_search = false;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let hit_child = (lparam.0 & 0xFFFF) as u16;
                if hit_child == 1 {
                    let cur_id = state(hwnd)
                        .map(|st| {
                            if st.hover_clear || st.hover_idx.is_some() {
                                IDC_HAND
                            } else if st.hover_search {
                                IDC_IBEAM
                            } else {
                                IDC_ARROW
                            }
                        })
                        .unwrap_or(IDC_ARROW);
                    if let Ok(cur) = LoadCursorW(None, cur_id) {
                        SetCursor(cur);
                        return LRESULT(1);
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as i16) as i32;
                if let Some(st) = state_mut(hwnd) {
                    let max_s = st.results.len().saturating_sub(MAX_VISIBLE_ROWS);
                    if max_s > 0 {
                        let next = if delta > 0 {
                            st.scroll.saturating_sub(1)
                        } else {
                            (st.scroll + 1).min(max_s)
                        };
                        if next != st.scroll {
                            st.scroll = next;
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let mut clear_query = false;
                let mut focus_edit = false;
                let mut pick_owner = None;
                if let Some(st) = state_mut(hwnd) {
                    if st.closing {
                        return LRESULT(0);
                    }
                    let x = (lparam.0 & 0xFFFF) as i16 as f32 / st.scale;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / st.scale;
                    if !st.query.is_empty()
                        && x >= st.width_dip - PAD - 26.0
                        && x <= st.width_dip - PAD
                        && y >= PAD
                        && y <= PAD + SEARCH_H
                    {
                        clear_query = true;
                        focus_edit = true;
                    } else if x >= PAD
                        && x <= st.width_dip - PAD
                        && y >= PAD
                        && y <= PAD + SEARCH_H
                    {
                        focus_edit = true;
                    } else if y >= LIST_TOP && x >= PAD && x <= st.width_dip - PAD {
                        let rel = ((y - LIST_TOP) / ROW_H).floor() as isize;
                        if rel >= 0 && (rel as usize) < MAX_VISIBLE_ROWS {
                            let idx = st.scroll + rel as usize;
                            if let Some(&tab) = st.results.get(idx) {
                                st.selected_idx = idx;
                                st.picked_tab = Some(tab);
                                st.closing = true;
                                pick_owner = Some(st.owner_hwnd);
                            }
                        }
                    }
                }
                if clear_query {
                    if let Ok(edit) = GetDlgItem(hwnd, EDIT) {
                        let _ = SetWindowTextW(edit, w!(""));
                    }
                }
                if focus_edit {
                    if let Ok(edit) = GetDlgItem(hwnd, EDIT) {
                        let _ = SetFocus(edit);
                    }
                }
                if let Some(owner) = pick_owner {
                    let _ = PostMessageW(owner, PICK, WPARAM(0), LPARAM(0));
                }
                LRESULT(0)
            }
            WM_NCDESTROY => {
                if let Ok(edit) = GetDlgItem(hwnd, EDIT) {
                    let _ = RemoveWindowSubclass(edit, Some(edit_proc), 1);
                }
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut FindState;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                if !ptr.is_null() {
                    let st = Box::from_raw(ptr);
                    if let Some(ref d2d) = st.d2d {
                        let target: ID2D1RenderTarget = d2d.rt.clone().into();
                        d2d_kit::release_render_target_brushes(&target);
                        icons::release_factory_cache(&d2d._factory);
                    }
                    if !st.font.0.is_null() {
                        let _ = DeleteObject(st.font);
                    }
                    if !st.field_brush.0.is_null() {
                        let _ = DeleteObject(st.field_brush);
                    }
                    drop(st);
                }
                FIND_HWND.with(|s| {
                    if let Ok(mut guard) = s.try_borrow_mut() {
                        if guard.is_some_and(|h| h == hwnd) {
                            *guard = None;
                        }
                    }
                });
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub unsafe fn open(owner_hwnd: HWND) {
        let existing = FIND_HWND.with(|s| s.try_borrow().ok().and_then(|g| *g));
        if let Some(existing) = existing {
            if IsWindow(existing).as_bool()
                && GetParent(existing).ok() == Some(owner_hwnd)
                && state(existing).is_some_and(|st| !st.closing)
            {
                if let Ok(edit) = GetDlgItem(existing, EDIT) {
                    let _ = SetFocus(edit);
                    let _ = SendMessageW(edit, EM_SETSEL, WPARAM(0), LPARAM(-1));
                }
                return;
            }
        }
        close(owner_hwnd);

        let Ok(hinst) = GetModuleHandleW(None) else {
            return;
        };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(find_wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: FIND_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let scale = GetDpiForWindow(owner_hwnd).max(96) as f32 / 96.0;
        let mut crc = RECT::default();
        let _ = GetClientRect(owner_hwnd, &mut crc);
        let client_w = (crc.right - crc.left).max(1) as f32 / scale;
        let _ = compute_settings_layout(client_w);
        let width_dip = POPUP_W.min((client_w - 20.0).max(220.0));
        let dark = SETTINGS_WIN.with(|slot| {
            slot.try_borrow()
                .ok()
                .is_some_and(|s| s.as_ref().is_some_and(|st| resolve_dark(&st.config)))
        });
        let init_results = matches("");
        let px = |dip: f32| (dip * scale).round() as i32;
        let h_dip = popup_height_dip(init_results.len());

        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            FIND_CLASS,
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
            px(10.0),
            px(10.0),
            px(width_dip),
            px(h_dip),
            owner_hwnd,
            None,
            hinst,
            None,
        ) else {
            return;
        };

        let font = CreateFontW(
            -px(13.0),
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
        let field_brush = CreateSolidBrush(rgb_to_colorref(search_bg_rgb(dark)));
        let st = Box::new(FindState {
            owner_hwnd,
            dark,
            scale,
            width_dip,
            height_dip: h_dip,
            font,
            field_brush,
            query: String::new(),
            results: init_results,
            selected_idx: 0,
            hover_idx: None,
            hover_clear: false,
            hover_search: false,
            scroll: 0,
            tracking_mouse: false,
            closing: false,
            picked_tab: None,
            d2d: init_find_d2d(hwnd).ok(),
        });
        let ptr = Box::into_raw(st);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        FIND_HWND.with(|s| {
            if let Ok(mut guard) = s.try_borrow_mut() {
                *guard = Some(hwnd);
            }
        });

        let edit_w = (width_dip - PAD * 2.0 - 52.0).max(80.0);
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32),
            px(PAD + 28.0),
            px(PAD + 7.0),
            px(edit_w),
            px(18.0),
            hwnd,
            HMENU(EDIT as usize as *mut _),
            hinst,
            None,
        )
        .unwrap_or_default();
        if !edit.is_invalid() {
            let _ = SendMessageW(edit, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(0));
            let _ = SendMessageW(edit, EM_SETLIMITTEXT, WPARAM(80), LPARAM(0));
            let _ = SetWindowTheme(
                edit,
                if dark {
                    w!("DarkMode_Explorer")
                } else {
                    w!("Explorer")
                },
                PCWSTR::null(),
            );
            let _ = SetWindowSubclass(edit, Some(edit_proc), 1, hwnd.0 as usize);
            let _ = ShowWindow(edit, SW_SHOW);
            let _ = SetFocus(edit);
        } else {
            let _ = ShowWindow(hwnd, SW_HIDE);
            close(owner_hwnd);
            return;
        }
        let _ = SetWindowPos(
            hwnd,
            HWND_TOP,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let _ = InvalidateRect(hwnd, None, false);
    }

    #[test]
    fn settings_find_aliases_and_titles() {
        assert_eq!(matches("磁盘 ntfs"), [SettingsTab::FileSearch]);
        assert_eq!(matches("隐藏 图标"), [SettingsTab::Trigger]);
        assert_eq!(matches("Markdown"), [SettingsTab::Notes]);
        assert!(matches("not-a-setting").is_empty());
        for tab in ALL_TABS_ORDERED {
            assert!(matches(tab.label()).contains(&tab));
        }
    }
}

unsafe fn navigate_settings(st: &mut SettingsState, next_tab: SettingsTab) {
    set_interaction(st, SettingsInteraction::Idle);
    st.tab = next_tab;
    st.scroll_y = 0.0;
    st.hover_widget = None;
    if next_tab == SettingsTab::Storage {
        st.clear_snap.feedback = None;
        request_clear_preview(st);
    } else if next_tab == SettingsTab::FileSearch {
        let _ = PostMessageW(st.owner_hwnd, WM_SETTINGS_ACTION_FILE_SEARCH, WPARAM(4), LPARAM(0));
    }
    let _ = InvalidateRect(st.hwnd, None, false);
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                settings_find::close(hwnd);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        settings_find::PICK | settings_find::CLOSE => {
            let target = settings_find::selected(hwnd);
            if msg == settings_find::PICK && target.is_none() {
                return LRESULT(0);
            }
            settings_find::close(hwnd);
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(hwnd);
            if let Some(tab) = target.filter(|_| msg == settings_find::PICK) {
                SETTINGS_WIN.with(|slot| {
                    if let Ok(mut guard) = slot.try_borrow_mut() {
                        if let Some(st) = guard.as_mut() {
                            navigate_settings(st, tab);
                        }
                    }
                });
                widget_detail_view::close(hwnd);
                zone_editor_view::close(hwnd);
                sync_notes_view_for_current_tab(hwnd);
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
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
        WM_SHELL_ICON_READY => {
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_CLEAR_CONFIRM {
                SETTINGS_WIN.with(|slot| {
                    if let Ok(mut guard) = slot.try_borrow_mut() {
                        if let Some(ref mut st) = *guard {
                            cancel_clear_confirm(st);
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as i32;
            SETTINGS_WIN.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut st) = *guard {
                        if st.tab == SettingsTab::Storage && st.is_source_menu_open() {
                            let total_rows = 1 + st.clear_snap.sources.len();
                            let max_scroll = total_rows.saturating_sub(CLEAR_SOURCE_MENU_MAX_ROWS);
                            if max_scroll > 0 {
                                if let SettingsInteraction::SourceMenu { ref mut scroll, .. } = st.interaction {
                                    let next = if delta > 0 {
                                        scroll.saturating_sub(1)
                                    } else {
                                        (*scroll + 1).min(max_scroll)
                                    };
                                    if next != *scroll {
                                        *scroll = next;
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                }
                            }
                        } else if !widget_detail_view::is_open()
                            && !zone_editor_view::is_open()
                            && !notes_view::is_open()
                        {
                            let (client_w, win_h) = st
                                .d2d
                                .as_ref()
                                .map(|d| {
                                    let sz = d.rt.GetSize();
                                    (sz.width, sz.height)
                                })
                                .unwrap_or((CLIENT_W_DIP as f32, CLIENT_H_DIP as f32));
                            let layout = compute_settings_layout(client_w);
                            let max_scroll =
                                max_scroll_for_tab_cfg(st.tab, &st.config, win_h, layout.top_bar_h);
                            if max_scroll > 0.0 {
                                let step = (delta as f32 / 120.0) * 44.0;
                                let next = (st.scroll_y - step).clamp(0.0, max_scroll);
                                if (next - st.scroll_y).abs() > 0.25 {
                                    st.scroll_y = next;
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_SIZE => {
            settings_find::close(hwnd);
            let w = (lparam.0 & 0xFFFF) as u32;
            let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
            if w > 0 && h > 0 {
                let mut client_w = CLIENT_W_DIP as f32;
                SETTINGS_WIN.with(|slot| {
                    if let Ok(mut guard) = slot.try_borrow_mut() {
                        if let Some(ref mut st) = *guard {
                            if matches!(
                                st.interaction,
                                SettingsInteraction::HotkeyMenu { .. }
                                    | SettingsInteraction::SourceMenu { .. }
                            ) {
                                set_interaction(st, SettingsInteraction::Idle);
                            }
                            if let Some(ref d2d) = st.d2d {
                                let _ = d2d.rt.Resize(&D2D_SIZE_U { width: w, height: h });
                                let sz = d2d.rt.GetSize();
                                client_w = sz.width;
                                let layout = compute_settings_layout(sz.width);
                                let max_s = max_scroll_for_tab_cfg(
                                    st.tab,
                                    &st.config,
                                    sz.height,
                                    layout.top_bar_h,
                                );
                                st.scroll_y = st.scroll_y.clamp(0.0, max_s);
                            }
                        }
                    }
                });
                let layout = compute_settings_layout(client_w);
                let _ = InvalidateRect(hwnd, None, false);
                widget_detail_view::sync_bounds(hwnd);
                zone_editor_view::sync_bounds(hwnd);
                notes_view::sync_bounds(hwnd, layout.nav_w, layout.top_bar_h);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            settings_find::close(hwnd);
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
            let mut client_w = CLIENT_W_DIP as f32;
            SETTINGS_WIN.with(|slot| {
                if let Ok(guard) = slot.try_borrow() {
                    if let Some(ref st) = *guard {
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
                            client_w = d2d.rt.GetSize().width;
                        }
                    }
                }
            });
            let layout = compute_settings_layout(client_w);
            widget_detail_view::sync_bounds(hwnd);
            zone_editor_view::sync_bounds(hwnd);
            notes_view::sync_bounds(hwnd, layout.nav_w, layout.top_bar_h);
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let dpi = GetDpiForWindow(hwnd);
            let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
            let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
            let raw_y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
            let mut need_track = false;
            SETTINGS_WIN.with(|slot| {
                let Ok(mut guard) = slot.try_borrow_mut() else {
                    return;
                };
                if let Some(ref mut st) = *guard {
                    if !st.tracking_mouse {
                        st.tracking_mouse = true;
                        need_track = true;
                    }
                    let (client_w, win_h) = st
                        .d2d
                        .as_ref()
                        .map(|d| {
                            let sz = d.rt.GetSize();
                            (sz.width, sz.height)
                        })
                        .unwrap_or((CLIENT_W_DIP as f32, CLIENT_H_DIP as f32));
                    let layout = compute_settings_layout(client_w);
                    let cx = layout.cx;
                    let cr = layout.cr;
                    let y = raw_y - layout.top_bar_h + st.scroll_y;
                    let content_h = (win_h - layout.top_bar_h + st.scroll_y).max(win_h);

                    if st.is_dragging_opacity() && st.tab == SettingsTab::Appearance {
                        let next = opacity_percent_from_x(cr, x);
                        if st.config.appearance.bg_opacity_percent != next {
                            st.config.appearance.bg_opacity_percent = next;
                            push_config_update(st);
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    } else if st.is_dragging_edge_bar_width() && st.tab == SettingsTab::Trigger {
                        let next = edge_bar_width_from_x(cr, x);
                        if st.config.trigger.edge_bar_width_px != next {
                            st.config.trigger.edge_bar_width_px = next;
                            push_config_update(st);
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    } else if st.is_dragging_edge_bar_height() && st.tab == SettingsTab::Trigger {
                        let next = edge_bar_height_from_x(cr, x);
                        if st.config.trigger.edge_bar_height_px != next {
                            st.config.trigger.edge_bar_height_px = next;
                            push_config_update(st);
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    } else if let Some(field) = st.hotkey_menu_field() {
                        let next_hover = hotkey_menu_item_at(cr, field, x, y);
                        if st.hotkey_menu_hover() != next_hover {
                            st.interaction = SettingsInteraction::HotkeyMenu {
                                field,
                                hover_idx: next_hover,
                            };
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    } else if st.tab == SettingsTab::Storage && st.is_source_menu_open() {
                        let total_rows = 1 + st.clear_snap.sources.len();
                        let scroll = st.source_menu_scroll();
                        let next_hover = clear_source_menu_row_at(
                            cx,
                            cr,
                            content_h,
                            total_rows,
                            scroll,
                            x,
                            y,
                        );
                        if st.source_menu_hover() != next_hover {
                            st.interaction = SettingsInteraction::SourceMenu {
                                scroll,
                                hover_idx: next_hover,
                            };
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    } else {
                        let next_tab = nav_tab_at(client_w, x, raw_y);
                        let next_widget = if st.tab == SettingsTab::DesktopWidgets
                            && !widget_detail_view::is_open()
                            && next_tab.is_none()
                        {
                            classify_widget_list_hover(
                                cx,
                                cr,
                                win_h,
                                y,
                                x,
                                st.config.desktop_widgets.widgets.len(),
                                st.widget_page,
                            )
                        } else {
                            None
                        };
                        if st.hover_tab != next_tab || st.hover_widget != next_widget {
                            st.hover_tab = next_tab;
                            st.hover_widget = next_widget;
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                }
            });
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
            SETTINGS_WIN.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut st) = *guard {
                        st.tracking_mouse = false;
                        let mut dirty = false;
                        if st.hover_tab.is_some() || st.hover_widget.is_some() {
                            st.hover_tab = None;
                            st.hover_widget = None;
                            dirty = true;
                        }
                        if let SettingsInteraction::SourceMenu { ref mut hover_idx, .. } = st.interaction {
                            if hover_idx.is_some() {
                                *hover_idx = None;
                                dirty = true;
                            }
                        }
                        if dirty {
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
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut st) = *guard {
                        if st.is_dragging_any_slider() {
                            set_interaction(st, SettingsInteraction::Idle);
                            stopped = true;
                        }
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
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut st) = *guard {
                        if st.interaction != SettingsInteraction::Idle {
                            set_interaction(st, SettingsInteraction::Idle);
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = (wparam.0 & 0xFFFF) as u32;
            if vk == b'F' as u32
                && GetKeyState(VK_CONTROL.0 as i32) < 0
                && SETTINGS_WIN.with(|slot| {
                    slot.try_borrow()
                        .ok()
                        .is_some_and(|g| g.as_ref().is_some_and(|st| st.recording_hotkey().is_none()))
                })
            {
                settings_find::open(hwnd);
                return LRESULT(0);
            }
            if vk == VK_ESCAPE.0 as u32 && widget_detail_view::is_open() {
                widget_detail_view::close(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
                return LRESULT(0);
            }
            if vk == VK_ESCAPE.0 as u32 && zone_editor_view::is_open() {
                zone_editor_view::close(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
                return LRESULT(0);
            }
            let mut handled = false;
            SETTINGS_WIN.with(|slot| {
                let Ok(mut guard) = slot.try_borrow_mut() else {
                    return;
                };
                if let Some(ref mut st) = *guard {
                    if let Some(field) = st.recording_hotkey() {
                        handled = true;
                        if vk == VK_ESCAPE.0 as u32 {
                            set_interaction(st, SettingsInteraction::Idle);
                            let _ = InvalidateRect(hwnd, None, false);
                            return;
                        }
                        let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                        let alt = GetKeyState(VK_MENU.0 as i32) < 0;
                        let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                        let win = GetKeyState(VK_LWIN.0 as i32) < 0
                            || GetKeyState(VK_RWIN.0 as i32) < 0;
                        if !(ctrl || alt || shift || win)
                            && field != HotkeyField::Open
                            && (vk == VK_BACK.0 as u32 || vk == VK_DELETE.0 as u32)
                        {
                            match field {
                                HotkeyField::Pause => st.config.hotkey.pause = "Off".to_string(),
                                HotkeyField::QuickNote => st.config.hotkey.quick_note = "Off".to_string(),
                                HotkeyField::FileSearch => {
                                    st.config.hotkey.file_search = "Off".to_string()
                                }
                                HotkeyField::Open => {}
                            }
                            set_interaction(st, SettingsInteraction::Idle);
                            push_config_update(st);
                            let _ = InvalidateRect(hwnd, None, false);
                            return;
                        }
                        if let Some(spec) = format_hotkey_from_vk(ctrl, alt, shift, win, vk) {
                            match field {
                                HotkeyField::Open => st.config.hotkey.open = spec,
                                HotkeyField::Pause => st.config.hotkey.pause = spec,
                                HotkeyField::FileSearch => st.config.hotkey.file_search = spec,
                                HotkeyField::QuickNote => st.config.hotkey.quick_note = spec,
                            }
                            set_interaction(st, SettingsInteraction::Idle);
                            push_config_update(st);
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    } else if vk == VK_ESCAPE.0 as u32 && st.interaction != SettingsInteraction::Idle {
                        set_interaction(st, SettingsInteraction::Idle);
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
            let raw_y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
            let mut bounds = RECT::default();
            let _ = GetClientRect(hwnd, &mut bounds);
            let nav = compute_settings_layout(bounds.right as f32 / scale);
            let search_right = if nav.viewport == SettingsViewport::Narrow {
                narrow_top_bar_items(bounds.right as f32 / scale)[0].1.left - 2.0
            } else {
                nav.nav_w
            };
            if x < search_right && raw_y < 43.0 {
                settings_find::open(hwnd);
                return LRESULT(0);
            }
            settings_find::close(hwnd);
            let mut pending_launch: Option<WidgetLaunch> = None;
            let mut pending_close_detail = false;
            let mut pending_close_zone_editor = false;
            let mut pending_sync_notes = false;
            let mut pending_zone_editor: Option<(DesktopZonesConfig, bool)> = None;
            let mut pending_edge_bar_color_pick: Option<String> = None;

            SETTINGS_WIN.with(|slot| {
                let Ok(mut guard) = slot.try_borrow_mut() else {
                    return;
                };
                if let Some(ref mut st) = *guard {
                    let (client_w, win_h) = st
                        .d2d
                        .as_ref()
                        .map(|d| {
                            let sz = d.rt.GetSize();
                            (sz.width, sz.height)
                        })
                        .unwrap_or((CLIENT_W_DIP as f32, CLIENT_H_DIP as f32));
                    let layout = compute_settings_layout(client_w);
                    let cx = layout.cx;
                    let cr = layout.cr;
                    let y = raw_y - layout.top_bar_h + st.scroll_y;
                    let content_h = (win_h - layout.top_bar_h + st.scroll_y).max(win_h);

                    // If a hotkey dropdown menu is open, handle menu selection or dismissal first.
                    if let Some(field) = st.hotkey_menu_field() {
                        if let Some(idx) = hotkey_menu_item_at(cr, field, x, y) {
                            let (_, spec) = hotkey_presets(field)[idx];
                            if spec == HOTKEY_CUSTOM_SENTINEL {
                                set_interaction(st, SettingsInteraction::HotkeyRecording(field));
                            } else {
                                set_interaction(st, SettingsInteraction::Idle);
                                match field {
                                    HotkeyField::Open => st.config.hotkey.open = spec.to_string(),
                                    HotkeyField::Pause => st.config.hotkey.pause = spec.to_string(),
                                    HotkeyField::QuickNote => st.config.hotkey.quick_note = spec.to_string(),
                                    HotkeyField::FileSearch => {
                                        st.config.hotkey.file_search = spec.to_string()
                                    }
                                }
                                push_config_update(st);
                            }
                            let _ = InvalidateRect(hwnd, None, false);
                            return;
                        }
                        let anchor = hotkey_dropdown_rect(cr, hotkey_row_y(field));
                        set_interaction(st, SettingsInteraction::Idle);
                        let _ = InvalidateRect(hwnd, None, false);
                        if rect_contains(anchor, x, y) {
                            return;
                        }
                    }

                    // If the Storage source-app dropdown is open, handle selection or dismissal first.
                    if st.tab == SettingsTab::Storage && st.is_source_menu_open() {
                        let total_rows = 1 + st.clear_snap.sources.len();
                        let scroll = st.source_menu_scroll();
                        if let Some(idx) = clear_source_menu_row_at(
                            cx,
                            cr,
                            content_h,
                            total_rows,
                            scroll,
                            x,
                            y,
                        ) {
                            set_interaction(st, SettingsInteraction::Idle);
                            st.clear_draft.source = if idx == 0 {
                                ClearSourceFilter::All
                            } else if let Some(stat) = st.clear_snap.sources.get(idx - 1) {
                                if stat.key.is_empty() {
                                    ClearSourceFilter::Unknown
                                } else {
                                    ClearSourceFilter::App(stat.key.clone())
                                }
                            } else {
                                ClearSourceFilter::All
                            };
                            st.clear_snap.feedback = None;
                            request_clear_preview(st);
                            let _ = InvalidateRect(hwnd, None, false);
                            return;
                        }
                        let anchor = clear_source_trigger_rect(cx, cr);
                        set_interaction(st, SettingsInteraction::Idle);
                        let _ = InvalidateRect(hwnd, None, false);
                        if rect_contains(anchor, x, y) {
                            return;
                        }
                    }

                    // Responsive Navigation click (Wide sidebar / Compact rail / Narrow top bar)
                    let in_nav_zone = match layout.viewport {
                        SettingsViewport::Wide | SettingsViewport::Compact => x < layout.nav_w,
                        SettingsViewport::Narrow => raw_y < layout.top_bar_h,
                    };
                    if in_nav_zone {
                        set_interaction(st, SettingsInteraction::Idle);
                        if layout.viewport != SettingsViewport::Narrow && raw_y >= win_h - 42.0 {
                            if widget_detail_view::is_open() {
                                pending_close_detail = true;
                            }
                            if zone_editor_view::is_open() {
                                pending_close_zone_editor = true;
                            }
                            st.tab = SettingsTab::About;
                            st.scroll_y = 0.0;
                            st.hover_widget = None;
                            pending_sync_notes = true;
                            let _ = InvalidateRect(hwnd, None, false);
                            return;
                        }
                        if let Some(next_tab) = nav_tab_at(client_w, x, raw_y) {
                            if widget_detail_view::is_open() {
                                pending_close_detail = true;
                            }
                            if zone_editor_view::is_open() {
                                pending_close_zone_editor = true;
                            }
                            navigate_settings(st, next_tab);
                            pending_sync_notes = true;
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
                            } else if edge_bar_style_visible(&st.config.trigger)
                                && rect_contains(
                                    edge_bar_slider_hit_rect(cr, EDGE_BAR_WIDTH_ROW_Y),
                                    x,
                                    y,
                                )
                            {
                                set_interaction(st, SettingsInteraction::EdgeBarWidthDrag);
                                let _ = SetCapture(hwnd);
                                let next = edge_bar_width_from_x(cr, x);
                                if st.config.trigger.edge_bar_width_px != next {
                                    st.config.trigger.edge_bar_width_px = next;
                                    changed = true;
                                }
                            } else if edge_bar_style_visible(&st.config.trigger)
                                && rect_contains(
                                    edge_bar_slider_hit_rect(cr, EDGE_BAR_HEIGHT_ROW_Y),
                                    x,
                                    y,
                                )
                            {
                                set_interaction(st, SettingsInteraction::EdgeBarHeightDrag);
                                let _ = SetCapture(hwnd);
                                let next = edge_bar_height_from_x(cr, x);
                                if st.config.trigger.edge_bar_height_px != next {
                                    st.config.trigger.edge_bar_height_px = next;
                                    changed = true;
                                }
                            } else if edge_bar_style_visible(&st.config.trigger)
                                && (EDGE_BAR_COLOR_ROW_Y..EDGE_BAR_COLOR_ROW_Y + TRIGGER_ROW_H)
                                    .contains(&y)
                            {
                                if let Some(preset_hex) = edge_bar_preset_at(cr, x, y) {
                                    if !st
                                        .config
                                        .trigger
                                        .edge_bar_color
                                        .eq_ignore_ascii_case(preset_hex)
                                    {
                                        st.config.trigger.edge_bar_color = preset_hex.to_string();
                                        changed = true;
                                    }
                                } else if rect_contains(edge_bar_custom_color_btn_rect(cr), x, y) {
                                    pending_edge_bar_color_pick =
                                        Some(st.config.trigger.edge_bar_color.clone());
                                }
                            } else if let Some(trig_row) = trigger_row_at_y(&st.config.trigger, y) {
                                if let Some(choice) =
                                    trigger_choice(&st.config.trigger, trig_row, cr, x, y)
                                {
                                    (TRIGGER_ROWS[trig_row as usize].apply)(
                                        &mut st.config.trigger,
                                        choice,
                                    );
                                    let max_s = max_scroll_for_tab_cfg(
                                        st.tab,
                                        &st.config,
                                        win_h,
                                        layout.top_bar_h,
                                    );
                                    st.scroll_y = st.scroll_y.clamp(0.0, max_s);
                                    changed = true;
                                }
                            }
                        }
                        SettingsTab::Shortcuts => match row {
                            0..=3 => {
                                let field = match row {
                                    0 => HotkeyField::Open,
                                    1 => HotkeyField::Pause,
                                    2 => HotkeyField::FileSearch,
                                    _ => HotkeyField::QuickNote,
                                };
                                let ry = hotkey_row_y(field);
                                let drop_r = hotkey_dropdown_rect(cr, ry);
                                let custom_r = hotkey_custom_btn_rect(cr, ry);
                                if rect_contains(custom_r, x, y) {
                                    let next = if st.recording_hotkey() == Some(field) {
                                        SettingsInteraction::Idle
                                    } else {
                                        SettingsInteraction::HotkeyRecording(field)
                                    };
                                    set_interaction(st, next);
                                    let _ = InvalidateRect(hwnd, None, false);
                                } else if rect_contains(drop_r, x, y) {
                                    let bottom = hotkey_menu_rect(cr, field).bottom;
                                    st.scroll_y = st.scroll_y.max(bottom + layout.top_bar_h + 4.0 - win_h);
                                    set_interaction(
                                        st,
                                        SettingsInteraction::HotkeyMenu {
                                            field,
                                            hover_idx: None,
                                        },
                                    );
                                    let _ = InvalidateRect(hwnd, None, false);
                                } else if st.recording_hotkey().is_some() {
                                    set_interaction(st, SettingsInteraction::Idle);
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                            4 => {
                                set_hotkey_recording(st, None);
                                st.config.hotkey.auto_paste = !st.config.hotkey.auto_paste;
                                changed = true;
                            }
                            5 => {
                                set_hotkey_recording(st, None);
                                st.config.performance.ocr_enabled =
                                    !st.config.performance.ocr_enabled;
                                changed = true;
                            }
                            7 => {
                                set_hotkey_recording(st, None);
                                st.config.hotkey.remember_view = !st.config.hotkey.remember_view;
                                changed = true;
                            }
                            _ => {
                                if st.recording_hotkey().is_some() {
                                    set_interaction(st, SettingsInteraction::Idle);
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                        },
                        SettingsTab::Appearance => match row {
                            0 => {
                                // Segmented control [竖版 | 横版] at [cr - 168 .. cr]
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
                                // 3-choice theme segmented control [浅色 | 深色 | 自动]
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
                                    set_interaction(st, SettingsInteraction::OpacityDrag);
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
                                match classify_widget_list_click(cx, cr, win_h_dip, y, x, cards_len, st.widget_page) {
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
                            7 => {
                                pending_zone_editor = Some((
                                    st.config.desktop_zones.clone(),
                                    resolve_dark(&st.config),
                                ));
                            }
                            _ => {}
                        },
                        SettingsTab::FileSearch => {
                            if y >= FILE_SEARCH_DRIVE_PILLS_Y - 4.0 {
                                let drives = file_search_drive_list(
                                    &st.file_search_status,
                                    &st.config.file_search.excluded_drives,
                                );
                                for (drive, rect) in file_search_drive_pill_rects(cx, cr, &drives) {
                                    if rect_contains(rect, x, y) {
                                        st.config.file_search.toggle_drive(drive);
                                        changed = true;
                                        break;
                                    }
                                }
                            } else if y >= 62.0 && y < FILE_SEARCH_DRIVES_HEADER_Y - 6.0 {
                                match row {
                                    0 => {
                                        let next = !st.config.file_search.enabled;
                                        st.config.file_search.enabled = next;
                                        changed = true;
                                        let _ = PostMessageW(
                                            st.owner_hwnd,
                                            WM_SETTINGS_ACTION_FILE_SEARCH,
                                            WPARAM(if next { 1 } else { 2 }),
                                            LPARAM(0),
                                        );
                                    }
                                    1 => {
                                        st.config.file_search.filter_noise =
                                            !st.config.file_search.filter_noise;
                                        changed = true;
                                    }
                                    2 => {
                                        st.config.file_search.max_results =
                                            match st.config.file_search.max_results {
                                                0..=30 => 50,
                                                31..=50 => 100,
                                                51..=100 => 200,
                                                _ => 30,
                                            };
                                        changed = true;
                                    }
                                    3 => {
                                        st.tab = SettingsTab::Shortcuts;
                                        st.scroll_y = 0.0;
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    4 => {
                                        let action =
                                            if st.file_search_status.running { 3 } else { 4 };
                                        let _ = PostMessageW(
                                            st.owner_hwnd,
                                            WM_SETTINGS_ACTION_FILE_SEARCH,
                                            WPARAM(action),
                                            LPARAM(0),
                                        );
                                    }
                                    _ => {}
                                }
                            }
                        }
                        SettingsTab::Notifications => {
                            if y >= 62.0 && y < 454.0 {
                                match row {
                                    0 => {
                                        st.config.notifications.enabled =
                                            !st.config.notifications.enabled;
                                        changed = true;
                                    }
                                    1 => {
                                        st.config.notifications.island_banner =
                                            !st.config.notifications.island_banner;
                                        changed = true;
                                    }
                                    2 => {
                                        let left = cr - NOTIF_DURATION_SEGMENT_W;
                                        let cell_w = NOTIF_DURATION_SEGMENT_W
                                            / NOTIF_DURATION_OPTIONS.len() as f32;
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
                                }
                            } else if y >= NOTIF_MODE_TOP
                                && y <= NOTIF_MODE_TOP + NOTIF_MODE_H
                                && x >= cx
                                && x <= cr
                            {
                                let mid = cx + (cr - cx) * 0.5;
                                let next_mode = if x < mid {
                                    NotificationAppFilterMode::AllExceptDisabled
                                } else {
                                    NotificationAppFilterMode::OnlyEnabled
                                };
                                if st.config.notifications.app_filter_mode != next_mode {
                                    st.config.notifications.app_filter_mode = next_mode;
                                    changed = true;
                                }
                            } else if y >= NOTIF_APPS_GRID_TOP && x >= cx && x <= cr {
                                let rel_y = y - NOTIF_APPS_GRID_TOP;
                                let grid_row = (rel_y / NOTIF_APPS_STRIDE_Y).floor() as usize;
                                let in_row_y = rel_y - grid_row as f32 * NOTIF_APPS_STRIDE_Y;
                                if in_row_y <= NOTIF_APPS_ROW_H {
                                    let col_w = ((cr - cx - NOTIF_APPS_COL_GAP) * 0.5).max(80.0);
                                    let col = if x <= cx + col_w {
                                        Some(0usize)
                                    } else if x >= cx + col_w + NOTIF_APPS_COL_GAP {
                                        Some(1usize)
                                    } else {
                                        None
                                    };
                                    if let Some(col) = col {
                                        let idx = grid_row * 2 + col;
                                        let apps = notification_known_apps(&st.config);
                                        if let Some(app_name) = apps.get(idx) {
                                            st.config.notifications.toggle_app_allowed(app_name);
                                            changed = true;
                                        }
                                    }
                                }
                            }
                        }
                        SettingsTab::Notes => {}
                        SettingsTab::PopupBlocker => {
                            if y >= 62.0 && y < 286.0 {
                                match row {
                                    0 => {
                                        st.config.popup_blocker.enabled =
                                            !st.config.popup_blocker.enabled;
                                        changed = true;
                                    }
                                    1 => {
                                        st.config.popup_blocker.use_builtin_rules =
                                            !st.config.popup_blocker.use_builtin_rules;
                                        changed = true;
                                    }
                                    2 => {
                                        st.config.popup_blocker.notify_on_block =
                                            !st.config.popup_blocker.notify_on_block;
                                        changed = true;
                                    }
                                    3 => {
                                        let _ = PostMessageW(
                                            st.owner_hwnd,
                                            WM_SETTINGS_ACTION_PICK_POPUP,
                                            WPARAM(0),
                                            LPARAM(0),
                                        );
                                    }
                                    _ => {}
                                }
                            } else {
                                let rules_top = 320.0f32;
                                let rule_h = 34.0f32;
                                let rules_vis = st.config.popup_blocker.rules.len().min(8);
                                let rules_block_h = if rules_vis == 0 {
                                    36.0
                                } else {
                                    rules_vis as f32 * rule_h
                                };
                                if rules_vis > 0
                                    && y >= rules_top
                                    && y < rules_top + rules_block_h
                                {
                                    let idx = ((y - rules_top) / rule_h).floor() as usize;
                                    if idx < rules_vis {
                                        if x >= cr - 48.0 && x <= cr {
                                            let rid = st.config.popup_blocker.rules[idx].id.clone();
                                            st.config.popup_blocker.rules.remove(idx);
                                            PopupBlockerWorker::remove_log_for_rule(&rid);
                                            changed = true;
                                        } else if x >= cr - 104.0 && x < cr - 50.0 {
                                            st.config.popup_blocker.rules[idx].enabled =
                                                !st.config.popup_blocker.rules[idx].enabled;
                                            changed = true;
                                        }
                                    }
                                } else {
                                    let log_top = rules_top + rules_block_h + 38.0;
                                    let log_h = 32.0f32;
                                    let logs = PopupBlockerWorker::recent_log_snapshot();
                                    let log_vis = logs.len().min(6);
                                    if log_vis > 0
                                        && y >= log_top
                                        && y < log_top + log_vis as f32 * log_h
                                    {
                                        let idx = ((y - log_top) / log_h).floor() as usize;
                                        if idx < log_vis && x >= cr - 56.0 && x <= cr {
                                            let rid = logs[idx].rule_id.clone();
                                            if st.config.popup_blocker.allow_rule(&rid) {
                                                PopupBlockerWorker::remove_log_for_rule(&rid);
                                                changed = true;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        SettingsTab::Storage => {
                            if y >= STORAGE_ROW_TOP && y < STORAGE_ROW_TOP + STORAGE_ROW_H * 4.0 {
                                let srow = ((y - STORAGE_ROW_TOP) / STORAGE_ROW_H).floor() as usize;
                                cancel_clear_confirm(st);
                                match srow {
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
                                }
                            } else if y >= CLEAR_CARD_TOP && y <= CLEAR_CARD_BOTTOM {
                                // Reset link in card header
                                if !st.clear_draft.is_default()
                                    && rect_contains(clear_reset_btn_rect(cr), x, y)
                                {
                                    st.clear_draft = ClearDraftFilter::default();
                                    st.clear_snap.feedback = None;
                                    cancel_clear_confirm(st);
                                    request_clear_preview(st);
                                } else if (CLEAR_TIME_TOP..=CLEAR_TIME_TOP + CLEAR_TIME_H).contains(&y) {
                                    for (preset, r) in clear_time_cell_rects(cx, cr) {
                                        if rect_contains(r, x, y) {
                                            if st.clear_draft.time != preset {
                                                st.clear_draft.time = preset;
                                                st.clear_snap.feedback = None;
                                                cancel_clear_confirm(st);
                                                request_clear_preview(st);
                                            }
                                            break;
                                        }
                                    }
                                } else if (CLEAR_TYPE_TOP..=CLEAR_TYPE_TOP + CLEAR_TYPE_H).contains(&y) {
                                    for (ty, r) in clear_type_cell_rects(cx, cr) {
                                        if rect_contains(r, x, y) {
                                            if st.clear_draft.type_filter != ty {
                                                st.clear_draft.type_filter = ty;
                                                st.clear_snap.feedback = None;
                                                cancel_clear_confirm(st);
                                                request_clear_preview(st);
                                            }
                                            break;
                                        }
                                    }
                                } else if rect_contains(clear_source_trigger_rect(cx, cr), x, y) {
                                    if st.is_source_menu_open() {
                                        set_interaction(st, SettingsInteraction::Idle);
                                    } else {
                                        set_interaction(
                                            st,
                                            SettingsInteraction::SourceMenu {
                                                scroll: 0,
                                                hover_idx: None,
                                            },
                                        );
                                        request_clear_preview(st);
                                    }
                                } else if (CLEAR_PROTECT_TOP..=CLEAR_PROTECT_TOP + CLEAR_PROTECT_H).contains(&y)
                                    && x >= cx + 16.0
                                    && x <= clear_ctrl_right(cr)
                                {
                                    st.clear_draft.protect_pinned_fav = !st.clear_draft.protect_pinned_fav;
                                    st.clear_snap.feedback = None;
                                    cancel_clear_confirm(st);
                                    request_clear_preview(st);
                                } else if rect_contains(clear_exec_btn_rect(cr), x, y) {
                                    if st.clear_snap.preview.match_count > 0 {
                                        if !st.is_clear_confirming() {
                                            set_interaction(st, SettingsInteraction::ClearConfirm);
                                            let _ = SetTimer(hwnd, TIMER_CLEAR_CONFIRM, 3000, None);
                                        } else {
                                            set_interaction(st, SettingsInteraction::Idle);
                                            let _ = PostMessageW(
                                                st.owner_hwnd,
                                                WM_SETTINGS_ACTION_CLEAR_EXECUTE,
                                                WPARAM(0),
                                                LPARAM(0),
                                            );
                                        }
                                    }
                                } else if st.is_clear_confirming() {
                                    cancel_clear_confirm(st);
                                }
                            } else if st.is_clear_confirming() {
                                cancel_clear_confirm(st);
                            }
                        }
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
                            // Action buttons inside Version Card
                            if (ABOUT_BTN_TOP - 2.0..=ABOUT_BTN_BOTTOM + 4.0).contains(&y) {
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
                            } else if (ABOUT_AUTOCHECK_Y..ABOUT_AUTOCHECK_Y + 56.0).contains(&y) {
                                st.config.auto_check_updates = !st.config.auto_check_updates;
                                changed = true;
                            } else if (ABOUT_REPO_Y..ABOUT_REPO_Y + 56.0).contains(&y) {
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
            if pending_close_zone_editor {
                zone_editor_view::close(hwnd);
            }
            if pending_sync_notes {
                sync_notes_view_for_current_tab(hwnd);
            }
            if let Some((cfg, dark)) = pending_zone_editor {
                let win_w = SETTINGS_WIN
                    .with(|slot| {
                        slot.try_borrow()
                            .ok()
                            .and_then(|g| g.as_ref().and_then(|st| st.d2d.as_ref().map(|d| d.rt.GetSize().width)))
                    })
                    .unwrap_or(CLIENT_W_DIP as f32);
                zone_editor_view::open(hwnd, cfg, dark, compute_settings_layout(win_w).nav_w);
            }
            if let Some(launch) = pending_launch {
                apply_widget_launch(hwnd, launch);
            }
            if let Some(current_hex) = pending_edge_bar_color_pick {
                if let Some(picked) = pick_edge_bar_color_hex(hwnd, &current_hex) {
                    SETTINGS_WIN.with(|slot| {
                        if let Ok(mut guard) = slot.try_borrow_mut() {
                            if let Some(ref mut st) = *guard {
                                st.config.trigger.edge_bar_color = picked;
                                push_config_update(st);
                            }
                        }
                    });
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_ZONE_EDITOR_ACTION => {
            if wparam.0 == 1 {
                if let Some(mut cfg) = zone_editor_view::take_save_request() {
                    cfg.normalize();
                    SETTINGS_WIN.with(|slot| {
                        if let Ok(mut guard) = slot.try_borrow_mut() {
                            if let Some(st) = guard.as_mut() {
                                st.config.desktop_zones = cfg;
                                push_config_update(st);
                            }
                        }
                    });
                }
            }
            zone_editor_view::close(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_WIDGET_DETAIL_ACTION => {
            if wparam.0 == 1 {
                if let Some((target, cfg)) = widget_detail_view::take_save_request() {
                    SETTINGS_WIN.with(|slot| {
                        if let Ok(mut guard) = slot.try_borrow_mut() {
                            if let Some(st) = guard.as_mut() {
                                let win_h = st
                                    .d2d
                                    .as_ref()
                                    .map(|d| unsafe { d.rt.GetSize().height })
                                    .unwrap_or(CLIENT_H_DIP as f32);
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
                                            let pages = st
                                                .config
                                                .desktop_widgets
                                                .widgets
                                                .len()
                                                .div_ceil(card_rows_per_page(win_h))
                                                .max(1);
                                            st.widget_page = pages - 1;
                                        }
                                    }
                                }
                                push_config_update(st);
                            }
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
            let mut need_recreate = false;
            SETTINGS_WIN.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut st) = *guard {
                        if paint_settings(st) {
                            need_recreate = true;
                        }
                    }
                }
            });
            let _ = EndPaint(hwnd, &ps);
            if need_recreate {
                SETTINGS_WIN.with(|slot| {
                    if let Ok(mut guard) = slot.try_borrow_mut() {
                        if let Some(ref mut st) = *guard {
                            if let Some(old) = st.d2d.take() {
                                let target: ID2D1RenderTarget = old.rt.clone().into();
                                d2d_kit::release_render_target_brushes(&target);
                                icons::release_factory_cache(&old._d2d);
                            }
                            st.d2d = init_settings_d2d(hwnd).ok();
                        }
                    }
                });
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            settings_find::close(hwnd);
            notes_view::close(hwnd);
            widget_detail_view::close(hwnd);
            zone_editor_view::close(hwnd);
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            settings_find::close(hwnd);
            notes_view::close(hwnd);
            widget_detail_view::close(hwnd);
            zone_editor_view::close(hwnd);
            SETTINGS_WIN.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(mut st) = guard.take() {
                        set_interaction(&mut st, SettingsInteraction::Idle);
                        if let Some(ref d2d) = st.d2d {
                            let target: ID2D1RenderTarget = d2d.rt.clone().into();
                            d2d_kit::release_render_target_brushes(&target);
                            icons::release_factory_cache(&d2d._d2d);
                        }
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
    let target: ID2D1RenderTarget = rt.clone().into();
    d2d_kit::cached_brush(&target, rgba)
}

/// Returns `true` if `EndDraw` reported `D2DERR_RECREATE_TARGET` and the render target must be recreated.
fn paint_settings(st: &SettingsState) -> bool {
    let Some(ref d2d) = st.d2d else {
        return false;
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
        let win_w = rt_size.width.max(MIN_CLIENT_W_DIP as f32);
        let win_h = rt_size.height.max(MIN_CLIENT_H_DIP as f32);
        let layout = compute_settings_layout(win_w);

        rt.BeginDraw();
        rt.Clear(Some(&c(pal.island_bg)));

        let Some(b_ink1) = mk_brush(rt, pal.ink_primary) else {
            return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
        };
        let Some(b_ink2) = mk_brush(rt, pal.ink_secondary) else {
            return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
        };
        let Some(b_ink3) = mk_brush(rt, pal.ink_muted) else {
            return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
        };
        let Some(b_hair) = mk_brush(rt, pal.hairline) else {
            return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
        };
        let Some(b_sel) = mk_brush(rt, pal.row_selected) else {
            return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
        };
        let Some(b_accent) = mk_brush(rt, pal.accent) else {
            return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
        };
        let Some(b_white) = mk_brush(rt, [1.0, 1.0, 1.0, 1.0]) else {
            return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
        };
        let b_ok = mk_brush(rt, pal.status_ok).unwrap_or_else(|| b_accent.clone());
        let b_warn = mk_brush(rt, pal.status_warn).unwrap_or_else(|| b_accent.clone());

        let sidebar_bg = if dark {
            [0.075, 0.086, 0.110, 1.0]
        } else {
            [0.969, 0.973, 0.980, 1.0]
        };
        let nav_active_bg = if dark {
            [1.0, 1.0, 1.0, 0.095]
        } else {
            [1.0, 1.0, 1.0, 1.0]
        };
        let nav_hover_bg = if dark {
            [1.0, 1.0, 1.0, 0.045]
        } else {
            [0.059, 0.090, 0.165, 0.045]
        };
        let b_nav_active = mk_brush(rt, nav_active_bg);
        let b_nav_hover = mk_brush(rt, nav_hover_bg);
        let stroke = d2d.round_stroke.as_ref();

        // 3-Breakpoint Responsive Navigation (Wide sidebar / Compact icon rail / Narrow top strip)
        match layout.viewport {
            SettingsViewport::Wide => {
                if let Some(b_sb) = mk_brush(rt, sidebar_bg) {
                    rt.FillRectangle(
                        &D2D_RECT_F { left: 0.0, top: 0.0, right: SIDEBAR_W, bottom: win_h },
                        &b_sb,
                    );
                }
                rt.DrawLine(
                    D2D_POINT_2F { x: SIDEBAR_W, y: 0.0 },
                    D2D_POINT_2F { x: SIDEBAR_W, y: win_h },
                    &b_hair,
                    1.0,
                    None,
                );
                if let Some(ref bg) = b_nav_hover {
                    rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {left:10.0, top:10.0, right:SIDEBAR_W-10.0, bottom:40.0},
                        radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL,
                    }, bg);
                }
                icons::draw_kubai_icon(rt, KubaiIcon::Search, 18.0, 17.5, 14.5, &b_ink2, stroke, false);
                draw_str(
                    rt,
                    &d2d.font_small,
                    "搜索设置    Ctrl+F",
                    D2D_RECT_F { left: 38.0, top: 16.0, right: SIDEBAR_W - 10.0, bottom: 36.0 },
                    &b_ink3,
                );

                let (sb_headers, sb_items) = sidebar_layout();
                for (title, hy) in sb_headers {
                    draw_str(
                        rt,
                        &d2d.font_small,
                        title,
                        D2D_RECT_F {
                            left: 18.0,
                            top: hy,
                            right: SIDEBAR_W - 12.0,
                            bottom: hy + SIDEBAR_GROUP_HEADER_H,
                        },
                        &b_ink3,
                    );
                }

                for (tab, rect) in sb_items {
                    let active = tab == st.tab;
                    let hovered = !active && st.hover_tab == Some(tab);
                    let rr = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: UiRadius::CONTROL,
                        radiusY: UiRadius::CONTROL,
                    };
                    if active {
                        if let Some(ref b_act) = b_nav_active {
                            rt.FillRoundedRectangle(&rr, b_act);
                        }
                        rt.DrawRoundedRectangle(&rr, &b_hair, 1.0, None);
                    } else if hovered {
                        if let Some(ref b_hov) = b_nav_hover {
                            rt.FillRoundedRectangle(&rr, b_hov);
                        }
                    }
                    icons::draw_kubai_icon(
                        rt,
                        tab.icon(),
                        19.0,
                        rect.top + 6.0,
                        14.5,
                        if active { &b_accent } else { &b_ink3 },
                        stroke,
                        false,
                    );
                    draw_str(
                        rt,
                        if active { &d2d.font_bold } else { &d2d.font_body },
                        tab.label(),
                        D2D_RECT_F {
                            left: 40.0,
                            top: rect.top + 4.5,
                            right: SIDEBAR_W - 18.0,
                            bottom: rect.bottom - 2.0,
                        },
                        if active || hovered { &b_ink1 } else { &b_ink2 },
                    );
                    if tab == SettingsTab::About && st.update_state.has_available_update() {
                        rt.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F {
                                    x: SIDEBAR_W - 22.0,
                                    y: (rect.top + rect.bottom) * 0.5,
                                },
                                radiusX: 3.0,
                                radiusY: 3.0,
                            },
                            &b_accent,
                        );
                    }
                }

                // Bottom-left persistent version badge
                rt.DrawLine(
                    D2D_POINT_2F { x: 12.0, y: win_h - 42.0 },
                    D2D_POINT_2F { x: SIDEBAR_W - 12.0, y: win_h - 42.0 },
                    &b_hair,
                    1.0,
                    None,
                );
                let badge_txt = if st.update_state.has_available_update() {
                    format!("v{CURRENT_VERSION} · 有更新")
                } else {
                    format!("v{CURRENT_VERSION}")
                };
                draw_str(
                    rt,
                    &d2d.font_small,
                    &badge_txt,
                    D2D_RECT_F {
                        left: 16.0,
                        top: win_h - 32.0,
                        right: SIDEBAR_W - 12.0,
                        bottom: win_h - 14.0,
                    },
                    if st.update_state.has_available_update() { &b_accent } else { &b_ink3 },
                );
            }
            SettingsViewport::Compact => {
                if let Some(b_sb) = mk_brush(rt, sidebar_bg) {
                    rt.FillRectangle(
                        &D2D_RECT_F { left: 0.0, top: 0.0, right: COMPACT_RAIL_W, bottom: win_h },
                        &b_sb,
                    );
                }
                rt.DrawLine(
                    D2D_POINT_2F { x: COMPACT_RAIL_W, y: 0.0 },
                    D2D_POINT_2F { x: COMPACT_RAIL_W, y: win_h },
                    &b_hair,
                    1.0,
                    None,
                );
                icons::draw_kubai_icon(rt, KubaiIcon::Search, 18.5, 16.5, 15.0, &b_ink2, stroke, false);
                for (tab, rect) in compact_rail_items() {
                    let active = tab == st.tab;
                    let hovered = !active && st.hover_tab == Some(tab);
                    let rr = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: UiRadius::CONTROL,
                        radiusY: UiRadius::CONTROL,
                    };
                    if active {
                        if let Some(ref b_act) = b_nav_active {
                            rt.FillRoundedRectangle(&rr, b_act);
                        }
                        rt.DrawRoundedRectangle(&rr, &b_hair, 1.0, None);
                    } else if hovered {
                        if let Some(ref b_hov) = b_nav_hover {
                            rt.FillRoundedRectangle(&rr, b_hov);
                        }
                    }
                    icons::draw_kubai_icon(
                        rt,
                        tab.icon(),
                        (rect.left + rect.right - 15.0) * 0.5,
                        (rect.top + rect.bottom - 15.0) * 0.5,
                        15.0,
                        if active { &b_accent } else { &b_ink3 },
                        stroke,
                        false,
                    );
                }
            }
            SettingsViewport::Narrow => {
                if let Some(b_sb) = mk_brush(rt, sidebar_bg) {
                    rt.FillRectangle(
                        &D2D_RECT_F { left: 0.0, top: 0.0, right: win_w, bottom: NARROW_TOP_BAR_H },
                        &b_sb,
                    );
                }
                rt.DrawLine(
                    D2D_POINT_2F { x: 0.0, y: NARROW_TOP_BAR_H },
                    D2D_POINT_2F { x: win_w, y: NARROW_TOP_BAR_H },
                    &b_hair,
                    1.0,
                    None,
                );
                let tabs = narrow_top_bar_items(win_w);
                let search_x = (tabs[0].1.left + 6.0 - 14.5) * 0.5;
                icons::draw_kubai_icon(rt, KubaiIcon::Search, search_x, 14.75, 14.5, &b_ink2, stroke, false);
                for (tab, rect) in tabs {
                    let active = tab == st.tab;
                    let hovered = !active && st.hover_tab == Some(tab);
                    let rr = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: UiRadius::CONTROL,
                        radiusY: UiRadius::CONTROL,
                    };
                    if active {
                        if let Some(ref b_act) = b_nav_active {
                            rt.FillRoundedRectangle(&rr, b_act);
                        }
                        rt.DrawRoundedRectangle(&rr, &b_hair, 1.0, None);
                    } else if hovered {
                        if let Some(ref b_hov) = b_nav_hover {
                            rt.FillRoundedRectangle(&rr, b_hov);
                        }
                    }
                    icons::draw_kubai_icon(
                        rt,
                        tab.icon(),
                        (rect.left + rect.right - 14.5) * 0.5,
                        (rect.top + rect.bottom - 14.5) * 0.5,
                        14.5,
                        if active { &b_accent } else { &b_ink3 },
                        stroke,
                        false,
                    );
                }
            }
        }

        // Scrollable Content Viewport Clip + Transform
        let content_clip = D2D_RECT_F {
            left: layout.nav_w,
            top: layout.top_bar_h,
            right: win_w,
            bottom: win_h,
        };
        rt.PushAxisAlignedClip(&content_clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        rt.SetTransform(&Matrix3x2::translation(0.0, layout.top_bar_h - st.scroll_y));

        // Section Header
        let cx = layout.cx;
        let cr = layout.cr;
        let header_right = if st.tab == SettingsTab::DesktopWidgets && !widget_detail_view::is_open() {
            cr - 124.0
        } else {
            cr
        };
        draw_str(
            rt,
            &d2d.font_title,
            if st.save_failed { "保存失败，已恢复" } else { st.tab.label() },
            D2D_RECT_F { left: cx, top: 18.0, right: header_right, bottom: 46.0 },
            &b_ink1,
        );
        if st.tab == SettingsTab::Storage {
            let total_badge = format!(
                "{} 条 · {}",
                st.clear_snap.total_items,
                format_bytes(st.clear_snap.total_bytes as usize)
            );
            draw_str(
                rt,
                &d2d.font_val_right,
                &total_badge,
                D2D_RECT_F {
                    left: cr - 180.0,
                    top: 22.0,
                    right: cr,
                    bottom: 42.0,
                },
                &b_ink3,
            );
        }
        if st.tab == SettingsTab::DesktopWidgets && !widget_detail_view::is_open() {
            let sw_box = widget_global_switch_rect(cr);
            let on = st.config.desktop_widgets.enabled;
            draw_str(
                rt,
                &d2d.font_small,
                if on { "已启用" } else { "已全部隐藏" },
                D2D_RECT_F {
                    left: sw_box.left,
                    top: 20.0,
                    right: sw_box.right - 44.0,
                    bottom: 40.0,
                },
                &b_ink2,
            );
            draw_compact_switch(rt, sw_box.right - 36.0, 20.0, on, &pal);
        }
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
                    let pl_min = screen.left + 4.0;
                    let pl = (anchor_x - pw * 0.5).clamp(pl_min, (screen.right - pw - 4.0).max(pl_min));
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
                    let t_w = ((cfg.edge_bar_width_px.clamp(EDGE_BAR_MIN_WIDTH, EDGE_BAR_MAX_WIDTH)
                        - EDGE_BAR_MIN_WIDTH) as f32
                        / (EDGE_BAR_MAX_WIDTH - EDGE_BAR_MIN_WIDTH) as f32)
                        .clamp(0.0, 1.0);
                    let max_mini_w = (screen_w * 0.68).max(60.0);
                    let bw = 14.0 + t_w * (max_mini_w - 14.0);
                    let t_h =
                        ((cfg.edge_bar_height_px.clamp(EDGE_BAR_MIN_HEIGHT, EDGE_BAR_MAX_HEIGHT)
                            - EDGE_BAR_MIN_HEIGHT) as f32
                            / (EDGE_BAR_MAX_HEIGHT - EDGE_BAR_MIN_HEIGHT) as f32)
                            .clamp(0.0, 1.0);
                    let bh = 2.0 + t_h * 7.5;
                    let bl_min = screen.left + 4.0;
                    let bl = (anchor_x - bw * 0.5).clamp(bl_min, (screen.right - bw - 4.0).max(bl_min));
                    let brad = bh * 0.5;
                    if let Some(b_glow) = mk_brush(rt, cfg.edge_bar_rgba(0.24)) {
                        let glow_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: (bl - 3.0).max(screen.left + 2.0),
                                top: screen.top + 1.0,
                                right: (bl + bw + 3.0).min(screen.right - 2.0),
                                bottom: screen.top + 2.0 + bh + 2.0,
                            },
                            radiusX: brad + 1.5,
                            radiusY: brad + 1.5,
                        };
                        rt.FillRoundedRectangle(&glow_rr, &b_glow);
                    }
                    let bar_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: bl,
                            top: screen.top + 2.0,
                            right: bl + bw,
                            bottom: screen.top + 2.0 + bh,
                        },
                        radiusX: brad,
                        radiusY: brad,
                    };
                    if let Some(b_bar_prev) = mk_brush(rt, cfg.edge_bar_rgba(0.98)) {
                        rt.FillRoundedRectangle(&bar_rr, &b_bar_prev);
                    } else {
                        rt.FillRoundedRectangle(&bar_rr, &b_accent);
                    }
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
                let sub_info = if !cfg.show_icon && cfg.show_edge_bar {
                    format!(
                        "提示条 {}×{}px · 热区高 {}px",
                        cfg.edge_bar_width_px, cfg.edge_bar_height_px, cfg.edge_height_px
                    )
                } else if !cfg.show_icon {
                    format!("高 {}px · 完全无痕", cfg.edge_height_px)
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

                // Compact Trigger Controls below preview card
                for (index, option) in TRIGGER_ROWS.iter().enumerate() {
                    let y = trigger_row_y(cfg, index);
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

                // Inline Edge-Bar Length, Height & Color controls when hidden-mode indicator bar is active
                if edge_bar_style_visible(cfg) {
                    let left = cr - CHOICES_WIDTH;
                    let b_bar_col = mk_brush(rt, cfg.edge_bar_rgba(1.0))
                        .unwrap_or_else(|| b_accent.clone());

                    for (row_y, title, note, val, min_v, max_v) in [
                        (
                            EDGE_BAR_WIDTH_ROW_Y,
                            "提示条长度",
                            "24–480 px · 顶部指示条横向跨度",
                            cfg.edge_bar_width_px.clamp(EDGE_BAR_MIN_WIDTH, EDGE_BAR_MAX_WIDTH),
                            EDGE_BAR_MIN_WIDTH,
                            EDGE_BAR_MAX_WIDTH,
                        ),
                        (
                            EDGE_BAR_HEIGHT_ROW_Y,
                            "提示条高度",
                            "2–16 px · 顶部指示条粗细",
                            cfg.edge_bar_height_px.clamp(EDGE_BAR_MIN_HEIGHT, EDGE_BAR_MAX_HEIGHT),
                            EDGE_BAR_MIN_HEIGHT,
                            EDGE_BAR_MAX_HEIGHT,
                        ),
                    ] {
                        draw_str(
                            rt,
                            &d2d.font_bold,
                            title,
                            D2D_RECT_F {
                                left: cx,
                                top: row_y + 5.0,
                                right: left - 6.0,
                                bottom: row_y + 23.0,
                            },
                            &b_ink1,
                        );
                        draw_str(
                            rt,
                            &d2d.font_small,
                            note,
                            D2D_RECT_F {
                                left: cx,
                                top: row_y + 25.0,
                                right: left - 6.0,
                                bottom: row_y + 43.0,
                            },
                            &b_ink3,
                        );
                        let tr = edge_bar_slider_track_rect(cr, row_y);
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: tr,
                                radiusX: 3.0,
                                radiusY: 3.0,
                            },
                            &b_sel,
                        );
                        let frac =
                            ((val - min_v) as f32 / (max_v - min_v).max(1) as f32).clamp(0.0, 1.0);
                        let knob_x = tr.left + (tr.right - tr.left) * frac;
                        let knob_y = (tr.top + tr.bottom) * 0.5;
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: tr.left,
                                    top: tr.top,
                                    right: knob_x.max(tr.left + 6.0),
                                    bottom: tr.bottom,
                                },
                                radiusX: 3.0,
                                radiusY: 3.0,
                            },
                            &b_bar_col,
                        );
                        let knob = D2D1_ELLIPSE {
                            point: D2D_POINT_2F {
                                x: knob_x,
                                y: knob_y,
                            },
                            radiusX: 7.5,
                            radiusY: 7.5,
                        };
                        rt.FillEllipse(&knob, &b_white);
                        rt.DrawEllipse(&knob, &b_bar_col, 2.0, None);
                        draw_str(
                            rt,
                            &d2d.font_val_right,
                            &format!("{val}px"),
                            D2D_RECT_F {
                                left: tr.right + 4.0,
                                top: row_y + 15.0,
                                right: cr,
                                bottom: row_y + 35.0,
                            },
                            &b_ink1,
                        );
                    }

                    // Color swatch & custom picker row
                    let cy_row = EDGE_BAR_COLOR_ROW_Y;
                    draw_str(
                        rt,
                        &d2d.font_bold,
                        "提示条颜色",
                        D2D_RECT_F {
                            left: cx,
                            top: cy_row + 5.0,
                            right: left - 6.0,
                            bottom: cy_row + 23.0,
                        },
                        &b_ink1,
                    );
                    let active_preset = EDGE_BAR_COLOR_PRESETS
                        .iter()
                        .find(|&&(hex, _)| cfg.edge_bar_color.eq_ignore_ascii_case(hex));
                    let color_note = match active_preset {
                        Some(&(_, name)) => format!("{name} · {}", cfg.edge_bar_color.to_uppercase()),
                        None => format!("自定义 · {}", cfg.edge_bar_color.to_uppercase()),
                    };
                    draw_str(
                        rt,
                        &d2d.font_small,
                        &color_note,
                        D2D_RECT_F {
                            left: cx,
                            top: cy_row + 25.0,
                            right: left - 6.0,
                            bottom: cy_row + 43.0,
                        },
                        &b_ink3,
                    );
                    for (i, &(hex, _)) in EDGE_BAR_COLOR_PRESETS.iter().enumerate() {
                        let (sx, sy) = edge_bar_swatch_center(cr, i);
                        let is_sel = cfg.edge_bar_color.eq_ignore_ascii_case(hex);
                        let rgb = parse_hex_color(hex).unwrap_or([0.24, 0.57, 1.0]);
                        if let Some(b_sw) = mk_brush(rt, [rgb[0], rgb[1], rgb[2], 1.0]) {
                            if is_sel {
                                rt.DrawEllipse(
                                    &D2D1_ELLIPSE {
                                        point: D2D_POINT_2F { x: sx, y: sy },
                                        radiusX: 12.8,
                                        radiusY: 12.8,
                                    },
                                    &b_sw,
                                    1.6,
                                    None,
                                );
                            }
                            rt.FillEllipse(
                                &D2D1_ELLIPSE {
                                    point: D2D_POINT_2F { x: sx, y: sy },
                                    radiusX: if is_sel { 9.8 } else { 9.2 },
                                    radiusY: if is_sel { 9.8 } else { 9.2 },
                                },
                                &b_sw,
                            );
                            if is_sel {
                                rt.FillEllipse(
                                    &D2D1_ELLIPSE {
                                        point: D2D_POINT_2F { x: sx, y: sy },
                                        radiusX: 3.2,
                                        radiusY: 3.2,
                                    },
                                    &b_white,
                                );
                            }
                        }
                    }
                    let cbtn = edge_bar_custom_color_btn_rect(cr);
                    let custom_active = active_preset.is_none();
                    let cbtn_rr = D2D1_ROUNDED_RECT {
                        rect: cbtn,
                        radiusX: UiRadius::CONTROL,
                        radiusY: UiRadius::CONTROL,
                    };
                    rt.FillRoundedRectangle(&cbtn_rr, &b_sel);
                    rt.DrawRoundedRectangle(
                        &cbtn_rr,
                        if custom_active { &b_bar_col } else { &b_hair },
                        if custom_active { 1.4 } else { 1.0 },
                        None,
                    );
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F {
                                x: cbtn.left + 12.5,
                                y: (cbtn.top + cbtn.bottom) * 0.5,
                            },
                            radiusX: 4.5,
                            radiusY: 4.5,
                        },
                        &b_bar_col,
                    );
                    draw_str(
                        rt,
                        &d2d.font_seg_center,
                        "自定义",
                        D2D_RECT_F {
                            left: cbtn.left + 19.0,
                            top: cbtn.top,
                            right: cbtn.right - 3.0,
                            bottom: cbtn.bottom,
                        },
                        if custom_active { &b_ink1 } else { &b_ink2 },
                    );
                }
            }
            SettingsTab::Shortcuts => {
                let open_recording = st.recording_hotkey() == Some(HotkeyField::Open);
                let open_note = if open_recording {
                    "请按下组合键，Esc 取消"
                } else if st.hotkey_status.open_registered {
                    "已生效"
                } else {
                    "已被占用，请更换"
                };
                draw_hotkey_dropdown_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    hotkey_row_y(HotkeyField::Open),
                    "呼出面板",
                    open_note,
                    &hotkey_display_label(&st.config.hotkey.open),
                    st.hotkey_menu_field() == Some(HotkeyField::Open),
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

                let pause_recording = st.recording_hotkey() == Some(HotkeyField::Pause);
                let pause_off = st.config.hotkey.pause.trim().is_empty()
                    || st.config.hotkey.pause.eq_ignore_ascii_case("off")
                    || st.config.hotkey.pause == "禁用";
                let pause_note = if pause_recording {
                    "请按下组合键 · Backspace 禁用"
                } else if pause_off {
                    "已禁用"
                } else if st.hotkey_status.pause_registered {
                    "已生效"
                } else {
                    "已被占用，请更换"
                };
                draw_hotkey_dropdown_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    hotkey_row_y(HotkeyField::Pause),
                    "暂停记录",
                    pause_note,
                    &hotkey_display_label(&st.config.hotkey.pause),
                    st.hotkey_menu_field() == Some(HotkeyField::Pause),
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

                let fs_recording = st.recording_hotkey() == Some(HotkeyField::FileSearch);
                let fs_off = st.config.hotkey.file_search.trim().is_empty()
                    || st.config.hotkey.file_search.eq_ignore_ascii_case("off")
                    || st.config.hotkey.file_search == "禁用";
                let fs_note = if fs_recording {
                    "请按下组合键 · Backspace 禁用"
                } else if fs_off {
                    "已禁用"
                } else if st.hotkey_status.file_search_registered {
                    "直达顶部「文件」全盘搜索"
                } else {
                    "已被占用，请更换"
                };
                draw_hotkey_dropdown_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    hotkey_row_y(HotkeyField::FileSearch),
                    "全盘文件搜索",
                    fs_note,
                    &hotkey_display_label(&st.config.hotkey.file_search),
                    st.hotkey_menu_field() == Some(HotkeyField::FileSearch),
                    fs_recording,
                    &b_ink1,
                    &b_ink2,
                    &b_ink3,
                    &b_hair,
                    &b_sel,
                    &b_accent,
                    &b_white,
                    stroke,
                );

                let recording = st.recording_hotkey() == Some(HotkeyField::QuickNote);
                let label = hotkey_display_label(&st.config.hotkey.quick_note);
                let hint = if recording {
                    "请按下组合键 · Backspace 禁用"
                } else if label == "禁用" {
                    "已禁用"
                } else if st.hotkey_status.quick_note_registered {
                    "直接新建便签"
                } else {
                    "已被占用，请更换"
                };
                draw_hotkey_dropdown_row(
                    rt, d2d, cx, cr, hotkey_row_y(HotkeyField::QuickNote),
                    "快速记录", hint, &label,
                    st.hotkey_menu_field() == Some(HotkeyField::QuickNote), recording,
                    &b_ink1, &b_ink2, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white, stroke,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 286.0,
                    "选中自动粘贴",
                    "仅限剪贴板主操作，全搜与预览只复制",
                    st.config.hotkey.auto_paste,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );

                draw_switch_row(
                    rt, d2d, cx, cr, 342.0,
                    "截图 OCR 搜图",
                    "离线识别截图文字",
                    st.config.performance.ocr_enabled,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );

                draw_value_row(
                    rt, d2d, cx, cr, 398.0,
                    "内置快捷键",
                    "Alt+1~9 快选 · Tab 分类 · Space 预览",
                    "已启用",
                    &b_ink1, &b_ink3, &b_hair, &b_ink2,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 454.0,
                    "记住上次打开的页面",
                    "关闭时默认打开剪贴板",
                    st.config.hotkey.remember_view,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
            }
            SettingsTab::Appearance => {
                draw_segment_row(
                    rt, d2d, cx, cr, 62.0,
                    "窗口方向",
                    "竖版或横版",
                    "竖版",
                    "横版",
                    st.config.appearance.layout_mode == LayoutMode::Horizontal,
                    &b_ink1, &b_ink2, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_theme_segment_row(
                    rt,
                    d2d,
                    cx,
                    cr,
                    118.0,
                    "主题",
                    "浅色 / 深色 / 跟随系统",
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
                    "40%–100%",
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
                    "关闭阴影与过渡动画",
                    st.config.performance.low_power,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 286.0,
                    "开机自启",
                    "登录 Windows 时自动运行",
                    st.config.autostart,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
            }
            SettingsTab::DesktopWidgets => {
                if widget_detail_view::is_open() {
                    // Embedded detail child HWND paints this content area.
                } else {
                    let dw = &st.config.desktop_widgets;
                    let at_cap = dw.widgets.len() >= MAX_DESKTOP_WIDGETS;
                    let surface_bg = if dark {
                        [1.0, 1.0, 1.0, 0.036]
                    } else {
                        [0.969, 0.973, 0.980, 1.0]
                    };
                    let surface_hover = if dark {
                        [1.0, 1.0, 1.0, 0.068]
                    } else {
                        [0.941, 0.953, 0.973, 1.0]
                    };

                    // 1. Restrained 4 Quick-Add Cards (zero clashing rainbow blocks)
                    draw_str(
                        rt,
                        &d2d.font_small,
                        "新建卡片",
                        D2D_RECT_F { left: cx, top: 62.0, right: cr, bottom: 78.0 },
                        &b_ink3,
                    );
                    let rects = quick_add_card_rects(cx, cr);
                    for (i, (kind, rect)) in rects.iter().enumerate() {
                        let spec = &QUICK_ADD_SPECS[i];
                        let hovered = !at_cap && st.hover_widget == Some(WidgetListHover::QuickAdd(*kind));
                        let rr = D2D1_ROUNDED_RECT {
                            rect: *rect,
                            radiusX: UiRadius::CARD,
                            radiusY: UiRadius::CARD,
                        };
                        if let Some(b_bg) = mk_brush(rt, if hovered { surface_hover } else { surface_bg }) {
                            rt.FillRoundedRectangle(&rr, &b_bg);
                        }
                        rt.DrawRoundedRectangle(&rr, &b_hair, 1.0, None);

                        // Top-left muted icon chip + top-right quiet '+'
                        let icon_box = D2D_RECT_F {
                            left: rect.left + 10.0,
                            top: rect.top + 8.0,
                            right: rect.left + 30.0,
                            bottom: rect.top + 28.0,
                        };
                        let icon_fill = if hovered {
                            [pal.accent[0], pal.accent[1], pal.accent[2], if dark { 0.18 } else { 0.11 }]
                        } else {
                            pal.row_selected
                        };
                        if let Some(b_ib) = mk_brush(rt, icon_fill) {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT { rect: icon_box, radiusX: 6.0, radiusY: 6.0 },
                                &b_ib,
                            );
                        }
                        icons::draw_kubai_icon(
                            rt,
                            spec.icon,
                            icon_box.left + 3.5,
                            icon_box.top + 3.5,
                            13.0,
                            if at_cap {
                                &b_ink3
                            } else if hovered {
                                &b_accent
                            } else {
                                &b_ink2
                            },
                            stroke,
                            false,
                        );
                        draw_str(
                            rt,
                            &d2d.font_small,
                            "＋",
                            D2D_RECT_F {
                                left: rect.right - 22.0,
                                top: rect.top + 8.0,
                                right: rect.right - 8.0,
                                bottom: rect.top + 26.0,
                            },
                            if hovered { &b_accent } else { &b_ink3 },
                        );
                        draw_str(
                            rt,
                            &d2d.font_bold,
                            spec.title,
                            D2D_RECT_F {
                                left: rect.left + 10.0,
                                top: rect.top + 31.0,
                                right: rect.right - 8.0,
                                bottom: rect.top + 48.0,
                            },
                            if at_cap { &b_ink3 } else { &b_ink1 },
                        );
                        let _ = spec.subtitle;
                    }

                    // 2. Unified Grouped Card List (Built-in Network + User Cards)
                    let cards = &dw.widgets;
                    let total_cards = 1 + cards.len();
                    let shown_cnt = if dw.enabled {
                        cards.iter().filter(|w| w.visible).count()
                            + if dw.network_card.visible { 1 } else { 0 }
                    } else {
                        0
                    };
                    draw_str(
                        rt,
                        &d2d.font_small,
                        &format!("已添加卡片（{} / {}）", total_cards, MAX_DESKTOP_WIDGETS + 1),
                        D2D_RECT_F { left: cx, top: 150.0, right: cx + 220.0, bottom: 168.0 },
                        &b_ink3,
                    );
                    draw_str(
                        rt,
                        &d2d.font_val_right,
                        &format!("当前显示 {} 张 · 点击任意行编辑", shown_cnt),
                        D2D_RECT_F { left: cx + 200.0, top: 150.0, right: cr, bottom: 168.0 },
                        &b_ink3,
                    );

                    let rpp = card_rows_per_page(win_h);
                    let pages = cards.len().div_ceil(rpp).max(1);
                    let page = st.widget_page.min(pages - 1);
                    let page_user_count = cards.len().saturating_sub(page * rpp).min(rpp);
                    let group_rows = 1 + page_user_count;
                    let group_bottom = FIXED_ROW_Y + group_rows as f32 * CUSTOM_ROW_H;
                    let group_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: cx,
                            top: FIXED_ROW_Y,
                            right: cr,
                            bottom: group_bottom,
                        },
                        radiusX: UiRadius::CARD,
                        radiusY: UiRadius::CARD,
                    };
                    if let Some(b_grp) = mk_brush(rt, surface_bg) {
                        rt.FillRoundedRectangle(&group_rr, &b_grp);
                    }

                    let z = widget_row_zones(cr);

                    // Row 0: Built-in Network Card
                    let fixed_hovered = st.hover_widget == Some(WidgetListHover::FixedRow);
                    draw_unified_widget_row(
                        rt,
                        d2d,
                        &dw.network_card,
                        cx,
                        FIXED_ROW_Y,
                        cr,
                        z,
                        true,
                        fixed_hovered,
                        false,
                        false,
                        surface_hover,
                        &pal,
                        &b_ink1,
                        &b_ink3,
                        &b_hair,
                        &b_sel,
                        stroke,
                    );

                    // Rows 1..: User Desktop Cards
                    for i in 0..page_user_count {
                        let idx = page * rpp + i;
                        let Some(w) = cards.get(idx) else { break };
                        let y = CUSTOM_LIST_Y + i as f32 * CUSTOM_ROW_H;
                        let row_hovered = matches!(
                            st.hover_widget,
                            Some(WidgetListHover::UserRow(k)) | Some(WidgetListHover::UserRowDelete(k)) if k == idx
                        );
                        let del_hovered = st.hover_widget == Some(WidgetListHover::UserRowDelete(idx));
                        draw_unified_widget_row(
                            rt,
                            d2d,
                            w,
                            cx,
                            y,
                            cr,
                            z,
                            false,
                            row_hovered,
                            del_hovered,
                            true,
                            surface_hover,
                            &pal,
                            &b_ink1,
                            &b_ink3,
                            &b_hair,
                            &b_sel,
                            stroke,
                        );
                    }

                    // Crisp outer border over the unified container so row hover fills stay neatly framed
                    rt.DrawRoundedRectangle(&group_rr, &b_hair, 1.0, None);

                    if cards.is_empty() {
                        draw_str(
                            rt,
                            &d2d.font_small,
                            "点击上方「监测卡 / 天气卡 / 便签卡 / 文字卡」添加更多桌面卡",
                            D2D_RECT_F {
                                left: cx + 2.0,
                                top: group_bottom + 12.0,
                                right: cr,
                                bottom: group_bottom + 32.0,
                            },
                            &b_ink3,
                        );
                    } else if pages > 1 {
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
            SettingsTab::DesktopZones => {
                draw_switch_row(
                    rt, d2d, cx, cr, 62.0,
                    "桌面分区",
                    "按分区与规则归类，不移动原文件",
                    st.config.desktop_zones.enabled,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 118.0,
                    "隐藏桌面原生图标",
                    "关闭或退出时自动恢复",
                    st.config.desktop_zones.hide_native_icons,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 174.0,
                    "悬停展开卷帘",
                    "双击标题卷帘折叠",
                    st.config.desktop_zones.hover_peek_rolled_up,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 230.0,
                    "顶部中转站",
                    "拖至顶部暂存临时文件",
                    st.config.shelf.enabled,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 286.0,
                    "拖出后自动移除",
                    "拖放到目标应用后清空对应项",
                    st.config.shelf.auto_clear_after_drag,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 342.0,
                    "重置默认分区",
                    "恢复默认分区布局（保留自定义规则）",
                    "重置",
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 398.0,
                    "恢复桌面图标",
                    "强制显示系统原生桌面图标",
                    "恢复",
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 454.0,
                    "分区与纳入规则",
                    "显隐、排序与自定义扩展名/关键词",
                    "管理",
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
            }
            SettingsTab::FileSearch => {
                draw_switch_row(
                    rt, d2d, cx, cr, 62.0,
                    "启用全盘极速文件搜索（内置 NTFS）",
                    "支持本地与移动硬盘（NTFS 实时 + exFAT/FAT32 兼容）· 仅需授权一次",
                    st.config.file_search.enabled,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 118.0,
                    "过滤系统与开发噪音目录",
                    "隐藏 $Recycle.Bin、WinSxS、node_modules、.git 等噪音项",
                    st.config.file_search.filter_noise,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                let max_res_label = format!("{} 条", st.config.file_search.max_results);
                draw_value_row(
                    rt, d2d, cx, cr, 174.0,
                    "单次最大返回条数",
                    "支持中文拼音首字母（如 ht .pdf）、多词与盘符筛选",
                    &max_res_label,
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
                let hk_label = hotkey_display_label(&st.config.hotkey.file_search);
                draw_value_row(
                    rt, d2d, cx, cr, 230.0,
                    "全局直达快捷键",
                    "点击跳转「快捷键」页面自定义或禁用",
                    &hk_label,
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
                let fs_st = &st.file_search_status;
                let fs_desc = if fs_st.running {
                    let vols = if fs_st.volumes.is_empty() {
                        if fs_st.available_volumes.is_empty() {
                            "NTFS".to_string()
                        } else {
                            "已全部暂停".to_string()
                        }
                    } else {
                        fs_st
                            .volumes
                            .iter()
                            .map(|c| format!("{c}:"))
                            .collect::<Vec<_>>()
                            .join(" ")
                    };
                    if fs_st.indexing {
                        format!("索引中 · {vols} · 已收录 {} 个文件", fs_st.indexed_files)
                    } else {
                        format!(
                            "运行中 · {} 文件 · 卷 {vols} · 约 {:.1} MB",
                            fs_st.indexed_files,
                            fs_st.approx_mem_kb as f64 / 1024.0
                        )
                    }
                } else {
                    "未运行 · 开启上方开关或切至顶部「文件」标签页授权启动".to_string()
                };
                draw_value_row(
                    rt, d2d, cx, cr, 286.0,
                    "文件索引服务状态",
                    &fs_desc,
                    if fs_st.running { "重建索引" } else { "刷新状态" },
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );

                // Per-drive indexing toggle pills
                draw_str(
                    rt,
                    &d2d.font_bold,
                    "索引盘符（点击勾选或取消）",
                    D2D_RECT_F {
                        left: cx,
                        top: FILE_SEARCH_DRIVES_HEADER_Y,
                        right: cr,
                        bottom: FILE_SEARCH_DRIVES_HEADER_Y + 20.0,
                    },
                    &b_ink1,
                );
                draw_str(
                    rt,
                    &d2d.font_small,
                    "取消大型备份/游戏盘后立即释放内存；重新勾选自动后台补扫",
                    D2D_RECT_F {
                        left: cx,
                        top: FILE_SEARCH_DRIVES_HEADER_Y + 22.0,
                        right: cr,
                        bottom: FILE_SEARCH_DRIVES_HEADER_Y + 40.0,
                    },
                    &b_ink3,
                );
                let drives = file_search_drive_list(
                    &st.file_search_status,
                    &st.config.file_search.excluded_drives,
                );
                if drives.is_empty() {
                    draw_str(
                        rt,
                        &d2d.font_small,
                        "服务运行后将自动列出可索引盘符（如 C: D: E:）",
                        D2D_RECT_F {
                            left: cx,
                            top: FILE_SEARCH_DRIVE_PILLS_Y + 4.0,
                            right: cr,
                            bottom: FILE_SEARCH_DRIVE_PILLS_Y + 24.0,
                        },
                        &b_ink3,
                    );
                } else {
                    for (drive, rect) in file_search_drive_pill_rects(cx, cr, &drives) {
                        let included = !st.config.file_search.is_drive_excluded(drive);
                        let rr = D2D1_ROUNDED_RECT {
                            rect,
                            radiusX: 8.0,
                            radiusY: 8.0,
                        };
                        rt.FillRoundedRectangle(&rr, if included { &b_accent } else { &b_sel });
                        if !included {
                            rt.DrawRoundedRectangle(&rr, &b_hair, 1.0, None);
                        }
                        let label = if included {
                            format!("✓ {drive}:")
                        } else {
                            format!("{drive}:")
                        };
                        draw_str(
                            rt,
                            &d2d.font_seg_center,
                            &label,
                            rect,
                            if included { &b_white } else { &b_ink3 },
                        );
                    }
                }
            }
            SettingsTab::Notifications => {
                draw_switch_row(
                    rt, d2d, cx, cr, 62.0,
                    "接入系统通知",
                    "同步通知中心、实时横幅与微信/IM提醒",
                    st.config.notifications.enabled,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 118.0,
                    "顶部弹窗提醒",
                    "点击一键打开应用或复制验证码",
                    st.config.notifications.island_banner,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_notif_duration_segment_row(
                    rt, d2d, cx, cr, 174.0,
                    "提醒时长",
                    "悬停时暂停倒计时",
                    st.config.notifications.banner_duration_ms,
                    &b_ink1, &b_ink2, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 230.0,
                    "全屏静默",
                    "全屏应用时不弹出顶部提醒",
                    st.config.notifications.mute_in_fullscreen,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 286.0,
                    "勿扰模式",
                    "仅静音弹窗，保留消息列表",
                    st.config.notifications.do_not_disturb,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 342.0,
                    "折叠重复通知",
                    "同应用连续消息合并展示",
                    st.config.notifications.group_duplicates,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                let status_desc = st.notif_status.summary();
                draw_value_row(
                    rt, d2d, cx, cr, 398.0,
                    "监听状态",
                    &status_desc,
                    "测试",
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );

                // Per-app notification takeover filter
                let apps = notification_known_apps(&st.config);
                let enabled_cnt = apps
                    .iter()
                    .filter(|a| st.config.notifications.is_app_allowed(a))
                    .count();
                draw_str(
                    rt,
                    &d2d.font_bold,
                    "应用通知接管",
                    D2D_RECT_F {
                        left: cx,
                        top: NOTIF_FILTER_HEADER_Y,
                        right: cr - 120.0,
                        bottom: NOTIF_FILTER_HEADER_Y + 20.0,
                    },
                    &b_ink1,
                );
                draw_str(
                    rt,
                    &d2d.font_val_right,
                    &format!("已开启 {enabled_cnt} / {}", apps.len()),
                    D2D_RECT_F {
                        left: cr - 140.0,
                        top: NOTIF_FILTER_HEADER_Y,
                        right: cr,
                        bottom: NOTIF_FILTER_HEADER_Y + 20.0,
                    },
                    &b_ink3,
                );

                // Filter mode segmented control
                let mode_rect = D2D_RECT_F {
                    left: cx,
                    top: NOTIF_MODE_TOP,
                    right: cr,
                    bottom: NOTIF_MODE_TOP + NOTIF_MODE_H,
                };
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: mode_rect,
                        radiusX: UiRadius::CONTROL,
                        radiusY: UiRadius::CONTROL,
                    },
                    &b_sel,
                );
                let half_w = (cr - cx) * 0.5;
                let only_enabled = st.config.notifications.app_filter_mode
                    == NotificationAppFilterMode::OnlyEnabled;
                let modes = [
                    ("全部接管（关闭即屏蔽）", !only_enabled),
                    ("仅接管已开启", only_enabled),
                ];
                for (i, (label, selected)) in modes.iter().enumerate() {
                    let start = cx + i as f32 * half_w;
                    let pill = D2D_RECT_F {
                        left: start + 2.0,
                        top: NOTIF_MODE_TOP + 2.0,
                        right: start + half_w - 2.0,
                        bottom: NOTIF_MODE_TOP + NOTIF_MODE_H - 2.0,
                    };
                    if *selected {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: pill,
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
                        pill,
                        if *selected { &b_white } else { &b_ink2 },
                    );
                }

                // 2-column per-app toggle grid
                let col_w = ((cr - cx - NOTIF_APPS_COL_GAP) * 0.5).max(80.0);
                for (idx, app_name) in apps.iter().enumerate() {
                    let grid_row = idx / 2;
                    let col = idx % 2;
                    let left = cx + col as f32 * (col_w + NOTIF_APPS_COL_GAP);
                    let top = NOTIF_APPS_GRID_TOP + grid_row as f32 * NOTIF_APPS_STRIDE_Y;
                    let card_rect = D2D_RECT_F {
                        left,
                        top,
                        right: left + col_w,
                        bottom: top + NOTIF_APPS_ROW_H,
                    };
                    let allowed = st.config.notifications.is_app_allowed(app_name);
                    let rr = D2D1_ROUNDED_RECT {
                        rect: card_rect,
                        radiusX: UiRadius::CONTROL,
                        radiusY: UiRadius::CONTROL,
                    };
                    if allowed {
                        rt.FillRoundedRectangle(&rr, &b_sel);
                    }
                    rt.DrawRoundedRectangle(&rr, &b_hair, 1.0, None);

                    draw_str(
                        rt,
                        &d2d.font_small,
                        app_name,
                        D2D_RECT_F {
                            left: left + 10.0,
                            top: top + 9.0,
                            right: left + col_w - 48.0,
                            bottom: top + NOTIF_APPS_ROW_H - 7.0,
                        },
                        if allowed { &b_ink1 } else { &b_ink3 },
                    );
                    draw_compact_switch(
                        rt,
                        left + col_w - 42.0,
                        top + (NOTIF_APPS_ROW_H - 18.0) * 0.5,
                        allowed,
                        &pal,
                    );
                }
            }
            SettingsTab::Notes => {}
            SettingsTab::PopupBlocker => {
                let pb = &st.config.popup_blocker;
                let total_desc = format!(
                    "事件驱动零轮询 · 已累计拦截 {} 次",
                    pb.total_blocked
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 62.0,
                    "启用弹窗拦截",
                    &total_desc,
                    pb.enabled,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                let builtin_desc = format!(
                    "内置 {} 条常见广告弹窗规则（WPS / 搜狗 / 迅雷 / 腾讯新闻 / 360 / 2345 等）",
                    pb.active_builtin_count()
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 118.0,
                    "内置常见广告规则",
                    &builtin_desc,
                    pb.use_builtin_rules,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 174.0,
                    "拦截时灵动岛轻提示",
                    "自动关闭弹窗并在顶部灵动岛静默提示来源",
                    pb.notify_on_block,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 230.0,
                    "手动定位拦截弹窗",
                    "框选屏幕上任意广告弹窗，一键关闭并记住规则（保护系统窗口）",
                    "定位拦截",
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );

                // Custom captured rules section
                let rules_hdr = format!("自定义拦截规则（{}）", pb.rules.len());
                draw_str(
                    rt,
                    &d2d.font_bold,
                    &rules_hdr,
                    D2D_RECT_F {
                        left: cx,
                        top: 296.0,
                        right: cr,
                        bottom: 316.0,
                    },
                    &b_ink2,
                );
                let rules_top = 320.0f32;
                let rule_h = 34.0f32;
                let rules_vis = pb.rules.len().min(8);
                let rules_block_h = if rules_vis == 0 {
                    draw_str(
                        rt,
                        &d2d.font_small,
                        "暂无自定义规则 · 点击上方「定位拦截」即可捕获屏幕上任意广告弹窗",
                        D2D_RECT_F {
                            left: cx,
                            top: rules_top + 6.0,
                            right: cr,
                            bottom: rules_top + 28.0,
                        },
                        &b_ink3,
                    );
                    36.0
                } else {
                    for (idx, rule) in pb.rules.iter().take(rules_vis).enumerate() {
                        let ry = rules_top + idx as f32 * rule_h;
                        let meta = if rule.window_class.is_empty() {
                            format!("{} · 命中 {} 次", rule.process_name, rule.hit_count)
                        } else {
                            format!(
                                "{} · {} · 命中 {} 次",
                                rule.process_name, rule.window_class, rule.hit_count
                            )
                        };
                        let label = format!("{}  —  {meta}", rule.name);
                        draw_str(
                            rt,
                            &d2d.font_small,
                            &label,
                            D2D_RECT_F {
                                left: cx,
                                top: ry + 7.0,
                                right: cr - 110.0,
                                bottom: ry + 27.0,
                            },
                            if rule.enabled { &b_ink1 } else { &b_ink3 },
                        );
                        let tog_r = D2D_RECT_F {
                            left: cr - 102.0,
                            top: ry + 5.0,
                            right: cr - 52.0,
                            bottom: ry + 27.0,
                        };
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: tog_r,
                                radiusX: UiRadius::CONTROL_INNER,
                                radiusY: UiRadius::CONTROL_INNER,
                            },
                            &b_sel,
                        );
                        draw_str(
                            rt,
                            &d2d.font_seg_center,
                            if rule.enabled { "已启用" } else { "已停用" },
                            tog_r,
                            if rule.enabled { &b_accent } else { &b_ink3 },
                        );
                        let del_r = D2D_RECT_F {
                            left: cr - 46.0,
                            top: ry + 5.0,
                            right: cr,
                            bottom: ry + 27.0,
                        };
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: del_r,
                                radiusX: UiRadius::CONTROL_INNER,
                                radiusY: UiRadius::CONTROL_INNER,
                            },
                            &b_sel,
                        );
                        draw_str(rt, &d2d.font_seg_center, "删除", del_r, &b_ink2);
                        rt.DrawLine(
                            D2D_POINT_2F { x: cx, y: ry + rule_h - 1.0 },
                            D2D_POINT_2F { x: cr, y: ry + rule_h - 1.0 },
                            &b_hair,
                            1.0,
                            None,
                        );
                    }
                    rules_vis as f32 * rule_h
                };

                // Recent intercept log section with one-click "放行" (allow)
                let log_hdr_y = rules_top + rules_block_h + 14.0;
                let logs = PopupBlockerWorker::recent_log_snapshot();
                let log_hdr = format!("最近拦截记录（{}）", logs.len());
                draw_str(
                    rt,
                    &d2d.font_bold,
                    &log_hdr,
                    D2D_RECT_F {
                        left: cx,
                        top: log_hdr_y,
                        right: cr,
                        bottom: log_hdr_y + 20.0,
                    },
                    &b_ink2,
                );
                let log_top = log_hdr_y + 24.0;
                let log_h = 32.0f32;
                if logs.is_empty() {
                    draw_str(
                        rt,
                        &d2d.font_small,
                        "本次启动以来尚未拦截到广告弹窗",
                        D2D_RECT_F {
                            left: cx,
                            top: log_top + 4.0,
                            right: cr,
                            bottom: log_top + 26.0,
                        },
                        &b_ink3,
                    );
                } else {
                    for (idx, ev) in logs.iter().take(6).enumerate() {
                        let ly = log_top + idx as f32 * log_h;
                        let hhmm = format_local_hhmm(ev.timestamp_ms);
                        let desc = if ev.title.trim().is_empty() {
                            format!("{hhmm}  {} · {}", ev.process_name, ev.rule_name)
                        } else {
                            format!(
                                "{hhmm}  {} · {} ({})",
                                ev.process_name,
                                ev.title.trim(),
                                ev.rule_name
                            )
                        };
                        draw_str(
                            rt,
                            &d2d.font_small,
                            &desc,
                            D2D_RECT_F {
                                left: cx,
                                top: ly + 6.0,
                                right: cr - 62.0,
                                bottom: ly + 26.0,
                            },
                            &b_ink2,
                        );
                        let allow_r = D2D_RECT_F {
                            left: cr - 54.0,
                            top: ly + 4.0,
                            right: cr,
                            bottom: ly + 26.0,
                        };
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: allow_r,
                                radiusX: UiRadius::CONTROL_INNER,
                                radiusY: UiRadius::CONTROL_INNER,
                            },
                            &b_sel,
                        );
                        draw_str(rt, &d2d.font_seg_center, "放行", allow_r, &b_accent);
                        rt.DrawLine(
                            D2D_POINT_2F { x: cx, y: ly + log_h - 1.0 },
                            D2D_POINT_2F { x: cr, y: ly + log_h - 1.0 },
                            &b_hair,
                            1.0,
                            None,
                        );
                    }
                }
            }
            SettingsTab::Storage => {
                let lim = format!("{} 条", st.config.history.total_limit);
                draw_storage_compact_value_row(
                    rt, d2d, cx, cr, STORAGE_ROW_TOP,
                    ZH.storage_limit, &lim,
                    &b_ink1, &b_hair, &b_accent,
                );
                draw_storage_compact_switch_row(
                    rt, d2d, cx, cr, STORAGE_ROW_TOP + STORAGE_ROW_H,
                    ZH.storage_rich, st.config.history.save_rich_text,
                    &b_ink1, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_storage_compact_value_row(
                    rt, d2d, cx, cr, STORAGE_ROW_TOP + STORAGE_ROW_H * 2.0,
                    ZH.storage_export_csv, ZH.act_export,
                    &b_ink1, &b_hair, &b_accent,
                );
                draw_storage_compact_value_row(
                    rt, d2d, cx, cr, STORAGE_ROW_TOP + STORAGE_ROW_H * 3.0,
                    ZH.storage_rebuild_idx, ZH.act_rebuild,
                    &b_ink1, &b_hair, &b_accent,
                );
                draw_clear_history_card(
                    rt, d2d, st, cx, cr, dark,
                    &b_ink1, &b_ink2, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white, &b_ok,
                );
            }
            SettingsTab::Privacy => {
                draw_switch_row(
                    rt, d2d, cx, cr, 62.0,
                    ZH.priv_mask,
                    "隐藏密钥与凭证，查看时需确认",
                    st.config.privacy.mask_by_default,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 118.0,
                    ZH.priv_encrypt,
                    "加密本地正文与缩略图文件",
                    st.config.privacy.encrypt_db,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 174.0,
                    ZH.priv_secure_del,
                    "删除前零字节覆写临时文件",
                    st.config.privacy.secure_delete_temp,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                let excluded = st.config.privacy.excluded_processes.join(", ");
                draw_value_row(
                    rt, d2d, cx, cr, 230.0,
                    ZH.priv_excluded,
                    &excluded,
                    ZH.priv_active,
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
                    ZH.perf_memory,
                    "工作集内存",
                    &format!("{mem_mb:.1} MB"),
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 118.0,
                    ZH.perf_items_handles,
                    "系统句柄与历史条目",
                    &format!("{} · {} 条", st.perf.handle_count, st.perf.item_count),
                    &b_ink1, &b_ink3, &b_hair, &b_ink1,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 174.0,
                    ZH.perf_latency,
                    "触发首帧 / 最近搜索",
                    &format!("{} ms / {} ms", st.perf.last_trigger_ms, st.perf.last_search_ms),
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 230.0,
                    ZH.perf_disk,
                    "数据库 / 附件 / 缩略图",
                    &format!("{db_kb:.0} KB / {blob_mb:.1} MB / {thumb_kb:.0} KB"),
                    &b_ink1, &b_ink3, &b_hair, &b_ink1,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 286.0,
                    ZH.perf_clear_thumbs,
                    "不影响原图，按需重建",
                    ZH.act_clear_now,
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
            }
            SettingsTab::About => {
                let card_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx,
                        top: 64.0,
                        right: cr,
                        bottom: ABOUT_CARD_BOTTOM,
                    },
                    radiusX: UiRadius::CARD,
                    radiusY: UiRadius::CARD,
                };
                rt.FillRoundedRectangle(&card_rr, &b_sel);
                rt.DrawRoundedRectangle(&card_rr, &b_hair, 1.0, None);

                let ver_title = format!("{} v{CURRENT_VERSION}", ZH.app_name);
                draw_str(
                    rt,
                    &d2d.font_title,
                    &ver_title,
                    D2D_RECT_F { left: cx + 16.0, top: 76.0, right: cr - 130.0, bottom: 102.0 },
                    &b_ink1,
                );

                let (status_badge, badge_brush) = match &st.update_state {
                    UpdateState::Idle => ("未检查".to_string(), &b_ink3),
                    UpdateState::Checking => ("检查中…".to_string(), &b_accent),
                    UpdateState::UpToDate { .. } => ("已是最新".to_string(), &b_ok),
                    UpdateState::Available(info) => (format!("v{}", info.version), &b_accent),
                    UpdateState::Downloading { downloaded, total, .. } => {
                        if *total > 0 {
                            let pct = ((*downloaded as f64 / *total as f64) * 100.0).round() as u32;
                            (format!("{pct}%"), &b_accent)
                        } else {
                            ("下载中…".to_string(), &b_accent)
                        }
                    }
                    UpdateState::Applying { .. } => ("重启中…".to_string(), &b_accent),
                    UpdateState::ReadyToRestart { version, .. } => {
                        (format!("v{version} 就绪"), &b_ok)
                    }
                    UpdateState::Error(_) => ("更新失败".to_string(), &b_warn),
                };
                draw_str(
                    rt,
                    &d2d.font_val_right,
                    &status_badge,
                    D2D_RECT_F { left: cr - 140.0, top: 80.0, right: cr - 16.0, bottom: 102.0 },
                    badge_brush,
                );

                draw_str(
                    rt,
                    &d2d.font_small,
                    "Windows 原生工具 · 在线热更新",
                    D2D_RECT_F { left: cx + 16.0, top: 104.0, right: cr - 16.0, bottom: 124.0 },
                    &b_ink3,
                );

                match &st.update_state {
                    UpdateState::Downloading {
                        version,
                        downloaded,
                        total,
                    } => {
                        let bar_l = cx + 16.0;
                        let bar_r = cr - 16.0;
                        let track_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F { left: bar_l, top: 134.0, right: bar_r, bottom: 140.0 },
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
                                top: 134.0,
                                right: bar_l + (bar_r - bar_l) * frac,
                                bottom: 140.0,
                            },
                            radiusX: 3.0,
                            radiusY: 3.0,
                        };
                        rt.FillRoundedRectangle(&fill_rr, &b_accent);
                        let prog_txt = if *total > 0 {
                            format!(
                                "v{version} · {} / {}",
                                format_bytes(*downloaded as usize),
                                format_bytes(*total as usize)
                            )
                        } else {
                            format!("v{version} · {}", format_bytes(*downloaded as usize))
                        };
                        draw_str(
                            rt,
                            &d2d.font_small,
                            &prog_txt,
                            D2D_RECT_F { left: cx + 16.0, top: 145.0, right: cr - 16.0, bottom: 164.0 },
                            &b_ink2,
                        );
                    }
                    other => {
                        let (detail, detail_brush) = match other {
                            UpdateState::Idle => ("从 GitHub Releases 检查更新".to_string(), &b_ink2),
                            UpdateState::Checking => ("正在连接 GitHub…".to_string(), &b_ink2),
                            UpdateState::UpToDate { checked_at } => (
                                format!("已是最新版 · {checked_at}"),
                                &b_ink2,
                            ),
                            UpdateState::Available(info) => (
                                format!(
                                    "v{}（{}）：{}",
                                    info.version,
                                    if info.asset_size == 0 { "x64".into() } else { format_bytes(info.asset_size as usize) },
                                    info.release_notes
                                ),
                                &b_ink1,
                            ),
                            UpdateState::Applying { version } => (
                                format!("正在更新至 v{version}…"),
                                &b_accent,
                            ),
                            UpdateState::ReadyToRestart { version, .. } => (
                                format!("v{version} 已就绪，点击重启生效"),
                                &b_ok,
                            ),
                            UpdateState::Error(msg) => (msg.clone(), &b_warn),
                            UpdateState::Downloading { .. } => unreachable!(),
                        };
                        draw_str(
                            rt,
                            &d2d.font_small_wrap,
                            &detail,
                            D2D_RECT_F { left: cx + 16.0, top: 128.0, right: cr - 16.0, bottom: 166.0 },
                            detail_brush,
                        );
                    }
                }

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
                    UpdateState::Available(_) => ZH.about_update_now,
                    UpdateState::ReadyToRestart { .. } => "重启更新",
                    UpdateState::Checking => "检查中…",
                    UpdateState::Downloading { .. } => "下载中…",
                    UpdateState::Applying { .. } => "重启中…",
                    _ => ZH.about_check,
                };
                let btn1 = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx + 16.0,
                        top: ABOUT_BTN_TOP,
                        right: cx + 156.0,
                        bottom: ABOUT_BTN_BOTTOM,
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

                let btn2_lbl = if has_avail { "重检" } else { ZH.about_releases };
                let btn2 = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx + 166.0,
                        top: ABOUT_BTN_TOP,
                        right: (cx + 276.0).min(cr - 16.0),
                        bottom: ABOUT_BTN_BOTTOM,
                    },
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                };
                rt.DrawRoundedRectangle(&btn2, &b_hair, 1.0, None);
                draw_str(rt, &d2d.font_seg_center, btn2_lbl, btn2.rect, &b_ink2);

                if has_avail && cx + 396.0 <= cr - 12.0 {
                    let btn3 = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: cx + 286.0,
                            top: ABOUT_BTN_TOP,
                            right: cx + 396.0,
                            bottom: ABOUT_BTN_BOTTOM,
                        },
                        radiusX: UiRadius::CONTROL,
                        radiusY: UiRadius::CONTROL,
                    };
                    rt.DrawRoundedRectangle(&btn3, &b_hair, 1.0, None);
                    draw_str(rt, &d2d.font_seg_center, ZH.about_releases, btn3.rect, &b_ink2);
                }

                draw_switch_row(
                    rt, d2d, cx, cr, ABOUT_AUTOCHECK_Y,
                    ZH.about_auto_check,
                    "启动时静默检查新版本",
                    st.config.auto_check_updates,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_value_row(
                    rt, d2d, cx, cr, ABOUT_SAFETY_Y,
                    ZH.about_safe_update,
                    "升级前自动备份，失败自动回滚",
                    ZH.about_safe_tag,
                    &b_ink1, &b_ink3, &b_hair, &b_ink2,
                );
                draw_value_row(
                    rt, d2d, cx, cr, ABOUT_REPO_Y,
                    ZH.about_repo,
                    "github.com/xiaomaolu/clipisland",
                    ZH.about_changelog,
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
            }
        }

        // Render floating hotkey dropdown popup LAST so it cleanly overlays lower rows.
        if st.tab == SettingsTab::Shortcuts {
            if let Some(field) = st.hotkey_menu_field() {
                let current_spec = match field {
                    HotkeyField::Open => st.config.hotkey.open.as_str(),
                    HotkeyField::Pause => st.config.hotkey.pause.as_str(),
                    HotkeyField::FileSearch => st.config.hotkey.file_search.as_str(),
                    HotkeyField::QuickNote => st.config.hotkey.quick_note.as_str(),
                };
                draw_hotkey_dropdown_menu(
                    rt,
                    d2d,
                    cr,
                    field,
                    current_spec,
                    st.hotkey_menu_hover(),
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

        // Render floating Storage source-app dropdown LAST so it cleanly overlays the card.
        let content_h = (win_h - layout.top_bar_h + st.scroll_y).max(win_h);
        if st.tab == SettingsTab::Storage && st.is_source_menu_open() {
            draw_source_dropdown_menu(
                rt,
                d2d,
                st,
                cx,
                cr,
                content_h,
                dark,
                &b_ink1,
                &b_ink2,
                &b_ink3,
                &b_hair,
                &b_sel,
                &b_accent,
            );
        }

        // Reset scroll transform, pop content clip, and draw subtle scrollbar when scrollable
        rt.SetTransform(&Matrix3x2::identity());
        rt.PopAxisAlignedClip();

        let max_scroll = max_scroll_for_tab_cfg(st.tab, &st.config, win_h, layout.top_bar_h);
        if max_scroll > 0.5
            && !widget_detail_view::is_open()
            && !zone_editor_view::is_open()
            && !notes_view::is_open()
        {
            let track_h = (win_h - layout.top_bar_h - 12.0).max(40.0);
            let total_h = tab_content_height_for(st.tab, &st.config);
            let thumb_h = ((track_h / total_h) * track_h).clamp(28.0, track_h * 0.75);
            let frac = (st.scroll_y / max_scroll).clamp(0.0, 1.0);
            let thumb_y = layout.top_bar_h + 6.0 + frac * (track_h - thumb_h);
            let thumb_rgba = if dark {
                [1.0, 1.0, 1.0, 0.22]
            } else {
                [0.06, 0.09, 0.16, 0.18]
            };
            if let Some(b_thumb) = mk_brush(rt, thumb_rgba) {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: win_w - 6.0,
                            top: thumb_y,
                            right: win_w - 2.0,
                            bottom: thumb_y + thumb_h,
                        },
                        radiusX: 2.0,
                        radiusY: 2.0,
                    },
                    &b_thumb,
                );
            }
        }

        d2d_kit::is_device_lost(&rt.EndDraw(None, None))
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_storage_compact_value_row(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    x: f32,
    r: f32,
    y: f32,
    title: &str,
    value: &str,
    b_ink1: &ID2D1SolidColorBrush,
    b_hair: &ID2D1SolidColorBrush,
    b_val: &ID2D1SolidColorBrush,
) {
    draw_str(
        rt,
        &d2d.font_bold,
        title,
        D2D_RECT_F {
            left: x,
            top: y + 12.0,
            right: r - 110.0,
            bottom: y + 32.0,
        },
        b_ink1,
    );
    draw_str(
        rt,
        &d2d.font_val_right,
        value,
        D2D_RECT_F {
            left: r - 120.0,
            top: y + 12.0,
            right: r,
            bottom: y + 32.0,
        },
        b_val,
    );
    rt.DrawLine(
        D2D_POINT_2F { x, y: y + STORAGE_ROW_H - 1.0 },
        D2D_POINT_2F { x: r, y: y + STORAGE_ROW_H - 1.0 },
        b_hair,
        1.0,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_storage_compact_switch_row(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    x: f32,
    r: f32,
    y: f32,
    title: &str,
    on: bool,
    b_ink1: &ID2D1SolidColorBrush,
    b_hair: &ID2D1SolidColorBrush,
    b_off: &ID2D1SolidColorBrush,
    b_accent: &ID2D1SolidColorBrush,
    b_white: &ID2D1SolidColorBrush,
) {
    draw_str(
        rt,
        &d2d.font_bold,
        title,
        D2D_RECT_F {
            left: x,
            top: y + 12.0,
            right: r - 60.0,
            bottom: y + 32.0,
        },
        b_ink1,
    );
    let sw = D2D_RECT_F {
        left: r - 38.0,
        top: y + 11.0,
        right: r,
        bottom: y + 33.0,
    };
    let rr = D2D1_ROUNDED_RECT {
        rect: sw,
        radiusX: 11.0,
        radiusY: 11.0,
    };
    rt.FillRoundedRectangle(&rr, if on { b_accent } else { b_off });
    let kx = if on { sw.right - 11.0 } else { sw.left + 11.0 };
    rt.FillEllipse(
        &D2D1_ELLIPSE {
            point: D2D_POINT_2F { x: kx, y: sw.top + 11.0 },
            radiusX: 8.5,
            radiusY: 8.5,
        },
        b_white,
    );
    rt.DrawLine(
        D2D_POINT_2F { x, y: y + STORAGE_ROW_H - 1.0 },
        D2D_POINT_2F { x: r, y: y + STORAGE_ROW_H - 1.0 },
        b_hair,
        1.0,
        None,
    );
}

/// Draws a crisp 18×18 native Windows application icon (loaded asynchronously via `shell_icons`)
/// or a clean Kubai vector fallback when no executable icon is available.
#[allow(clippy::too_many_arguments)]
unsafe fn draw_app_icon_slot(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    hwnd: HWND,
    is_all: bool,
    source_app: Option<&str>,
    process_path: Option<&str>,
    x: f32,
    y: f32,
    size: f32,
    b_rail: &ID2D1SolidColorBrush,
    b_ink2: &ID2D1SolidColorBrush,
    b_ink3: &ID2D1SolidColorBrush,
) {
    let rect = D2D_RECT_F {
        left: x,
        top: y,
        right: x + size,
        bottom: y + size,
    };
    if is_all {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect, radiusX: 4.0, radiusY: 4.0 },
            b_rail,
        );
        icons::draw_kubai_icon(
            rt,
            KubaiIcon::LayoutPanelTop,
            x + 3.0,
            y + 3.0,
            size - 6.0,
            b_ink2,
            d2d.round_stroke.as_ref(),
            false,
        );
        return;
    }

    if let Some(exe_path) = shell_icons::resolve_app_exe_path(source_app, process_path) {
        let cached = d2d.icon_bitmaps.borrow().get(&exe_path).cloned();
        let bmp = if let Some(b) = cached {
            Some(b)
        } else if let Some(rgba) = shell_icons::get_or_request(&exe_path, hwnd, false) {
            if let Some(created) = shell_icons::create_d2d_bitmap(rt, &rgba) {
                let mut map = d2d.icon_bitmaps.borrow_mut();
                if map.len() >= 128 {
                    map.clear();
                }
                map.insert(exe_path, created.clone());
                Some(created)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(bitmap) = bmp {
            rt.DrawBitmap(
                &bitmap,
                Some(&rect),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
            return;
        }
    }

    // Fallback: clean flat badge + subtle app glyph
    rt.FillRoundedRectangle(
        &D2D1_ROUNDED_RECT { rect, radiusX: 4.0, radiusY: 4.0 },
        b_rail,
    );
    icons::draw_kubai_icon(
        rt,
        KubaiIcon::Clipboard,
        x + 3.0,
        y + 3.0,
        size - 6.0,
        b_ink3,
        d2d.round_stroke.as_ref(),
        false,
    );
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_clear_history_card(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    st: &SettingsState,
    cx: f32,
    cr: f32,
    dark: bool,
    b_ink1: &ID2D1SolidColorBrush,
    b_ink2: &ID2D1SolidColorBrush,
    b_ink3: &ID2D1SolidColorBrush,
    b_hair: &ID2D1SolidColorBrush,
    b_sel: &ID2D1SolidColorBrush,
    b_accent: &ID2D1SolidColorBrush,
    b_white: &ID2D1SolidColorBrush,
    b_ok: &ID2D1SolidColorBrush,
) {
    let surface_rgba = if dark { [0.095, 0.108, 0.138, 1.0] } else { [0.972, 0.976, 0.984, 1.0] };
    let rail_rgba = if dark { [0.125, 0.142, 0.180, 1.0] } else { [0.942, 0.949, 0.961, 1.0] };
    let field_rgba = if dark { [0.072, 0.082, 0.106, 1.0] } else { [1.0, 1.0, 1.0, 1.0] };
    let danger_rgba = if dark { [0.97, 0.44, 0.44, 1.0] } else { [0.86, 0.15, 0.15, 1.0] };
    let danger_soft_rgba = if dark { [0.22, 0.10, 0.12, 1.0] } else { [0.996, 0.945, 0.945, 1.0] };
    let danger_bd_rgba = if dark { [0.46, 0.18, 0.20, 1.0] } else { [0.988, 0.79, 0.79, 1.0] };

    let b_surface = mk_brush(rt, surface_rgba).unwrap_or_else(|| b_sel.clone());
    let b_rail = mk_brush(rt, rail_rgba).unwrap_or_else(|| b_sel.clone());
    let b_field = mk_brush(rt, field_rgba).unwrap_or_else(|| b_white.clone());
    let b_danger = mk_brush(rt, danger_rgba).unwrap_or_else(|| b_accent.clone());
    let b_danger_soft = mk_brush(rt, danger_soft_rgba).unwrap_or_else(|| b_sel.clone());
    let b_danger_bd = mk_brush(rt, danger_bd_rgba).unwrap_or_else(|| b_danger.clone());

    let card_r = D2D_RECT_F {
        left: cx,
        top: CLEAR_CARD_TOP,
        right: cr,
        bottom: CLEAR_CARD_BOTTOM,
    };
    let card_rr = D2D1_ROUNDED_RECT {
        rect: card_r,
        radiusX: UiRadius::CARD,
        radiusY: UiRadius::CARD,
    };
    rt.FillRoundedRectangle(&card_rr, &b_surface);
    rt.DrawRoundedRectangle(&card_rr, b_hair, 1.0, None);

    // Header: "清理历史" + optional quiet "重置"
    draw_str(
        rt,
        &d2d.font_bold,
        "清理历史",
        D2D_RECT_F {
            left: cx + 16.0,
            top: CLEAR_CARD_TOP + 10.0,
            right: cr - 80.0,
            bottom: CLEAR_CARD_HEADER_BOTTOM - 6.0,
        },
        b_ink1,
    );
    if !st.clear_draft.is_default() {
        draw_str(
            rt,
            &d2d.font_val_right,
            "重置",
            clear_reset_btn_rect(cr),
            b_ink3,
        );
    }
    rt.DrawLine(
        D2D_POINT_2F { x: cx, y: CLEAR_CARD_HEADER_BOTTOM },
        D2D_POINT_2F { x: cr, y: CLEAR_CARD_HEADER_BOTTOM },
        b_hair,
        1.0,
        None,
    );

    let ctrl_l = clear_ctrl_left(cx);
    let ctrl_r = clear_ctrl_right(cr);

    // Row 1: 时间 (grouped: 全部 | 1 小时内 今天 | 超过 7 天 超过 30 天 超过 90 天)
    draw_str(
        rt,
        &d2d.font_small,
        "时间",
        D2D_RECT_F {
            left: cx + 16.0,
            top: CLEAR_TIME_TOP + 7.0,
            right: ctrl_l - 6.0,
            bottom: CLEAR_TIME_TOP + CLEAR_TIME_H - 4.0,
        },
        b_ink3,
    );
    let time_rail_rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: ctrl_l,
            top: CLEAR_TIME_TOP,
            right: ctrl_r,
            bottom: CLEAR_TIME_TOP + CLEAR_TIME_H,
        },
        radiusX: UiRadius::CONTROL,
        radiusY: UiRadius::CONTROL,
    };
    rt.FillRoundedRectangle(&time_rail_rr, &b_rail);
    let time_cells = clear_time_cell_rects(cx, cr);
    // Subtle vertical group separators between All | Recent | Older
    for sep_idx in [1usize, 3usize] {
        let sx = (time_cells[sep_idx - 1].1.right + time_cells[sep_idx].1.left) * 0.5;
        rt.DrawLine(
            D2D_POINT_2F { x: sx, y: CLEAR_TIME_TOP + 7.0 },
            D2D_POINT_2F { x: sx, y: CLEAR_TIME_TOP + CLEAR_TIME_H - 7.0 },
            b_hair,
            1.0,
            None,
        );
    }
    for (preset, r) in time_cells {
        let active = st.clear_draft.time == preset;
        if active {
            let rr = D2D1_ROUNDED_RECT {
                rect: r,
                radiusX: UiRadius::CONTROL_INNER,
                radiusY: UiRadius::CONTROL_INNER,
            };
            rt.FillRoundedRectangle(&rr, &b_field);
            rt.DrawRoundedRectangle(&rr, b_hair, 1.0, None);
        }
        draw_str(
            rt,
            &d2d.font_seg_center,
            preset.label(),
            r,
            if active { b_ink1 } else { b_ink2 },
        );
    }

    // Row 2: 类型 (6 equal cells: 全部 文本 图片 链接 文件 敏感)
    draw_str(
        rt,
        &d2d.font_small,
        "类型",
        D2D_RECT_F {
            left: cx + 16.0,
            top: CLEAR_TYPE_TOP + 7.0,
            right: ctrl_l - 6.0,
            bottom: CLEAR_TYPE_TOP + CLEAR_TYPE_H - 4.0,
        },
        b_ink3,
    );
    let type_rail_rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: ctrl_l,
            top: CLEAR_TYPE_TOP,
            right: ctrl_r,
            bottom: CLEAR_TYPE_TOP + CLEAR_TYPE_H,
        },
        radiusX: UiRadius::CONTROL,
        radiusY: UiRadius::CONTROL,
    };
    rt.FillRoundedRectangle(&type_rail_rr, &b_rail);
    for (ty, r) in clear_type_cell_rects(cx, cr) {
        let active = st.clear_draft.type_filter == ty;
        let is_sens = ty == ClearTypeFilter::Sensitive;
        if active {
            let rr = D2D1_ROUNDED_RECT {
                rect: r,
                radiusX: UiRadius::CONTROL_INNER,
                radiusY: UiRadius::CONTROL_INNER,
            };
            rt.FillRoundedRectangle(&rr, if is_sens { &b_danger_soft } else { &b_field });
            rt.DrawRoundedRectangle(&rr, if is_sens { &b_danger_bd } else { b_hair }, 1.0, None);
        }
        draw_str(
            rt,
            &d2d.font_seg_center,
            ty.label(),
            r,
            if active && is_sens {
                &b_danger
            } else if active {
                b_ink1
            } else {
                b_ink2
            },
        );
    }

    // Row 3: 来源 (flat dropdown trigger with 18×18 native app icon)
    draw_str(
        rt,
        &d2d.font_small,
        "来源",
        D2D_RECT_F {
            left: cx + 16.0,
            top: CLEAR_SOURCE_TOP + 9.0,
            right: ctrl_l - 6.0,
            bottom: CLEAR_SOURCE_TOP + CLEAR_SOURCE_H - 6.0,
        },
        b_ink3,
    );
    let src_r = clear_source_trigger_rect(cx, cr);
    let src_rr = D2D1_ROUNDED_RECT {
        rect: src_r,
        radiusX: UiRadius::CONTROL,
        radiusY: UiRadius::CONTROL,
    };
    rt.FillRoundedRectangle(&src_rr, &b_field);
    let src_open = st.is_source_menu_open();
    rt.DrawRoundedRectangle(
        &src_rr,
        if src_open { b_accent } else { b_hair },
        if src_open { 1.3 } else { 1.0 },
        None,
    );

    let (is_all_src, sel_app, sel_path, sel_label, sel_meta) = match &st.clear_draft.source {
        ClearSourceFilter::All => (
            true,
            None,
            None,
            ZH.clear_all_apps.to_string(),
            format!("{} 个来源", st.clear_snap.sources.len()),
        ),
        ClearSourceFilter::Unknown => {
            let stat = st.clear_snap.sources.iter().find(|s| s.key.is_empty());
            let meta = stat
                .map(|s| format!("{} 条 · {}", s.matched_count, format_bytes(s.matched_bytes as usize)))
                .unwrap_or_else(|| "0 条".to_string());
            (false, None, None, ZH.clear_unknown_app.to_string(), meta)
        }
        ClearSourceFilter::App(k) => {
            if let Some(s) = st.clear_snap.sources.iter().find(|s| s.key == *k) {
                (
                    false,
                    s.source_app.as_deref(),
                    s.process_path.as_deref(),
                    friendly_app_name(s.source_app.as_deref()),
                    format!("{} 条 · {}", s.matched_count, format_bytes(s.matched_bytes as usize)),
                )
            } else {
                (
                    false,
                    Some(k.as_str()),
                    None,
                    friendly_app_name(Some(k.as_str())),
                    "0 条".to_string(),
                )
            }
        }
    };
    draw_app_icon_slot(
        rt,
        d2d,
        st.hwnd,
        is_all_src,
        sel_app,
        sel_path,
        src_r.left + 9.0,
        src_r.top + 8.0,
        18.0,
        &b_rail,
        b_ink2,
        b_ink3,
    );
    draw_str(
        rt,
        &d2d.font_bold,
        &sel_label,
        D2D_RECT_F {
            left: src_r.left + 34.0,
            top: src_r.top + 8.0,
            right: src_r.right - 138.0,
            bottom: src_r.bottom - 6.0,
        },
        b_ink1,
    );
    draw_str(
        rt,
        &d2d.font_val_right,
        &sel_meta,
        D2D_RECT_F {
            left: src_r.right - 138.0,
            top: src_r.top + 9.0,
            right: src_r.right - 28.0,
            bottom: src_r.bottom - 6.0,
        },
        b_ink3,
    );
    icons::draw_kubai_icon(
        rt,
        if src_open {
            KubaiIcon::ChevronUp
        } else {
            KubaiIcon::ChevronDown
        },
        src_r.right - 22.0,
        src_r.top + 10.0,
        14.0,
        if src_open { b_accent } else { b_ink3 },
        d2d.round_stroke.as_ref(),
        false,
    );

    // Row 4: 保留置顶与收藏 toggle
    draw_str(
        rt,
        &d2d.font_body,
        ZH.clear_protect,
        D2D_RECT_F {
            left: cx + 16.0,
            top: CLEAR_PROTECT_TOP + 7.0,
            right: cx + 132.0,
            bottom: CLEAR_PROTECT_TOP + CLEAR_PROTECT_H - 4.0,
        },
        b_ink2,
    );
    if !st.clear_draft.protect_pinned_fav {
        draw_str(
            rt,
            &d2d.font_small,
            ZH.clear_protect_warn,
            D2D_RECT_F {
                left: cx + 124.0,
                top: CLEAR_PROTECT_TOP + 8.0,
                right: ctrl_r - 50.0,
                bottom: CLEAR_PROTECT_TOP + CLEAR_PROTECT_H - 4.0,
            },
            &b_danger,
        );
    }
    let sw = clear_protect_switch_rect(cr);
    let sw_rr = D2D1_ROUNDED_RECT {
        rect: sw,
        radiusX: 11.0,
        radiusY: 11.0,
    };
    let protect_on = st.clear_draft.protect_pinned_fav;
    rt.FillRoundedRectangle(&sw_rr, if protect_on { b_accent } else { b_sel });
    let kx = if protect_on { sw.right - 11.0 } else { sw.left + 11.0 };
    rt.FillEllipse(
        &D2D1_ELLIPSE {
            point: D2D_POINT_2F { x: kx, y: sw.top + 11.0 },
            radiusX: 8.5,
            radiusY: 8.5,
        },
        b_white,
    );

    // Footer divider & live summary + two-step confirm button
    rt.DrawLine(
        D2D_POINT_2F { x: cx, y: CLEAR_FOOTER_DIV_Y },
        D2D_POINT_2F { x: cr, y: CLEAR_FOOTER_DIV_Y },
        b_hair,
        1.0,
        None,
    );

    let p = &st.clear_snap.preview;
    let btn_r = clear_exec_btn_rect(cr);
    let summary_text = if p.match_count == 0 {
        if p.protected_skipped > 0 {
            format!("{}（{} 条受保护）", ZH.clear_empty, p.protected_skipped)
        } else {
            ZH.clear_empty.to_string()
        }
    } else if p.protected_skipped > 0 {
        format!(
            "{} 条 · {} · 跳过 {} 条",
            p.match_count,
            format_bytes(p.estimated_bytes as usize),
            p.protected_skipped
        )
    } else {
        format!("{} 条 · {}", p.match_count, format_bytes(p.estimated_bytes as usize))
    };
    draw_str(
        rt,
        if p.match_count > 0 { &d2d.font_bold } else { &d2d.font_small },
        &summary_text,
        D2D_RECT_F {
            left: cx + 16.0,
            top: CLEAR_FOOTER_BTN_TOP + 7.0,
            right: btn_r.left - 10.0,
            bottom: CLEAR_FOOTER_BTN_TOP + CLEAR_FOOTER_BTN_H - 4.0,
        },
        if p.match_count > 0 { b_ink1 } else { b_ink3 },
    );

    let is_full_wipe = st.clear_draft.time == ClearTimePreset::All
        && st.clear_draft.type_filter == ClearTypeFilter::All
        && st.clear_draft.source == ClearSourceFilter::All;
    let btn_rr = D2D1_ROUNDED_RECT {
        rect: btn_r,
        radiusX: UiRadius::CONTROL,
        radiusY: UiRadius::CONTROL,
    };
    let (btn_label, btn_fill, btn_bd, btn_txt) = if p.match_count == 0 {
        (ZH.clear_btn.to_string(), &b_rail, b_hair, b_ink3)
    } else if st.is_clear_confirming() {
        let lbl = if is_full_wipe {
            ZH.clear_confirm_all.to_string()
        } else {
            format!("确认清除 {} 条？", p.match_count)
        };
        (lbl, &b_danger, &b_danger, b_white)
    } else {
        let lbl = if is_full_wipe {
            format!("清空 ({})", p.match_count)
        } else {
            format!("{} {} 条", ZH.clear_btn, p.match_count)
        };
        (lbl, &b_danger_soft, &b_danger_bd, &b_danger)
    };
    rt.FillRoundedRectangle(&btn_rr, btn_fill);
    rt.DrawRoundedRectangle(&btn_rr, btn_bd, 1.0, None);
    draw_str(rt, &d2d.font_seg_center, &btn_label, btn_r, btn_txt);

    // Optional feedback line at bottom of card
    if let Some(ref msg) = st.clear_snap.feedback {
        draw_str(
            rt,
            &d2d.font_small,
            msg,
            D2D_RECT_F {
                left: cx + 16.0,
                top: CLEAR_FEEDBACK_TOP,
                right: cr - 16.0,
                bottom: CLEAR_CARD_BOTTOM - 6.0,
            },
            b_ok,
        );
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_source_dropdown_menu(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    st: &SettingsState,
    cx: f32,
    cr: f32,
    win_h: f32,
    dark: bool,
    b_ink1: &ID2D1SolidColorBrush,
    b_ink2: &ID2D1SolidColorBrush,
    b_ink3: &ID2D1SolidColorBrush,
    b_hair: &ID2D1SolidColorBrush,
    b_sel: &ID2D1SolidColorBrush,
    b_accent: &ID2D1SolidColorBrush,
) {
    let total_rows = 1 + st.clear_snap.sources.len();
    let mr = clear_source_menu_rect(cx, cr, win_h, total_rows);
    let bg_rgba = if dark { [0.095, 0.108, 0.135, 1.0] } else { [1.0, 1.0, 1.0, 1.0] };
    let rail_rgba = if dark { [0.14, 0.16, 0.20, 1.0] } else { [0.94, 0.95, 0.965, 1.0] };
    let accent_soft_rgba = if dark { [0.11, 0.17, 0.28, 1.0] } else { [0.93, 0.955, 0.996, 1.0] };

    let b_bg = mk_brush(rt, bg_rgba).unwrap_or_else(|| b_sel.clone());
    let b_rail = mk_brush(rt, rail_rgba).unwrap_or_else(|| b_sel.clone());
    let b_accent_soft = mk_brush(rt, accent_soft_rgba).unwrap_or_else(|| b_sel.clone());

    let menu_rr = D2D1_ROUNDED_RECT {
        rect: mr,
        radiusX: UiRadius::CARD,
        radiusY: UiRadius::CARD,
    };
    rt.FillRoundedRectangle(&menu_rr, &b_bg);
    rt.DrawRoundedRectangle(&menu_rr, b_hair, 1.2, None);

    let vis = total_rows.clamp(1, CLEAR_SOURCE_MENU_MAX_ROWS);
    let all_matched_cnt: usize = st.clear_snap.sources.iter().map(|s| s.matched_count).sum();
    let all_matched_bytes: u64 = st.clear_snap.sources.iter().map(|s| s.matched_bytes).sum();
    let menu_scroll = st.source_menu_scroll();
    let menu_hover = st.source_menu_hover();

    for slot in 0..vis {
        let idx = menu_scroll + slot;
        if idx >= total_rows {
            break;
        }
        let row_top = mr.top + 4.0 + slot as f32 * CLEAR_SOURCE_MENU_ITEM_H;
        let row_r = D2D_RECT_F {
            left: mr.left + 4.0,
            top: row_top,
            right: mr.right - 4.0,
            bottom: row_top + CLEAR_SOURCE_MENU_ITEM_H,
        };
        let is_selected = if idx == 0 {
            st.clear_draft.source == ClearSourceFilter::All
        } else if let Some(s) = st.clear_snap.sources.get(idx - 1) {
            if s.key.is_empty() {
                st.clear_draft.source == ClearSourceFilter::Unknown
            } else {
                st.clear_draft.source == ClearSourceFilter::App(s.key.clone())
            }
        } else {
            false
        };
        let is_hovered = menu_hover == Some(idx);

        if is_selected || is_hovered {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: row_r,
                    radiusX: UiRadius::CONTROL_INNER,
                    radiusY: UiRadius::CONTROL_INNER,
                },
                if is_selected { &b_accent_soft } else { b_sel },
            );
        }

        if idx == 0 {
            draw_app_icon_slot(
                rt,
                d2d,
                st.hwnd,
                true,
                None,
                None,
                row_r.left + 6.0,
                row_r.top + 7.0,
                18.0,
                &b_rail,
                b_ink2,
                b_ink3,
            );
            draw_str(
                rt,
                if is_selected { &d2d.font_bold } else { &d2d.font_body },
                "全部应用",
                D2D_RECT_F {
                    left: row_r.left + 30.0,
                    top: row_r.top + 7.0,
                    right: row_r.right - 120.0,
                    bottom: row_r.bottom - 5.0,
                },
                if is_selected { b_accent } else { b_ink1 },
            );
            let meta = format!(
                "{} 条 · {}",
                all_matched_cnt,
                format_bytes(all_matched_bytes as usize)
            );
            draw_str(
                rt,
                &d2d.font_val_right,
                &meta,
                D2D_RECT_F {
                    left: row_r.right - 128.0,
                    top: row_r.top + 8.0,
                    right: row_r.right - 8.0,
                    bottom: row_r.bottom - 5.0,
                },
                if is_selected { b_accent } else { b_ink3 },
            );
        } else if let Some(stat) = st.clear_snap.sources.get(idx - 1) {
            let dimmed = stat.matched_count == 0;
            draw_app_icon_slot(
                rt,
                d2d,
                st.hwnd,
                false,
                stat.source_app.as_deref(),
                stat.process_path.as_deref(),
                row_r.left + 6.0,
                row_r.top + 7.0,
                18.0,
                &b_rail,
                b_ink2,
                b_ink3,
            );
            let label = friendly_app_name(stat.source_app.as_deref());
            draw_str(
                rt,
                if is_selected { &d2d.font_bold } else { &d2d.font_body },
                &label,
                D2D_RECT_F {
                    left: row_r.left + 30.0,
                    top: row_r.top + 7.0,
                    right: row_r.right - 120.0,
                    bottom: row_r.bottom - 5.0,
                },
                if is_selected {
                    b_accent
                } else if dimmed {
                    b_ink3
                } else {
                    b_ink1
                },
            );
            let meta = if stat.matched_count == 0 {
                format!("0 / {} 条", stat.total_count)
            } else {
                format!(
                    "{} 条 · {}",
                    stat.matched_count,
                    format_bytes(stat.matched_bytes as usize)
                )
            };
            draw_str(
                rt,
                &d2d.font_val_right,
                &meta,
                D2D_RECT_F {
                    left: row_r.right - 128.0,
                    top: row_r.top + 8.0,
                    right: row_r.right - 8.0,
                    bottom: row_r.bottom - 5.0,
                },
                if is_selected { b_accent } else { b_ink3 },
            );
        }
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

unsafe fn draw_compact_switch(
    rt: &ID2D1HwndRenderTarget,
    x: f32,
    y: f32,
    checked: bool,
    pal: &ThemePalette,
) {
    let w = 34.0;
    let h = 18.0;
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h },
        radiusX: 9.0,
        radiusY: 9.0,
    };
    if let Some(b_sw) = mk_brush(rt, if checked { pal.accent } else { pal.row_selected }) {
        rt.FillRoundedRectangle(&rr, &b_sw);
    }
    if !checked {
        if let Some(b_bd) = mk_brush(rt, pal.hairline) {
            rt.DrawRoundedRectangle(&rr, &b_bd, 1.0, None);
        }
    }
    if let Some(b_k) = mk_brush(rt, [1.0, 1.0, 1.0, 1.0]) {
        let kx = if checked { x + w - 9.5 } else { x + 9.5 };
        rt.FillEllipse(
            &D2D1_ELLIPSE { point: D2D_POINT_2F { x: kx, y: y + h * 0.5 }, radiusX: 6.5, radiusY: 6.5 },
            &b_k,
        );
    }
}

/// Real 28x28 color-swatch mini card preview (actual card background, 1px border, accent strip, and content lines).
unsafe fn draw_mini_card_swatch(
    rt: &ID2D1HwndRenderTarget,
    x: f32,
    y: f32,
    card: &DesktopWidgetConfig,
) {
    let sz = 28.0;
    let bg_rgb = parse_hex_color(&card.bg_color).unwrap_or([0.08, 0.08, 0.09]);
    let ac_rgb = parse_hex_color(&card.accent_color).unwrap_or([0.36, 0.61, 0.97]);
    let is_light = 0.299 * bg_rgb[0] + 0.587 * bg_rgb[1] + 0.114 * bg_rgb[2] > 0.68;
    let bd_rgba = if is_light { [0.06, 0.09, 0.16, 0.16] } else { [1.0, 1.0, 1.0, 0.16] };
    let l1_rgba = if is_light { [0.06, 0.09, 0.16, 0.24] } else { [1.0, 1.0, 1.0, 0.34] };
    let l2_rgba = if is_light { [0.06, 0.09, 0.16, 0.13] } else { [1.0, 1.0, 1.0, 0.18] };

    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: x, top: y, right: x + sz, bottom: y + sz },
        radiusX: 7.0,
        radiusY: 7.0,
    };
    if let Some(b_bg) = mk_brush(rt, [bg_rgb[0], bg_rgb[1], bg_rgb[2], 1.0]) {
        rt.FillRoundedRectangle(&rr, &b_bg);
    }
    if let Some(b_bd) = mk_brush(rt, bd_rgba) {
        rt.DrawRoundedRectangle(&rr, &b_bd, 1.0, None);
    }
    if let Some(b_ac) = mk_brush(rt, [ac_rgb[0], ac_rgb[1], ac_rgb[2], 1.0]) {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: x + 5.0, top: y + 6.0, right: x + 15.0, bottom: y + 8.5 },
                radiusX: 1.25,
                radiusY: 1.25,
            },
            &b_ac,
        );
    }
    if let Some(b_l1) = mk_brush(rt, l1_rgba) {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: x + 5.0, top: y + 14.5, right: x + 21.0, bottom: y + 17.0 },
                radiusX: 1.25,
                radiusY: 1.25,
            },
            &b_l1,
        );
    }
    if let Some(b_l2) = mk_brush(rt, l2_rgba) {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: x + 5.0, top: y + 19.5, right: x + 16.0, bottom: y + 22.0 },
                radiusX: 1.25,
                radiusY: 1.25,
            },
            &b_l2,
        );
    }
}

unsafe fn draw_chevron_right(
    rt: &ID2D1HwndRenderTarget,
    cx: f32,
    cy: f32,
    brush: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    rt.DrawLine(D2D_POINT_2F { x: cx - 2.2, y: cy - 4.0 }, D2D_POINT_2F { x: cx + 2.2, y: cy }, brush, 1.5, stroke);
    rt.DrawLine(D2D_POINT_2F { x: cx + 2.2, y: cy }, D2D_POINT_2F { x: cx - 2.2, y: cy + 4.0 }, brush, 1.5, stroke);
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_unified_widget_row(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    card: &DesktopWidgetConfig,
    cx: f32,
    y: f32,
    cr: f32,
    z: WidgetRowZones,
    is_fixed: bool,
    row_hovered: bool,
    del_hovered: bool,
    draw_top_divider: bool,
    hover_fill: [f32; 4],
    pal: &ThemePalette,
    b_ink1: &ID2D1SolidColorBrush,
    b_ink3: &ID2D1SolidColorBrush,
    b_hair: &ID2D1SolidColorBrush,
    b_sel: &ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    if row_hovered {
        if let Some(b_hov) = mk_brush(rt, hover_fill) {
            rt.FillRectangle(
                &D2D_RECT_F { left: cx + 1.0, top: y + 1.0, right: cr - 1.0, bottom: y + CUSTOM_ROW_H - 1.0 },
                &b_hov,
            );
        }
    }
    if draw_top_divider {
        rt.DrawLine(
            D2D_POINT_2F { x: cx + 12.0, y },
            D2D_POINT_2F { x: cr - 12.0, y },
            b_hair,
            1.0,
            None,
        );
    }

    // Left: 28x28 real card color-swatch thumbnail
    draw_mini_card_swatch(rt, cx + 12.0, y + (CUSTOM_ROW_H - 28.0) * 0.5, card);

    // Middle: Title (+ inline muted "内置" pill for built-in network card) + 1-line summary
    let title = if card.title.trim().is_empty() {
        card.kind.default_title().to_string()
    } else {
        card.title.trim().to_string()
    };
    let text_l = cx + 52.0;
    let text_r = z.del_l - 8.0;
    draw_str(
        rt,
        &d2d.font_bold,
        &title,
        D2D_RECT_F { left: text_l, top: y + 7.0, right: if is_fixed { text_r - 36.0 } else { text_r }, bottom: y + 25.0 },
        if card.visible { b_ink1 } else { b_ink3 },
    );
    if is_fixed {
        let title_w = d2d
            .typo
            .measure_text_width(&d2d.font_bold, &title, (text_r - text_l - 42.0).max(20.0))
            .ceil();
        let pill_l = (text_l + title_w + 8.0).min(text_r - 32.0);
        let pill_r = D2D_RECT_F { left: pill_l, top: y + 8.5, right: pill_l + 30.0, bottom: y + 23.5 };
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT { rect: pill_r, radiusX: 4.0, radiusY: 4.0 },
            b_sel,
        );
        draw_str(rt, &d2d.font_seg_center, "内置", pill_r, b_ink3);
    }
    let meta = widget_list_meta(card);
    draw_str(
        rt,
        &d2d.font_small,
        &meta,
        D2D_RECT_F { left: text_l, top: y + 26.0, right: text_r, bottom: y + 43.0 },
        b_ink3,
    );

    // Right: Hover-revealed Trash icon (user cards only) + Compact Toggle Switch + Chevron
    if !is_fixed && row_hovered {
        let del_box = D2D_RECT_F {
            left: z.del_l + 1.0,
            top: y + (CUSTOM_ROW_H - 26.0) * 0.5,
            right: z.del_r - 1.0,
            bottom: y + (CUSTOM_ROW_H + 26.0) * 0.5,
        };
        if del_hovered {
            if let Some(b_db) = mk_brush(rt, [pal.status_danger[0], pal.status_danger[1], pal.status_danger[2], 0.14]) {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT { rect: del_box, radiusX: 6.0, radiusY: 6.0 },
                    &b_db,
                );
            }
        }
        let b_trash = if del_hovered {
            mk_brush(rt, pal.status_danger)
        } else {
            None
        };
        icons::draw_kubai_icon(
            rt,
            KubaiIcon::Trash,
            (del_box.left + del_box.right) * 0.5 - 6.5,
            (del_box.top + del_box.bottom) * 0.5 - 6.5,
            13.0,
            b_trash.as_ref().unwrap_or(b_ink3),
            stroke,
            false,
        );
    }

    draw_compact_switch(rt, z.vis_l + 2.0, y + (CUSTOM_ROW_H - 18.0) * 0.5, card.visible, pal);
    draw_chevron_right(rt, z.chev_l + 9.0, y + CUSTOM_ROW_H * 0.5, b_ink3, stroke);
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
        WidgetKind::Calendar => {
            format!("本地时间轴日历 · 日标记 · {layer}{through}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_sidebar_hits_all_tabs_without_overlap() {
        let (headers, items) = sidebar_layout();
        assert_eq!(headers.len(), 3);
        assert_eq!(items.len(), ALL_TABS_ORDERED.len());
        for pair in items.windows(2) {
            assert!(pair[1].1.top > pair[0].1.bottom, "sidebar items must not overlap");
        }
        for (tab, rect) in items {
            let mid_y = (rect.top + rect.bottom) * 0.5;
            assert_eq!(nav_tab_at(CLIENT_W_DIP as f32, 80.0, mid_y), Some(tab));
            assert!(rect.bottom < CLIENT_H_DIP as f32 - 48.0, "sidebar fits above version footer");
        }
    }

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
        for field in [HotkeyField::Open, HotkeyField::Pause, HotkeyField::FileSearch, HotkeyField::QuickNote] {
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
        let cx = SIDEBAR_W + 24.0;
        let fy = FIXED_ROW_Y + CUSTOM_ROW_H * 0.5;
        let z = widget_row_zones(cr);
        assert_eq!(classify_widget_list_click(cx, cr, 600.0, fy, (z.vis_l + z.vis_r) * 0.5, 3, 0), WidgetListClick::ToggleFixedVisible);
        assert_eq!(classify_widget_list_click(cx, cr, 600.0, fy, cx + 60.0, 3, 0), WidgetListClick::OpenFixedDetail);
        assert_eq!(classify_widget_list_click(cx, cr, 600.0, fy, (z.del_l + z.del_r) * 0.5, 3, 0), WidgetListClick::OpenFixedDetail);
        assert_eq!(classify_widget_list_hover(cx, cr, 600.0, fy, cx + 60.0, 3, 0), Some(WidgetListHover::FixedRow));
    }

    #[test]
    fn text_card_rows_and_add_button_dispatch_correctly() {
        let cr = CLIENT_W_DIP as f32 - 28.0;
        let cx = SIDEBAR_W + 24.0;
        let z = widget_row_zones(cr);
        let cy = CUSTOM_LIST_Y + CUSTOM_ROW_H * 0.5;
        assert_eq!(classify_widget_list_click(cx, cr, 600.0, cy, (z.del_l + z.del_r) * 0.5, 3, 0), WidgetListClick::DeleteCard(0));
        assert_eq!(classify_widget_list_click(cx, cr, 600.0, cy, cx + 60.0, 3, 0), WidgetListClick::OpenCardDetail(0));
        assert_eq!(classify_widget_list_click(cx, cr, 600.0, cy, (z.vis_l + z.vis_r) * 0.5, 3, 0), WidgetListClick::ToggleCardVisible(0));
        assert_eq!(classify_widget_list_hover(cx, cr, 600.0, cy, (z.del_l + z.del_r) * 0.5, 3, 0), Some(WidgetListHover::UserRowDelete(0)));
        assert_eq!(classify_widget_list_hover(cx, cr, 600.0, cy, cx + 60.0, 3, 0), Some(WidgetListHover::UserRow(0)));
        for (kind, rect) in quick_add_card_rects(cx, cr) {
            let mid_x = (rect.left + rect.right) * 0.5;
            let mid_y = (rect.top + rect.bottom) * 0.5;
            assert_eq!(classify_widget_list_click(cx, cr, 600.0, mid_y, mid_x, 0, 0), WidgetListClick::AddCard(kind));
            assert_eq!(classify_widget_list_hover(cx, cr, 600.0, mid_y, mid_x, 0, 0), Some(WidgetListHover::QuickAdd(kind)));
        }
        let sw = widget_global_switch_rect(cr);
        assert_eq!(
            classify_widget_list_click(cx, cr, 600.0, (sw.top + sw.bottom) * 0.5, (sw.left + sw.right) * 0.5, 0, 0),
            WidgetListClick::ToggleGlobal
        );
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

    #[test]
    fn storage_clear_card_geometry_fits_default_window_without_overlap() {
        let layout = compute_settings_layout(CLIENT_W_DIP as f32);
        let cx = layout.cx;
        let cr = layout.cr;
        let win_h = CLIENT_H_DIP as f32;

        // Top 4 compact storage rows end cleanly above CLEAR_CARD_TOP
        assert!(STORAGE_ROW_TOP + STORAGE_ROW_H * 4.0 < CLEAR_CARD_TOP);
        // Card bottom fits comfortably inside default client height without needing scroll
        assert!(CLEAR_CARD_BOTTOM < win_h - 12.0);

        // Time cells are strictly ordered and non-overlapping
        let time_cells = clear_time_cell_rects(cx, cr);
        for pair in time_cells.windows(2) {
            assert!(pair[0].1.right <= pair[1].1.left + 0.01);
        }
        assert!(time_cells[5].1.right <= clear_ctrl_right(cr));

        // Type cells are strictly ordered and non-overlapping
        let type_cells = clear_type_cell_rects(cx, cr);
        for pair in type_cells.windows(2) {
            assert!(pair[0].1.right <= pair[1].1.left + 0.01);
        }

        // Source dropdown menu flips cleanly within window bounds
        let mr = clear_source_menu_rect(cx, cr, win_h, 8);
        assert!(mr.top >= 16.0);
        assert!(mr.bottom <= win_h - 10.0);
        assert_eq!(
            clear_source_menu_row_at(cx, cr, win_h, 8, 2, (mr.left + mr.right) * 0.5, mr.top + 8.0),
            Some(2)
        );
    }

    #[test]
    fn responsive_viewport_breakpoints_and_scroll_bounds() {
        let wide = compute_settings_layout(760.0);
        assert_eq!(wide.viewport, SettingsViewport::Wide);
        assert_eq!(wide.nav_w, SIDEBAR_W);
        assert_eq!(wide.top_bar_h, 0.0);
        assert!(wide.cr > wide.cx + 400.0);

        let compact = compute_settings_layout(560.0);
        assert_eq!(compact.viewport, SettingsViewport::Compact);
        assert_eq!(compact.nav_w, COMPACT_RAIL_W);
        assert_eq!(compact.top_bar_h, 0.0);
        assert!(compact.cr > compact.cx + 380.0);

        let narrow = compute_settings_layout(380.0);
        assert_eq!(narrow.viewport, SettingsViewport::Narrow);
        assert_eq!(narrow.nav_w, 0.0);
        assert_eq!(narrow.top_bar_h, NARROW_TOP_BAR_H);
        assert!(narrow.cr > narrow.cx + 300.0);
        let tabs = narrow_top_bar_items(380.0);
        assert_eq!(tabs.len(), ALL_TABS_ORDERED.len());
        for pair in tabs.windows(2) {
            assert!(pair[0].1.right <= pair[1].1.left + 0.01);
        }
        assert!(max_scroll_for_tab(SettingsTab::Storage, 420.0, narrow.top_bar_h) > 100.0);
        assert_eq!(max_scroll_for_tab(SettingsTab::Privacy, 640.0, wide.top_bar_h), 0.0);
    }

    #[test]
    fn edge_bar_sliders_swatches_and_dynamic_row_offsets_align() {
        let cr = CLIENT_W_DIP as f32 - 28.0;
        let w_tr = edge_bar_slider_track_rect(cr, EDGE_BAR_WIDTH_ROW_Y);
        assert_eq!(edge_bar_width_from_x(cr, w_tr.left - 30.0), EDGE_BAR_MIN_WIDTH);
        assert_eq!(edge_bar_width_from_x(cr, w_tr.left), EDGE_BAR_MIN_WIDTH);
        assert_eq!(edge_bar_width_from_x(cr, w_tr.right), EDGE_BAR_MAX_WIDTH);
        assert_eq!(edge_bar_width_from_x(cr, w_tr.right + 30.0), EDGE_BAR_MAX_WIDTH);

        let h_tr = edge_bar_slider_track_rect(cr, EDGE_BAR_HEIGHT_ROW_Y);
        assert_eq!(edge_bar_height_from_x(cr, h_tr.left - 20.0), EDGE_BAR_MIN_HEIGHT);
        assert_eq!(edge_bar_height_from_x(cr, h_tr.right), EDGE_BAR_MAX_HEIGHT);

        let custom_btn = edge_bar_custom_color_btn_rect(cr);
        for (i, &(hex, _)) in EDGE_BAR_COLOR_PRESETS.iter().enumerate() {
            let (sx, sy) = edge_bar_swatch_center(cr, i);
            assert_eq!(edge_bar_preset_at(cr, sx, sy), Some(hex));
            assert!(
                sx + 13.5 < custom_btn.left,
                "preset swatch {i} must not overlap custom button"
            );
        }

        let mut app_cfg = AppConfig::default();
        app_cfg.trigger.show_icon = false;
        app_cfg.trigger.show_edge_bar = true;
        assert!(edge_bar_style_visible(&app_cfg.trigger));
        assert_eq!(
            trigger_row_y(&app_cfg.trigger, 2),
            TRIGGER_ROWS_START_Y + 5.0 * TRIGGER_ROW_H
        );
        assert_eq!(
            trigger_row_at_y(&app_cfg.trigger, TRIGGER_ROWS_START_Y + 5.0 * TRIGGER_ROW_H + 12.0),
            Some(2)
        );
        assert!(tab_content_height_for(SettingsTab::Trigger, &app_cfg) > tab_content_height(SettingsTab::Trigger));
    }
}
