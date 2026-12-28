use crate::kubai_icons::KubaiIcon;
use crate::platform_win::dwm::{apply_window_material, is_system_dark_mode};
use crate::platform_win::desktop_widget_editor::{
    open_editor as open_widget_editor, take_result as take_widget_editor_result,
    WM_WIDGET_EDITOR_DONE,
};
use crate::platform_win::hotkey::HotkeyRegistrationStatus;
use crate::platform_win::icons;
use crate::platform_win::typography::TypographyContext;
use crate::ui_model::{format_bytes, ThemePalette};
use clipisland_core::config::{AppConfig, LayoutMode, ThemeMode, TriggerConfig};
use clipisland_core::model::PerfSnapshot;
use clipisland_core::updater::{UpdateState, CURRENT_VERSION};
use clipisland_core::widgets::{
    default_new_widget_position, DesktopWidgetConfig, WidgetLayer, MAX_DESKTOP_WIDGETS,
};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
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
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos, LoadCursorW,
    LoadIconW, PostMessageW, RegisterClassW, SendMessageW, SetForegroundWindow, SetWindowPos,
    ShowWindow, CS_HREDRAW, CS_VREDRAW, ICON_BIG, ICON_SMALL, IDC_ARROW, SWP_NOACTIVATE,
    SWP_NOZORDER, SW_SHOW, WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_DESTROY, WM_DPICHANGED,
    WM_LBUTTONDOWN, WM_PAINT, WM_SETICON, WM_SIZE, WNDCLASSW, WS_CAPTION, WS_OVERLAPPED,
    WS_SYSMENU,
};

pub const WM_SETTINGS_APPLIED: u32 = WM_APP + 30;
pub const WM_SETTINGS_ACTION_REBUILD_FTS: u32 = WM_APP + 31;
pub const WM_SETTINGS_ACTION_CLEAR_THUMBS: u32 = WM_APP + 32;
pub const WM_SETTINGS_ACTION_EXPORT_CSV: u32 = WM_APP + 33;
pub const WM_SETTINGS_ACTION_CHECK_UPDATE: u32 = WM_APP + 34;
pub const WM_SETTINGS_ACTION_APPLY_UPDATE: u32 = WM_APP + 35;
pub const WM_SETTINGS_ACTION_OPEN_RELEASES: u32 = WM_APP + 36;
pub const WM_SETTINGS_ACTION_OPEN_TRIGGER_OVERLAY: u32 = WM_APP + 37;

/// Logical DIP client dimensions (automatically scaled by Per-Monitor V2 DPI so zero clipping!).
const CLIENT_W_DIP: i32 = 700;
const CLIENT_H_DIP: i32 = 460;
const SIDEBAR_W: f32 = 166.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Trigger,
    Shortcuts,
    Appearance,
    DesktopWidgets,
    Storage,
    Privacy,
    Perf,
    About,
}

impl SettingsTab {
    const ALL: [SettingsTab; 8] = [
        SettingsTab::Trigger,
        SettingsTab::Shortcuts,
        SettingsTab::Appearance,
        SettingsTab::DesktopWidgets,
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
            SettingsTab::DesktopWidgets => "桌面页签",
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
            SettingsTab::DesktopWidgets => KubaiIcon::ListChecks,
            SettingsTab::Storage => KubaiIcon::HardDrive,
            SettingsTab::Privacy => KubaiIcon::ShieldCheck,
            SettingsTab::Perf => KubaiIcon::Activity,
            SettingsTab::About => KubaiIcon::CloudDownload,
        }
    }
}

const CHOICES_WIDTH: f32 = 312.0;
/// Desktop-widget list layout inside the settings page (logical DIPs).
const WIDGET_LIST_Y: f32 = 204.0;
const WIDGET_ROW_H: f32 = 46.0;
const WIDGET_ROWS_PER_PAGE: usize = 5;
const WIDGET_BTN_W: f32 = 58.0;
const WIDGET_BTN_GAP: f32 = 8.0;

const OPEN_HOTKEY_CHOICES: [(&str, &str); 4] = [
    ("Alt+V", "Alt+V"),
    ("Ctrl+Alt+V", "Ctrl+Alt+V"),
    ("Ctrl+Shift+V", "Ctrl+Shift+V"),
    ("Win+Shift+V", "Win+Shift+V"),
];

const PAUSE_HOTKEY_CHOICES: [(&str, &str); 3] = [
    ("Ctrl+Shift+Alt+V", "Ctrl+Shift+Alt+V"),
    ("Ctrl+Alt+P", "Ctrl+Alt+P"),
    ("禁用", "Off"),
];

const TRIGGER_PREVIEW_TOP: f32 = 58.0;
const TRIGGER_PREVIEW_H: f32 = 96.0;
const TRIGGER_ROWS_START_Y: f32 = 162.0;
const TRIGGER_ROW_H: f32 = 54.0;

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

// Drawing and hit testing share the same choices, bounds and enablement.
const TRIGGER_ROWS: [TriggerRow; 5] = [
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
];

fn trigger_preview_screen_rect(cx: f32, cr: f32) -> D2D_RECT_F {
    let total_w = (cr - cx).max(360.0);
    let screen_w = (total_w - 178.0).clamp(190.0, 304.0);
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
        || !(10.0..44.0).contains(&dy)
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
    config: AppConfig,
    save_failed: bool,
    hotkey_status: HotkeyRegistrationStatus,
    update_state: UpdateState,
    perf: PerfSnapshot,
    d2d: Option<SettingsD2d>,
}

thread_local! {
    static SETTINGS_WIN: RefCell<Option<SettingsState>> = const { RefCell::new(None) };
    static LAST_UPDATED_CONFIG: RefCell<Option<AppConfig>> = const { RefCell::new(None) };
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
        None,
    );
}

/// Opens settings on the "桌面页签" tab, optionally launching the editor for one widget.
pub fn open_desktop_widgets_settings(
    owner_hwnd: HWND,
    config: AppConfig,
    perf: PerfSnapshot,
    hotkey_status: HotkeyRegistrationStatus,
    update_state: UpdateState,
    start_editor: Option<Option<usize>>,
) {
    open_settings_internal(
        owner_hwnd,
        config,
        perf,
        hotkey_status,
        update_state,
        SettingsTab::DesktopWidgets,
        start_editor,
    );
}

fn open_settings_internal(
    owner_hwnd: HWND,
    config: AppConfig,
    perf: PerfSnapshot,
    hotkey_status: HotkeyRegistrationStatus,
    update_state: UpdateState,
    initial_tab: SettingsTab,
    start_editor: Option<Option<usize>>,
) {
    let existing = SETTINGS_WIN.with(|slot| slot.borrow().as_ref().map(|s| s.hwnd));
    if let Some(hwnd) = existing {
        SETTINGS_WIN.with(|slot| {
            if let Some(ref mut st) = *slot.borrow_mut() {
                st.tab = initial_tab;
                st.config = config;
                st.perf = perf;
                st.hotkey_status = hotkey_status;
                st.update_state = update_state;
            }
        });
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
        }
        match start_editor {
            Some(None) => open_new_widget_editor_for(hwnd),
            Some(Some(idx)) => open_widget_editor_for(hwnd, idx),
            None => {}
        }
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

        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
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
                config,
                save_failed: false,
                hotkey_status,
                update_state,
                perf,
                d2d,
            });
        });

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(hwnd, None, false);
        match start_editor {
            Some(None) => open_new_widget_editor_for(hwnd),
            Some(Some(idx)) => open_widget_editor_for(hwnd, idx),
            None => {}
        }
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

/// Opens the native widget editor owned by the settings window.
pub fn open_widget_editor_for(settings_hwnd: HWND, index: usize) {
    let target = SETTINGS_WIN.with(|slot| {
        slot.borrow().as_ref().and_then(|st| {
            st.config
                .desktop_widgets
                .widgets
                .get(index)
                .map(|w| (index, w.clone()))
        })
    });
    if let Some((idx, cfg)) = target {
        open_widget_editor(settings_hwnd, Some(idx), cfg);
    }
}

/// Opens the editor for a brand-new text widget owned by the settings window.
pub fn open_new_widget_editor_for(settings_hwnd: HWND) {
    let count = SETTINGS_WIN.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|st| st.config.desktop_widgets.widgets.len())
            .unwrap_or(0)
    });
    if count < MAX_DESKTOP_WIDGETS {
        open_widget_editor(settings_hwnd, None, DesktopWidgetConfig::default());
    }
}

pub fn close_settings_window() {
    let existing = SETTINGS_WIN.with(|slot| slot.borrow().as_ref().map(|s| s.hwnd));
    if let Some(hwnd) = existing {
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

        let font_bold = typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.0)?;
        let _ = font_bold.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = font_bold.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);

        let font_val_right = typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 12.5)?;
        let _ = font_val_right.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = font_val_right.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);

        let font_seg_center = typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 12.0)?;
        let _ = font_seg_center.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = font_seg_center.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = font_seg_center.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

        let font_title = typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 16.0)?;

        let font_small = typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 12.0)?;
        let _ = font_small.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);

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
        WM_SIZE => {
            let w = (lparam.0 & 0xFFFF) as u32;
            let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
            if w > 0 && h > 0 {
                SETTINGS_WIN.with(|slot| {
                    if let Some(ref st) = *slot.borrow() {
                        if let Some(ref d2d) = st.d2d {
                            let _ = d2d.rt.Resize(&D2D_SIZE_U { width: w, height: h });
                        }
                    }
                });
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
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let dpi = GetDpiForWindow(hwnd);
            let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
            let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
            let mut pending_editor: Option<Option<(usize, DesktopWidgetConfig)>> = None;

            SETTINGS_WIN.with(|slot| {
                if let Some(ref mut st) = *slot.borrow_mut() {
                    // Sidebar tab click + bottom version badge click
                    if x < SIDEBAR_W {
                        let win_h = st
                            .d2d
                            .as_ref()
                            .map(|d| d.rt.GetSize().height)
                            .unwrap_or(CLIENT_H_DIP as f32);
                        if y >= win_h - 42.0 {
                            st.tab = SettingsTab::About;
                            let _ = InvalidateRect(hwnd, None, false);
                            return;
                        }
                        let idx = ((y - 46.0) / 36.0).floor() as isize;
                        if idx >= 0 && (idx as usize) < SettingsTab::ALL.len() {
                            st.tab = SettingsTab::ALL[idx as usize];
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return;
                    }

                    let client_w = st
                        .d2d
                        .as_ref()
                        .map(|d| d.rt.GetSize().width)
                        .unwrap_or(CLIENT_W_DIP as f32);
                    let cx = SIDEBAR_W + 24.0;
                    let cr = client_w - 28.0;

                    // Content rows start at y = 62, each row height = 56px
                    let row = ((y - 62.0) / 56.0).floor() as isize;
                    let mut changed = false;

                    match st.tab {
                        SettingsTab::Trigger => {
                            let screen = trigger_preview_screen_rect(cx, cr);
                            let btn = trigger_overlay_btn_rect(cx, cr);
                            if (btn.left..=btn.right).contains(&x)
                                && (btn.top..=btn.bottom).contains(&y)
                            {
                                let _ = PostMessageW(
                                    st.owner_hwnd,
                                    WM_SETTINGS_ACTION_OPEN_TRIGGER_OVERLAY,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            } else if (screen.left..=screen.right).contains(&x)
                                && (screen.top..=screen.bottom).contains(&y)
                            {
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
                            0 => {
                                let left = cr - CHOICES_WIDTH;
                                if x >= left && x <= cr {
                                    let cell_w = CHOICES_WIDTH / OPEN_HOTKEY_CHOICES.len() as f32;
                                    let idx = ((x - left) / cell_w).floor() as usize;
                                    if let Some((_, spec)) = OPEN_HOTKEY_CHOICES.get(idx) {
                                        st.config.hotkey.open = (*spec).to_string();
                                        changed = true;
                                    }
                                }
                            }
                            1 => {
                                let left = cr - CHOICES_WIDTH;
                                if x >= left && x <= cr {
                                    let cell_w = CHOICES_WIDTH / PAUSE_HOTKEY_CHOICES.len() as f32;
                                    let idx = ((x - left) / cell_w).floor() as usize;
                                    if let Some((_, spec)) = PAUSE_HOTKEY_CHOICES.get(idx) {
                                        st.config.hotkey.pause = (*spec).to_string();
                                        changed = true;
                                    }
                                }
                            }
                            2 => {
                                st.config.hotkey.auto_paste = !st.config.hotkey.auto_paste;
                                changed = true;
                            }
                            3 => {
                                st.config.performance.ocr_enabled =
                                    !st.config.performance.ocr_enabled;
                                changed = true;
                            }
                            _ => {}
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
                                st.config.appearance.theme = match st.config.appearance.theme {
                                    ThemeMode::System => ThemeMode::Dark,
                                    ThemeMode::Dark => ThemeMode::Light,
                                    ThemeMode::Light => ThemeMode::System,
                                };
                                apply_window_material(hwnd, resolve_dark(&st.config), false);
                                changed = true;
                            }
                            2 => {
                                st.config.performance.low_power = !st.config.performance.low_power;
                                changed = true;
                            }
                            3 => {
                                st.config.autostart = !st.config.autostart;
                                changed = true;
                            }
                            _ => {}
                        },
                        SettingsTab::DesktopWidgets => {
                            if (62.0..118.0).contains(&y) {
                                st.config.desktop_widgets.enabled =
                                    !st.config.desktop_widgets.enabled;
                                changed = true;
                            } else if (118.0..174.0).contains(&y) {
                                pending_editor = Some(None);
                            } else if y >= WIDGET_LIST_Y
                                && y < WIDGET_LIST_Y + WIDGET_ROW_H * WIDGET_ROWS_PER_PAGE as f32
                            {
                                let row = ((y - WIDGET_LIST_Y) / WIDGET_ROW_H).floor() as usize;
                                let widgets_len = st.config.desktop_widgets.widgets.len();
                                let pages = widgets_len.div_ceil(WIDGET_ROWS_PER_PAGE).max(1);
                                let page = st.widget_page.min(pages - 1);
                                let idx = page * WIDGET_ROWS_PER_PAGE + row;
                                if idx < widgets_len {
                                    let del_left = cr - WIDGET_BTN_W;
                                    let edit_left = del_left - WIDGET_BTN_GAP - WIDGET_BTN_W;
                                    if x >= del_left && x <= cr {
                                        st.config.desktop_widgets.widgets.remove(idx);
                                        let new_len = st.config.desktop_widgets.widgets.len();
                                        let new_pages =
                                            new_len.div_ceil(WIDGET_ROWS_PER_PAGE).max(1);
                                        st.widget_page = st.widget_page.min(new_pages - 1);
                                        changed = true;
                                    } else if x >= SIDEBAR_W + 24.0 && x < edit_left + WIDGET_BTN_W {
                                        pending_editor = Some(Some((
                                            idx,
                                            st.config.desktop_widgets.widgets[idx].clone(),
                                        )));
                                    }
                                }
                            } else if (436.0..458.0).contains(&y) {
                                let len = st.config.desktop_widgets.widgets.len();
                                let pages = len.div_ceil(WIDGET_ROWS_PER_PAGE).max(1);
                                if pages > 1 && x >= cr - 210.0 && x <= cr {
                                    st.widget_page = (st.widget_page + 1) % pages;
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                        }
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
            if let Some(target) = pending_editor {
                match target {
                    Some((idx, cfg)) => open_widget_editor(hwnd, Some(idx), cfg),
                    None => {
                        let count = SETTINGS_WIN.with(|slot| {
                            slot.borrow()
                                .as_ref()
                                .map(|st| st.config.desktop_widgets.widgets.len())
                                .unwrap_or(0)
                        });
                        if count < MAX_DESKTOP_WIDGETS {
                            open_widget_editor(hwnd, None, DesktopWidgetConfig::default());
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_WIDGET_EDITOR_DONE => {
            if let Some((index, mut cfg)) = take_widget_editor_result() {
                SETTINGS_WIN.with(|slot| {
                    if let Some(st) = slot.borrow_mut().as_mut() {
                        let n = st.config.desktop_widgets.widgets.len();
                        match index {
                            Some(i) if i < n => {
                                st.config.desktop_widgets.widgets[i] = cfg;
                            }
                            _ => {
                                if n < MAX_DESKTOP_WIDGETS {
                                    let (dx, dy) = default_new_widget_position(n);
                                    cfg.x = dx;
                                    cfg.y = dy;
                                    st.config.desktop_widgets.widgets.push(cfg);
                                    st.config.desktop_widgets.enabled = true;
                                    let pages = st.config.desktop_widgets.widgets.len()
                                        .div_ceil(WIDGET_ROWS_PER_PAGE)
                                        .max(1);
                                    st.widget_page = pages - 1;
                                }
                            }
                        }
                        push_config_update(st);
                        unsafe {
                            let _ = InvalidateRect(st.hwnd, None, false);
                        }
                    }
                });
            }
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
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            SETTINGS_WIN.with(|slot| {
                if let Some(st) = slot.borrow_mut().take() {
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
            let ty = 46.0 + i as f32 * 36.0;
            let active = *tab == st.tab;
            if active {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 10.0,
                        top: ty,
                        right: SIDEBAR_W - 10.0,
                        bottom: ty + 30.0,
                    },
                    radiusX: 8.0,
                    radiusY: 8.0,
                };
                rt.FillRoundedRectangle(&rr, &b_sel);
            }
            icons::draw_kubai_icon(
                rt,
                tab.icon(),
                19.0,
                ty + 7.5,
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
                    top: ty + 6.0,
                    right: SIDEBAR_W - 18.0,
                    bottom: ty + 28.0,
                },
                if active { &b_ink1 } else { &b_ink2 },
            );
            if *tab == SettingsTab::About && st.update_state.has_available_update() {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: SIDEBAR_W - 22.0,
                            y: ty + 15.0,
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
            radiusX: 8.0,
            radiusY: 8.0,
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
                    radiusX: 12.0,
                    radiusY: 12.0,
                };
                rt.FillRoundedRectangle(&hero_rr, &b_sel);
                rt.DrawRoundedRectangle(&hero_rr, &b_hair, 1.0, None);

                // Left: Interactive Mini Desktop Monitor Preview (click anywhere to position anchor)
                let screen = trigger_preview_screen_rect(cx, cr);
                let screen_w = screen.right - screen.left;
                let screen_rr = D2D1_ROUNDED_RECT {
                    rect: screen,
                    radiusX: 8.0,
                    radiusY: 8.0,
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
                    radiusX: 8.0,
                    radiusY: 8.0,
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

                // 5 Compact Trigger Controls below preview card
                for (index, option) in TRIGGER_ROWS.iter().enumerate() {
                    let y = TRIGGER_ROWS_START_Y + index as f32 * TRIGGER_ROW_H;
                    let enabled = option.enabled(cfg);
                    let left = cr - CHOICES_WIDTH;
                    let ink = if enabled { &b_ink1 } else { &b_ink3 };
                    draw_str(
                        rt,
                        &d2d.font_bold,
                        (option.title)(cfg),
                        D2D_RECT_F { left: cx, top: y + 6.0, right: left - 6.0, bottom: y + 25.0 },
                        ink,
                    );
                    let note = if enabled {
                        (option.note)(cfg)
                    } else if cfg.enabled {
                        "仅悬停图标时不生效"
                    } else {
                        "悬停模式下可用"
                    };
                    draw_str(
                        rt,
                        &d2d.font_small,
                        note,
                        D2D_RECT_F { left: cx, top: y + 27.0, right: left - 6.0, bottom: y + 46.0 },
                        &b_ink3,
                    );
                    let width = option.cell_width(cfg);
                    let track = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F { left, top: y + 10.0, right: cr, bottom: y + 44.0 },
                        radiusX: 8.0,
                        radiusY: 8.0,
                    };
                    rt.FillRoundedRectangle(&track, &b_sel);
                    for (i, (label, value)) in option.options(cfg).iter().enumerate() {
                        let start = left + i as f32 * width;
                        let rect = D2D_RECT_F {
                            left: start + 2.0,
                            top: y + 12.0,
                            right: start + width - 2.0,
                            bottom: y + 42.0,
                        };
                        let selected = enabled && *value == (option.value)(cfg);
                        if selected {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT { rect, radiusX: 6.0, radiusY: 6.0 },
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
                let open_note = if st.hotkey_status.open_registered {
                    "已生效 · 推荐 Alt+V 避免占用纯文本粘贴"
                } else {
                    "当前组合已被其他软件占用，请点击切换"
                };
                draw_choice_row(
                    rt, d2d, cx, cr, 62.0,
                    "呼出灵动岛",
                    open_note,
                    &OPEN_HOTKEY_CHOICES,
                    &st.config.hotkey.open,
                    &b_ink1, &b_ink2, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );

                let pause_note = if st.hotkey_status.pause_registered {
                    "已生效 · 一键暂停或恢复剪贴板记录"
                } else {
                    "当前组合已被占用，请点击切换或禁用"
                };
                draw_choice_row(
                    rt, d2d, cx, cr, 118.0,
                    "暂停 / 恢复记录",
                    pause_note,
                    &PAUSE_HOTKEY_CHOICES,
                    &st.config.hotkey.pause,
                    &b_ink1, &b_ink2, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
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
                let theme_str = match st.config.appearance.theme {
                    ThemeMode::System => "跟随系统",
                    ThemeMode::Dark => "黑曜石深色",
                    ThemeMode::Light => "浅色",
                };
                draw_value_row(
                    rt, d2d, cx, cr, 118.0,
                    "界面主题",
                    "支持黑曜石深色、浅色与跟随 Windows 系统（点击切换）",
                    theme_str,
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 174.0,
                    "低功耗模式",
                    "关闭柔和阴影与过渡动画，进一步降低资源占用",
                    st.config.performance.low_power,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 230.0,
                    "开机自动启动",
                    "注册到当前用户 Run 项（默认关闭）",
                    st.config.autostart,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
            }
            SettingsTab::DesktopWidgets => {
                let widgets = &st.config.desktop_widgets.widgets;
                draw_switch_row(
                    rt, d2d, cx, cr, 62.0,
                    "启用桌面页签",
                    "在桌面显示自定义文本卡片；每张可独立配置位置、颜色、透明度与层级",
                    st.config.desktop_widgets.enabled,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 118.0,
                    "新增自定义文本页签",
                    "创建一张新的文本卡片并打开编辑窗口",
                    "＋ 添加",
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
                draw_str(
                    rt,
                    &d2d.font_small,
                    &format!("已添加的页签（{} / {}）", widgets.len(), MAX_DESKTOP_WIDGETS),
                    D2D_RECT_F { left: cx, top: 180.0, right: cr, bottom: 200.0 },
                    &b_ink3,
                );
                if widgets.is_empty() {
                    draw_str(
                        rt,
                        &d2d.font_small,
                        "还没有页签。点击上方「＋ 添加」创建第一张自定义文本卡片。",
                        D2D_RECT_F { left: cx, top: 220.0, right: cr, bottom: 244.0 },
                        &b_ink3,
                    );
                } else {
                    let pages = widgets.len().div_ceil(WIDGET_ROWS_PER_PAGE).max(1);
                    let page = st.widget_page.min(pages - 1);
                    let b_row = mk_brush(
                        rt,
                        if resolve_dark(&st.config) {
                            [1.0, 1.0, 1.0, 0.055]
                        } else {
                            [0.0, 0.0, 0.0, 0.045]
                        },
                    );
                    let b_danger = mk_brush(rt, pal.status_danger);
                    for i in 0..WIDGET_ROWS_PER_PAGE {
                        let idx = page * WIDGET_ROWS_PER_PAGE + i;
                        let Some(w) = widgets.get(idx) else {
                            break;
                        };
                        let y = WIDGET_LIST_Y + i as f32 * WIDGET_ROW_H;
                        let row_rect = D2D_RECT_F { left: cx, top: y, right: cr, bottom: y + 42.0 };
                        if let Some(ref b) = b_row {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT { rect: row_rect, radiusX: 8.0, radiusY: 8.0 },
                                b,
                            );
                        }
                        let del_left = cr - WIDGET_BTN_W;
                        let edit_left = del_left - WIDGET_BTN_GAP - WIDGET_BTN_W;
                        let title_text = if w.title.trim().is_empty() {
                            "（无标题）".to_string()
                        } else {
                            w.title.trim().to_string()
                        };
                        draw_str(
                            rt,
                            &d2d.font_bold,
                            &format!("#{}  {}", idx + 1, title_text),
                            D2D_RECT_F { left: cx + 12.0, top: y + 5.0, right: edit_left - 8.0, bottom: y + 25.0 },
                            &b_ink1,
                        );
                        let flat_body: String = w
                            .body
                            .chars()
                            .map(|ch| if ch == '\n' || ch == '\r' || ch == '\t' { ' ' } else { ch })
                            .collect::<String>()
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ");
                        let preview: String = flat_body.chars().take(20).collect();
                        let suffix = if flat_body.chars().count() > 20 { "…" } else { "" };
                        let meta = format!(
                            "{}{} · {}×{} · {} · {}",
                            preview,
                            suffix,
                            w.width,
                            w.height,
                            if w.layer == WidgetLayer::TopMost { "置顶" } else { "桌面层" },
                            if w.click_through { "穿透" } else { "可交互" }
                        );
                        draw_str(
                            rt,
                            &d2d.font_small,
                            &meta,
                            D2D_RECT_F { left: cx + 12.0, top: y + 24.0, right: edit_left - 8.0, bottom: y + 40.0 },
                            &b_ink3,
                        );
                        let edit_rect = D2D_RECT_F { left: edit_left, top: y + 8.0, right: edit_left + WIDGET_BTN_W, bottom: y + 34.0 };
                        let del_rect = D2D_RECT_F { left: del_left, top: y + 8.0, right: cr, bottom: y + 34.0 };
                        rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: edit_rect, radiusX: 6.0, radiusY: 6.0 }, &b_sel);
                        rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: del_rect, radiusX: 6.0, radiusY: 6.0 }, &b_sel);
                        draw_str(rt, &d2d.font_seg_center, "编辑", edit_rect, &b_ink1);
                        draw_str(rt, &d2d.font_seg_center, "删除", del_rect, b_danger.as_ref().unwrap_or(&b_ink2));
                    }
                    if pages > 1 {
                        draw_str(
                            rt,
                            &d2d.font_small,
                            &format!("第 {}/{} 页 · 点击翻页", page + 1, pages),
                            D2D_RECT_F { left: cr - 210.0, top: 438.0, right: cr, bottom: 458.0 },
                            &b_ink3,
                        );
                    }
                }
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
                    radiusX: 12.0,
                    radiusY: 12.0,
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
                    radiusX: 8.0,
                    radiusY: 8.0,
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
                    radiusX: 8.0,
                    radiusY: 8.0,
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
                        radiusX: 8.0,
                        radiusY: 8.0,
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

        let _ = rt.EndDraw(None, None);
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_choice_row(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    x: f32,
    r: f32,
    y: f32,
    title: &str,
    desc: &str,
    choices: &[(&str, &str)],
    current: &str,
    b_ink1: &ID2D1SolidColorBrush,
    b_ink2: &ID2D1SolidColorBrush,
    b_ink3: &ID2D1SolidColorBrush,
    b_hair: &ID2D1SolidColorBrush,
    b_track: &ID2D1SolidColorBrush,
    b_accent: &ID2D1SolidColorBrush,
    b_white: &ID2D1SolidColorBrush,
) {
    let left = r - CHOICES_WIDTH;
    draw_str(rt, &d2d.font_bold, title, D2D_RECT_F { left: x, top: y + 6.0, right: left - 8.0, bottom: y + 26.0 }, b_ink1);
    draw_str(rt, &d2d.font_small, desc, D2D_RECT_F { left: x, top: y + 28.0, right: left - 8.0, bottom: y + 48.0 }, b_ink3);

    let track = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left, top: y + 11.0, right: r, bottom: y + 45.0 },
        radiusX: 8.0,
        radiusY: 8.0,
    };
    rt.FillRoundedRectangle(&track, b_track);

    let cell_w = CHOICES_WIDTH / choices.len().max(1) as f32;
    for (i, (label, spec)) in choices.iter().enumerate() {
        let start = left + i as f32 * cell_w;
        let rect = D2D_RECT_F {
            left: start + 2.0,
            top: y + 13.0,
            right: start + cell_w - 2.0,
            bottom: y + 43.0,
        };
        let selected = current.eq_ignore_ascii_case(spec);
        if selected {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect,
                    radiusX: 6.0,
                    radiusY: 6.0,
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
        radiusX: 8.0,
        radiusY: 8.0,
    };
    rt.FillRoundedRectangle(&track, b_track);

    let active_rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: if right_selected { seg_l + 84.0 } else { seg_l + 2.0 },
            top: seg_t + 2.0,
            right: if right_selected { r - 2.0 } else { seg_l + 84.0 },
            bottom: seg_t + seg_h - 2.0,
        },
        radiusX: 6.5,
        radiusY: 6.5,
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
    draw_str(rt, &d2d.font_bold, title, D2D_RECT_F { left: x, top: y + 6.0, right: r - 170.0, bottom: y + 26.0 }, b_ink1);
    draw_str(rt, &d2d.font_small, desc, D2D_RECT_F { left: x, top: y + 28.0, right: r - 170.0, bottom: y + 48.0 }, b_ink3);
    draw_str(rt, &d2d.font_val_right, value, D2D_RECT_F { left: r - 172.0, top: y + 17.0, right: r, bottom: y + 39.0 }, b_val);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_controls_match_their_drawn_bounds_and_ignore_disabled_rows() {
        let mut cfg = TriggerConfig::default();
        let right = CLIENT_W_DIP as f32 - 28.0;
        for (idx, row) in TRIGGER_ROWS.iter().enumerate() {
            let y = TRIGGER_ROWS_START_Y + TRIGGER_ROW_H * idx as f32 + 27.0;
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
                let r1_y = TRIGGER_ROWS_START_Y + TRIGGER_ROW_H + 27.0;
                let r1_x = right - CHOICES_WIDTH * 0.25;
                let bar_off = trigger_choice(&cfg, 1, right, r1_x, r1_y).unwrap();
                assert_eq!(bar_off, 0);
                (TRIGGER_ROWS[1].apply)(&mut cfg, bar_off);
                assert!(!cfg.show_edge_bar);
                // Dwell row (row 2) is disabled when !enabled
                let r2_y = TRIGGER_ROWS_START_Y + TRIGGER_ROW_H * 2.0 + 27.0;
                assert_eq!(trigger_choice(&cfg, 2, right, right - 20.0, r2_y), None);
                // Switch back to ShowHover for remaining row checks
                (row.apply)(&mut cfg, 1);
            }
        }
    }
}
