use crate::i18n::ZH;
use crate::kubai_icons::KubaiIcon;
use crate::platform_win::autostart::set_autostart;
use crate::platform_win::bitmap_cache::{AsyncBitmapDecoder, D2dBitmapLru, WM_PREVIEW_BMP_READY};
use crate::platform_win::clipboard::{
    attach_listener, clear_system_clipboard, detach_listener, write_file_drop, write_image_png,
    write_plain_text, write_rich_text, CaptureWorker, ClipboardFormats, WM_CAPTURE_READY,
};
use crate::platform_win::d2d_kit;
use crate::platform_win::desktop_widgets;
use crate::platform_win::desktop_zones::{self, WM_DESKTOP_ZONES_UPDATED};
use crate::platform_win::dpapi::WindowsDpapiProtector;
use crate::platform_win::drag_drop::{
    materialize_drag_image, open_shell_path, open_url_in_browser, register_file_drop_target,
    reveal_in_explorer, revoke_file_drop_target, start_ole_drag, DragPayload, DropEvent,
};
use crate::platform_win::dwm::{disable_dwm_frame, query_process_metrics};
use crate::platform_win::edge_trigger::{
    clear_fs_pending, detect_fullscreen_and_rdp, monitor_for_point, set_cursor_band_filter,
    take_latest_cursor_xy,
    FullscreenEventHook, MouseEdgeHook, VsyncPacer, WM_ANIM_VSYNC, WM_EDGE_CURSOR,
    WM_FS_STATE_CHANGED,
};
use crate::platform_win::file_search_service::{
    self, FileSearchClient, FileSearchEvent,
};
use crate::platform_win::hotkey::{
    register_configured_hotkeys, unregister_all_hotkeys, HotkeyRegistrationStatus,
    HOTKEY_ID_FILE_SEARCH, HOTKEY_ID_OPEN, HOTKEY_ID_PAUSE,
};
use crate::platform_win::icons::{
    self, create_round_stroke_style, draw_batch, draw_bell, draw_brand_mark, draw_chevron_up,
    draw_close, draw_eye, draw_folder, draw_inbox, draw_item_bare_icon, draw_pause_or_play,
    draw_pin, draw_search, draw_settings, draw_star, draw_trash,
};
use crate::platform_win::layered_surface::{LayeredD2dSurface, ShadowSpec};
use crate::platform_win::messages::{
    WM_FILE_SEARCH_READY, WM_PERF_STATS_READY, WM_POPUP_BLOCKED, WM_POPUP_PICKED,
    WM_SETTINGS_ACTION_FILE_SEARCH, WM_SETTINGS_ACTION_NOTES, WM_SETTINGS_ACTION_PICK_POPUP,
};
use crate::platform_win::net_monitor::{self, NetMonitor, WM_WIDGET_NET_SAMPLE};
use crate::platform_win::notes_view;
use crate::platform_win::notifications::{
    activate_notification_window, inspect_window_origin, install_shell_hook, uninstall_shell_hook,
    NotificationWatcher, NotificationWorkerEvent, HSHELL_FLASH, HSHELL_RUDEAPPACTIVATED,
    HSHELL_WINDOWACTIVATED, WM_NOTIFICATIONS_UPDATED,
};
use crate::platform_win::ocr::{OcrWorker, WM_OCR_READY};
use crate::platform_win::paste::send_direct_paste;
use crate::platform_win::popup_blocker::{self, PopupBlockerWorker};
use crate::platform_win::settings_window::{
    close_settings_window, current_settings_hwnd, open_desktop_widgets_settings,
    open_desktop_zones_settings as open_zones_settings_win, open_notes_settings,
    open_settings_window, open_storage_settings, peek_clear_draft_filter, refresh_settings_config,
    resolve_dark, restore_settings, sync_settings_trigger_config, take_updated_config,
    update_clear_storage_snapshot, update_file_search_status, update_hotkey_status,
    update_notification_seen_apps, update_notification_status, update_perf_snapshot,
    update_updater_state, ClearStorageSnapshot, WM_SETTINGS_ACTION_APPLY_UPDATE,
    WM_SETTINGS_ACTION_CHECK_UPDATE, WM_SETTINGS_ACTION_CLEAR_EXECUTE,
    WM_SETTINGS_ACTION_CLEAR_PREVIEW, WM_SETTINGS_ACTION_CLEAR_THUMBS,
    WM_SETTINGS_ACTION_EXPORT_CSV, WM_SETTINGS_ACTION_OPEN_RELEASES,
    WM_SETTINGS_ACTION_OPEN_TRIGGER_OVERLAY, WM_SETTINGS_ACTION_REBUILD_FTS,
    WM_SETTINGS_ACTION_RESET_ZONES, WM_SETTINGS_ACTION_RESTORE_DESKTOP_ICONS,
    WM_SETTINGS_ACTION_TEST_NOTIFICATION, WM_SETTINGS_APPLIED, WM_SETTINGS_HOTKEY_RECORDING,
    WidgetLaunch,
};
use crate::platform_win::shell_icons::{self, WM_SHELL_ICON_READY};
use crate::platform_win::shortcut;
use crate::platform_win::sticky_editor;
use crate::platform_win::sys_monitor::{self, WM_SYS_SAMPLE};
use crate::platform_win::tray::{
    TrayIcon, MENU_ID_CHECK_UPDATE, MENU_ID_CLEAR, MENU_ID_CREATE_SHORTCUT, MENU_ID_DESKTOP_WIDGETS,
    MENU_ID_DESKTOP_ZONES, MENU_ID_EXPORT_CSV, MENU_ID_EXPORT_IMAGES, MENU_ID_EXPORT_JSON,
    MENU_ID_OPEN, MENU_ID_PAUSE, MENU_ID_QUIT, MENU_ID_RESTORE_DESKTOP_ICONS, MENU_ID_SETTINGS,
    MENU_ID_SHOW_HIDDEN_WIDGETS, MENU_ID_TRIGGER_OVERLAY, WM_TRAY_ICON,
};
use crate::platform_win::trigger_overlay::{
    close_trigger_overlay, open_trigger_overlay, sync_trigger_overlay,
    take_overlay_trigger_config, WM_TRIGGER_OVERLAY_CHANGED, WM_TRIGGER_OVERLAY_CLOSED,
};
use crate::platform_win::typography::{with_wide_scratch, TypographyContext};
use crate::platform_win::updater::{
    apply_staged_update, UpdateEvent, UpdateWorker, WM_UPDATE_EVENT,
};
use crate::platform_win::weather_monitor::{self, WM_WEATHER_UPDATED};
use crate::platform_win::widget_card_view::CalendarCardLive;
use crate::platform_win::widget_detail_view;
use crate::ui_model::{
    format_bytes, format_relative_time, friendly_app_name, lerp,
    local_today_midnight_ms, FilterTab, HoverTarget, IslandUiModel, IslandView, NotifFilter,
    RowAction, ThemePalette, UiRadius,
};
use clipisland_core::calendar::{
    build_month_grid, format_day_key, format_local_hhmm, parse_day_key, today_local_ymd,
    weekday_cn, DayPart, PRESET_DAY_TAGS,
};
use clipisland_core::config::{AppConfig, IslandPillMode};
use clipisland_core::desktop_zones::DesktopZoneConfig;
use clipisland_core::model::{
    ClearFilter, ClearTimePreset, ClearTypeFilter, ClipboardItem, ItemType,
};
use clipisland_core::notes::{self, NoteFilter};
use clipisland_core::notifications::{
    resolve_app_display_name, NotificationFeed, NotificationListenerStatus, NotificationRowRole,
    SystemNotification,
};
use clipisland_core::shelf::FileShelf;
use clipisland_core::smart::{
    can_convert_to_markdown_table, clean_text_whitespace, convert_path_style,
    convert_to_markdown_table, extract_link_domain, extract_merged_sources, extract_ocr_text,
    flatten_png_onto_white_png, format_manifest_summary, has_ocr_text, is_valid_json,
    looks_like_file_path, normalize_fullwidth_and_quotes, parse_color, try_minify_json,
    try_pretty_json, PathStyle,
};
use clipisland_core::storage::{SqliteStorage, StorageLayout};
use clipisland_core::trigger::{EdgeTriggerStateMachine, IslandVisibility, TriggerAction};
use clipisland_core::updater::{UpdateState, RELEASES_PAGE_URL};
use clipisland_core::widgets::{
    format_speed_rate, DesktopWidgetConfig, SpeedUnit, WidgetElement, WidgetKind,
    MAX_DESKTOP_WIDGETS,
};
use clipisland_core::ClipIslandEngine;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{HGLOBAL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1Layer, ID2D1RenderTarget,
    ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_DASH_STYLE_DASH, D2D1_ELLIPSE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_LAYER_OPTIONS_NONE, D2D1_LAYER_PARAMETERS,
    D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize, CF_UNICODETEXT};
use windows::Win32::System::SystemServices::MK_LBUTTON;
use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
use windows::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::Ime::{
    ImmGetContext, ImmReleaseContext, ImmSetCompositionWindow, CFS_POINT, COMPOSITIONFORM,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_A, VK_BACK, VK_C, VK_CONTROL, VK_D, VK_DELETE, VK_DOWN,
    VK_END, VK_ESCAPE, VK_F, VK_HOME, VK_J, VK_K, VK_LBUTTON, VK_LEFT, VK_MENU, VK_N, VK_O,
    VK_OEM_COMMA, VK_P, VK_R, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP, VK_V, VK_Z,
};
use crate::platform_win::d2d_menu::{show_popup_menu, MenuEntry};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetForegroundWindow,
    GetMessageW, GetWindowLongPtrW, KillTimer, LoadCursorW, LoadIconW, PostMessageW,
    PostQuitMessage, RegisterClassW, SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    ShowWindow, TranslateMessage, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, GWL_EXSTYLE, IDC_ARROW,
    IDC_SIZEALL, MSG, SW_HIDE, SW_SHOWNOACTIVATE, WM_ACTIVATE, WM_CHAR, WM_CLIPBOARDUPDATE,
    WM_COMMAND, WM_DESTROY, WM_DPICHANGED, WM_HOTKEY, WM_IME_STARTCOMPOSITION, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP,
    WM_SETCURSOR, WM_SYSKEYDOWN, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const TIMER_TRIGGER_TICK: usize = 1;
const TIMER_BACKUP: usize = 3;
const TIMER_TOAST_HIDE: usize = 5;
const TIMER_AUTO_PASTE: usize = 8;
const TIMER_CARET: usize = 9;
const TIMER_STARTUP_UPDATE_CHECK: usize = 10;
const TIMER_NOTIF_BANNER_HIDE: usize = 11;
const TIMER_TOOLTIP: usize = 12;
const TIMER_STARTUP_SHORTCUT_PROMPT: usize = 13;
/// One-shot timer after collapsing: drops large preview bitmaps, shrinks SQLite cache and trims
/// the working set once the island has stayed idle for a while.
const TIMER_IDLE_TRIM: usize = 14;
const IDLE_TRIM_DELAY_MS: u32 = 45_000;
const TIMER_FILE_SEARCH_PROBE: usize = 15;
const TIMER_FILE_SEARCH_DEBOUNCE: usize = 16;
const TIMER_LOCAL_SEARCH: usize = 17;
#[path = "unified.rs"]
mod unified;
#[path = "capture.rs"]
mod capture;
const FILE_SEARCH_DEBOUNCE_MS: u32 = 45;
const FILE_SEARCH_HISTORY_LIMIT: usize = 5;

/// Deferred Win32 modal popup menus and cross-window focus transfers executed AFTER dropping the
/// `APP` `RefCell` borrow so nested messages can never cause a `BorrowMutError`.
enum PendingPopupMenu {
    SearchAll,
    ReadNote(String),
    QuickNote,
    ClipboardClear,
    ClipboardContext {
        idx: usize,
        anchor: Option<POINT>,
    },
    CalendarTagMenu {
        day_key: String,
        anchor: Option<POINT>,
    },
    ShelfContext(usize),
    FileSearchContext(usize),
    FileSearchEnable,
    FileSearchDisable,
    FileSearchOpen {
        path: PathBuf,
        reveal: bool,
    },
    NotifContext {
        idx: usize,
        app_name: String,
    },
    ActivateNotification {
        notif: SystemNotification,
        from_banner: bool,
    },
}

fn async_disk_stats_slot() -> &'static Mutex<Option<(u64, u64)>> {
    static SLOT: OnceLock<Mutex<Option<(u64, u64)>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

#[derive(Clone)]
struct PaletteBrushes {
    dark_mode: bool,
    bg_opacity_percent: u8,
    bg: ID2D1SolidColorBrush,
    border: ID2D1SolidColorBrush,
    ink1: ID2D1SolidColorBrush,
    ink2: ID2D1SolidColorBrush,
    ink3: ID2D1SolidColorBrush,
    hair: ID2D1SolidColorBrush,
    hover: ID2D1SolidColorBrush,
    sel: ID2D1SolidColorBrush,
    btn_hov: ID2D1SolidColorBrush,
    accent: ID2D1SolidColorBrush,
    accent_soft: ID2D1SolidColorBrush,
    ok: ID2D1SolidColorBrush,
    warn: ID2D1SolidColorBrush,
    danger: ID2D1SolidColorBrush,
    white: ID2D1SolidColorBrush,
    scrim_dark: ID2D1SolidColorBrush,
    scroll_thumb: ID2D1SolidColorBrush,
    card_bg: ID2D1SolidColorBrush,
    card_border: ID2D1SolidColorBrush,
}

impl PaletteBrushes {
    unsafe fn create(
        rt: &ID2D1RenderTarget,
        dark_mode: bool,
        bg_opacity_percent: u8,
        pal: ThemePalette,
    ) -> Option<Self> {
        Some(Self {
            dark_mode,
            bg_opacity_percent,
            bg: make_brush(rt, pal.island_bg)?,
            border: make_brush(rt, pal.island_border)?,
            ink1: make_brush(rt, pal.ink_primary)?,
            ink2: make_brush(rt, pal.ink_secondary)?,
            ink3: make_brush(rt, pal.ink_muted)?,
            hair: make_brush(rt, pal.hairline)?,
            hover: make_brush(rt, pal.row_hover)?,
            sel: make_brush(rt, pal.row_selected)?,
            btn_hov: make_brush(rt, pal.btn_hover)?,
            accent: make_brush(rt, pal.accent)?,
            accent_soft: make_brush(rt, pal.accent_soft)?,
            ok: make_brush(rt, pal.status_ok)?,
            warn: make_brush(rt, pal.status_warn)?,
            danger: make_brush(rt, pal.status_danger)?,
            white: make_brush(rt, [1.0, 1.0, 1.0, 1.0])?,
            scrim_dark: make_brush(rt, [0.04, 0.045, 0.06, 0.72])?,
            scroll_thumb: make_brush(
                rt,
                if dark_mode {
                    [1.0, 1.0, 1.0, 0.24]
                } else {
                    [0.059, 0.090, 0.165, 0.22]
                },
            )?,
            card_bg: make_brush(
                rt,
                if dark_mode {
                    [1.0, 1.0, 1.0, 0.042]
                } else {
                    [0.059, 0.090, 0.165, 0.032]
                },
            )?,
            card_border: make_brush(rt, scale_alpha(pal.island_border, 0.8))?,
        })
    }
}

struct D2dResources {
    d2d_factory: ID2D1Factory,
    dwrite_factory: IDWriteFactory,
    typo: TypographyContext,
    surface: LayeredD2dSurface,
    brushes: Option<PaletteBrushes>,
    panel_layer: Option<ID2D1Layer>,
    preview_layer: Option<ID2D1Layer>,
    img_layer: Option<ID2D1Layer>,
    round_stroke: Option<ID2D1StrokeStyle>,
    dash_stroke: Option<ID2D1StrokeStyle>,
    font_body: IDWriteTextFormat,
    font_card_wrap: IDWriteTextFormat,
    font_medium: IDWriteTextFormat,
    font_bold: IDWriteTextFormat,
    font_small: IDWriteTextFormat,
    font_small_center: IDWriteTextFormat,
    font_empty_title: IDWriteTextFormat,
    font_empty_desc: IDWriteTextFormat,
    font_mono: IDWriteTextFormat,
}

impl D2dResources {
    unsafe fn cached_brushes(
        &mut self,
        dark_mode: bool,
        bg_opacity_percent: u8,
        pal: ThemePalette,
    ) -> Option<PaletteBrushes> {
        let needs_rebuild = match &self.brushes {
            Some(b) => b.dark_mode != dark_mode || b.bg_opacity_percent != bg_opacity_percent,
            None => true,
        };
        if needs_rebuild {
            let rt: ID2D1RenderTarget = self.surface.rt.clone().into();
            self.brushes = PaletteBrushes::create(&rt, dark_mode, bg_opacity_percent, pal);
        }
        self.brushes.clone()
    }
}

#[derive(Clone, Debug)]
struct FilePreviewInfo {
    path: String,
    is_dir: bool,
    is_image: bool,
    size_bytes: Option<u64>,
    modified_label: Option<String>,
    text_snippet: Option<String>,
    dir_entries: Vec<(String, bool)>,
    dir_has_more: bool,
    error: Option<String>,
}

#[derive(Clone, Copy)]
enum DragCandidate {
    ClipboardItem { sx: f32, sy: f32, idx: usize, was_previewed: bool },
    ShelfItem { sx: f32, sy: f32, idx: usize },
    ShelfAll { sx: f32, sy: f32 },
    FileSearchItem { sx: f32, sy: f32, idx: usize, was_previewed: bool },
}

struct AppRuntime {
    hwnd: HWND,
    engine: ClipIslandEngine,
    ui: IslandUiModel,
    trigger: EdgeTriggerStateMachine,
    formats: ClipboardFormats,
    capture: CaptureWorker,
    ocr: OcrWorker,
    preview_decoder: AsyncBitmapDecoder,
    updater: UpdateWorker,
    net_monitor: Option<NetMonitor>,
    update_state: UpdateState,
    notif_watcher: Option<NotificationWatcher>,
    popup_blocker: PopupBlockerWorker,
    notif_feed: NotificationFeed,
    notif_status: NotificationListenerStatus,
    shell_hook_msg: Option<u32>,
    shelf: FileShelf,
    shelf_undo: Option<FileShelf>,
    shelf_feedback: bool,
    shelf_icons: HashMap<PathBuf, ID2D1Bitmap>,
    file_search: Option<FileSearchClient>,
    unified_files_for: Option<String>,
    search_page: Option<unified::State>,
    resume_search: Option<(String, usize, usize, usize)>,
    file_search_excluded_synced: bool,
    file_search_history: Vec<String>,
    file_preview_cache: Option<FilePreviewInfo>,
    hotkey_status: HotkeyRegistrationStatus,
    backup: Option<std::thread::JoinHandle<()>>,
    tray: Option<TrayIcon>,
    _mouse_hook: Option<MouseEdgeHook>,
    _fs_hook: Option<FullscreenEventHook>,
    vsync: VsyncPacer,
    d2d: Option<D2dResources>,
    thumb_bitmaps: D2dBitmapLru,
    preview_bitmaps: D2dBitmapLru,
    active_monitor: RECT,
    monitor_scale: Option<(RECT, f32)>,
    panel_scale: f32,
    pointer_monitor: RECT,
    prev_foreground: HWND,
    pending_paste: Option<(HWND, u32)>,
    boot_instant: Instant,
    last_anim_instant: Instant,
    last_explicit_expand: Instant,
    anim_timer_running: bool,
    trigger_timer_running: bool,
    caret_timer_running: bool,
    window_visible: bool,
    click_through_active: bool,
    trigger_overlay_open: bool,
    ole_drag_active: bool,
    popup_menu_active: bool,
    drag_candidate: Option<DragCandidate>,
    preview_pan_drag: Option<(f32, f32)>,
    last_nightly_digest_day: Option<String>,
    last_panel_ox: f32,
    last_panel_screen_rect: RECT,
    cached_blob_bytes: u64,
    cached_thumb_bytes: u64,
}

thread_local! {
    static APP: RefCell<Option<AppRuntime>> = const { RefCell::new(None) };
}

pub fn run_windows_app(config: AppConfig) -> Result<(), Box<dyn std::error::Error>> {
    unsafe {
        let _ = OleInitialize(None);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hinstance = GetModuleHandleW(None)?;
        let class_name = w!("ClipIslandWindowClass");
        let app_icon = LoadIconW(hinstance, PCWSTR(1 as *const u16)).unwrap_or_default();

        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            hIcon: app_icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        // True per-pixel alpha layered window (WS_EX_LAYERED) + DWM frame explicitly disabled!
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            class_name,
            w!("布吉岛"),
            WS_POPUP,
            600,
            0,
            IslandUiModel::PILL_ICON_WIDTH + IslandUiModel::SHADOW_PAD_X * 2,
            IslandUiModel::PILL_HEIGHT
                + IslandUiModel::SHADOW_PAD_TOP
                + IslandUiModel::SHADOW_PAD_BOTTOM,
            None,
            None,
            hinstance,
            None,
        )?;
        disable_dwm_frame(hwnd);

        let protector = WindowsDpapiProtector;
        let mut engine = ClipIslandEngine::open(config.clone(), &protector)?;

        let dark_mode = resolve_dark(&config);
        let mut ui = IslandUiModel::default();
        ui.dark_mode = dark_mode;
        ui.bg_opacity_percent = config.appearance.bg_opacity_percent;
        ui.layout_mode = config.appearance.layout_mode;
        ui.low_power = config.performance.low_power;
        let page = engine
            .list(&ui.to_list_query())
            .unwrap_or(clipisland_core::model::Page {
                items: Vec::new(),
                total: 0,
                query_ms: 0,
            });
        ui.items = page.items;
        ui.total_items = page.total;

        let formats = ClipboardFormats::register();
        let _ = attach_listener(hwnd);
        let hk = register_configured_hotkeys(hwnd, &config.hotkey);
        if hk.has_conflict() {
            engine.record_error("HOTKEY_CONFLICT");
        }
        if config.autostart {
            let _ = set_autostart(true);
        }
        let tray = Some(TrayIcon::install(hwnd, false));
        let mouse_hook = MouseEdgeHook::install(hwnd);
        let fs_hook = FullscreenEventHook::install(hwnd);
        let vsync = VsyncPacer::start(hwnd);

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let (active_monitor, _) = monitor_for_point(pt);

        let d2d = init_d2d().ok();
        let mut trigger = EdgeTriggerStateMachine::new(config.trigger.clone());
        let (init_fs, init_rdp) = detect_fullscreen_and_rdp(hwnd);
        trigger.set_environment(init_fs, init_rdp);
        engine.set_fullscreen_detected(init_fs);
        let now = Instant::now();

        let shell_hook_msg = if config.notifications.enabled {
            install_shell_hook(hwnd)
        } else {
            None
        };
        let notif_watcher = if config.notifications.enabled {
            Some(NotificationWatcher::start(
                hwnd,
                config.notifications.max_items,
                shell_hook_msg.is_some(),
            ))
        } else {
            None
        };
        let notif_status = notif_watcher
            .as_ref()
            .map(NotificationWatcher::current_status)
            .unwrap_or_default();
        update_notification_status(notif_status.clone());
        let notif_feed = NotificationFeed::new(config.notifications.max_items);

        let popup_blocker = PopupBlockerWorker::start(hwnd, config.popup_blocker.clone());
        let file_search_history = load_file_search_history(&engine);

        let mut runtime = AppRuntime {
            hwnd,
            engine,
            ui,
            trigger,
            formats,
            capture: CaptureWorker::start(hwnd, formats)?,
            ocr: OcrWorker::start(hwnd)?,
            preview_decoder: AsyncBitmapDecoder::start(hwnd)?,
            updater: UpdateWorker::start(hwnd)?,
            net_monitor: NetMonitor::start(hwnd, config.resolve_data_dir()).ok(),
            update_state: UpdateState::Idle,
            notif_watcher,
            popup_blocker,
            notif_feed,
            notif_status,
            shell_hook_msg,
            shelf: FileShelf::new(),
            shelf_undo: None,
            shelf_feedback: false,
            shelf_icons: HashMap::new(),
            file_search: None,
            unified_files_for: None,
            search_page: None,
            resume_search: None,
            file_search_excluded_synced: false,
            file_search_history,
            file_preview_cache: None,
            hotkey_status: hk,
            backup: None,
            tray,
            _mouse_hook: mouse_hook,
            _fs_hook: fs_hook,
            vsync,
            d2d,
            thumb_bitmaps: D2dBitmapLru::new(64),
            preview_bitmaps: D2dBitmapLru::new(3),
            active_monitor,
            monitor_scale: None,
            panel_scale: dpi_scale(hwnd),
            pointer_monitor: active_monitor,
            prev_foreground: HWND::default(),
            pending_paste: None,
            boot_instant: now,
            last_anim_instant: now,
            last_explicit_expand: now,
            anim_timer_running: false,
            trigger_timer_running: false,
            caret_timer_running: false,
            window_visible: false,
            click_through_active: false,
            trigger_overlay_open: false,
            ole_drag_active: false,
            popup_menu_active: false,
            drag_candidate: None,
            preview_pan_drag: None,
            last_nightly_digest_day: None,
            last_panel_ox: IslandUiModel::SHADOW_PAD_X as f32,
            last_panel_screen_rect: RECT::default(),
            cached_blob_bytes: 0,
            cached_thumb_bytes: 0,
        };
        render_and_present(&mut runtime);
        sync_window_visibility_and_passthrough(&mut runtime);

        APP.with(|slot| *slot.borrow_mut() = Some(runtime));

        // Register native OLE IDropTarget for Top File Drop Shelf ("顶部文件中转站")
        register_file_drop_target(hwnd, |ev| {
            APP.with(|slot| {
                let Ok(mut borrow) = slot.try_borrow_mut() else {
                    return;
                };
                let Some(ref mut rt) = *borrow else {
                    return;
                };
                if rt.ole_drag_active || !rt.engine.config().shelf.enabled {
                    return;
                }
                match ev {
                    DropEvent::DragEnter => {
                        rt.ui.drop_hover_active = true;
                        rt.ui.active_view = IslandView::Shelf;
                        if rt.ui.visibility != IslandVisibility::Expanded {
                            expand_island(rt, false);
                        } else {
                            refresh_shelf_view(rt);
                            render_and_present(rt);
                        }
                    }
                    DropEvent::DragLeave => {
                        if rt.ui.drop_hover_active {
                            rt.ui.drop_hover_active = false;
                            render_and_present(rt);
                        }
                    }
                    DropEvent::Drop(paths) => {
                        rt.ui.drop_hover_active = false;
                        let now_ms = chrono::Utc::now().timestamp_millis();
                        rt.ui.active_view = IslandView::Shelf;
                        let added = stage_files(rt, paths, now_ms);
                        if added > 0 {
                            rt.ui.toast_message = Some(format!("已暂存 {added} 个文件"));
                        }
                        if rt.ui.visibility != IslandVisibility::Expanded {
                            expand_island(rt, false);
                        } else {
                            render_and_present(rt);
                        }
                    }
                }
            });
        });

        weather_monitor::register_notify_hwnd(hwnd);
        desktop_widgets::init(hwnd, &config);
        desktop_zones::init(hwnd, &config);
        APP.with(|slot| {
            if let Some(rt) = slot.borrow_mut().as_mut() {
                configure_net_monitor(rt);
                if refresh_pill_live_telemetry(rt) {
                    render_and_present(rt);
                }
            }
        });
        // Schedule one-time desktop shortcut prompt after the message loop is live so clipboard
        // monitoring, hotkeys, and desktop cards start immediately without blocking on MessageBoxW.
        if !shortcut::should_skip_shortcut_prompt(
            config.portable_mode,
            config.desktop_shortcut_prompted,
            config.autostart,
        ) {
            let _ = SetTimer(hwnd, TIMER_STARTUP_SHORTCUT_PROMPT, 1_500, None);
        }
        // Zero idle polling timers: fullscreen/RDP is driven by WinEventHook and animations by DwmFlush VSync!
        let _ = SetTimer(hwnd, TIMER_BACKUP, 300_000, None);
        if config.auto_check_updates {
            let _ = SetTimer(hwnd, TIMER_STARTUP_UPDATE_CHECK, 6_000, None);
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Hide the island and remove the tray icon before any slow teardown/backup work so the
        // user never sees the window lingering during shutdown.
        APP.with(|slot| {
            if let Some(rt) = slot.borrow_mut().as_mut() {
                let _ = ShowWindow(rt.hwnd, SW_HIDE);
                let _ = rt.tray.take();
            }
        });
        sys_monitor::configure(false, HWND::default(), 1_000);
        close_trigger_overlay();
        close_settings_window();
        desktop_widgets::shutdown();
        desktop_zones::shutdown();
        revoke_file_drop_target(hwnd);
        APP.with(|slot| {
            if let Some(rt) = slot.borrow_mut().take() {
                rt.vsync.set_active(false);
                detach_listener(rt.hwnd);
                unregister_all_hotkeys(rt.hwnd);
                let _ = KillTimer(rt.hwnd, TIMER_TRIGGER_TICK);
                let _ = KillTimer(rt.hwnd, TIMER_BACKUP);
                let _ = KillTimer(rt.hwnd, TIMER_TOAST_HIDE);
                let _ = KillTimer(rt.hwnd, TIMER_NOTIF_BANNER_HIDE);
                let _ = KillTimer(rt.hwnd, TIMER_AUTO_PASTE);
                let _ = KillTimer(rt.hwnd, TIMER_CARET);
                let _ = KillTimer(rt.hwnd, TIMER_STARTUP_UPDATE_CHECK);
                let _ = KillTimer(rt.hwnd, TIMER_TOOLTIP);
                if let Some(ref d2d) = rt.d2d {
                    let rt_target: ID2D1RenderTarget = d2d.surface.rt.clone().into();
                    d2d_kit::release_render_target_brushes(&rt_target);
                    icons::release_factory_cache(&d2d.d2d_factory);
                }
                if let Some(task) = rt.backup {
                    let _ = task.join();
                }
                let _ = rt.engine.create_backup();
            }
        });
        // Release every thread-local Direct2D/DirectWrite cache on the UI thread before returning
        // from main. If these survive until `ExitProcess`, their TLS destructors release the last
        // DXGI/D2D factory while d2d1/dxgi are detaching, raising exception 0x87A (APPCRASH).
        crate::platform_win::icons::release_thread_caches();
        crate::platform_win::d2d_kit::release_thread_caches();
        crate::platform_win::d2d_menu::release_thread_renderer();
        crate::platform_win::color_picker::release_thread_state();
        crate::platform_win::popup_blocker::release_thread_picker();
        crate::platform_win::typography::release_thread_context();
        OleUninitialize();
    }
    Ok(())
}

fn attach_ellipsis(dwrite: &IDWriteFactory, fmt: &IDWriteTextFormat) {
    unsafe {
        if let Ok(sign) = dwrite.CreateEllipsisTrimmingSign(fmt) {
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            let _ = fmt.SetTrimming(&trimming, &sign);
        }
    }
}

fn init_d2d() -> windows::core::Result<D2dResources> {
    unsafe {
        let d2d_factory: ID2D1Factory =
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let typo = TypographyContext::shared()?;
        let dwrite_factory = typo.dwrite.clone();

        let surface = LayeredD2dSurface::new(&d2d_factory, 320, 80)?;
        let round_stroke = create_round_stroke_style(&d2d_factory);
        let dash_stroke = d2d_factory
            .CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    dashStyle: D2D1_DASH_STYLE_DASH,
                    ..Default::default()
                },
                None,
            )
            .ok();

        let font_body = typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 13.0)?;
        let _ = font_body.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = font_body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let _ = font_body.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        attach_ellipsis(&dwrite_factory, &font_body);

        let font_card_wrap = typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 12.5)?;
        let _ = font_card_wrap.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
        let _ = font_card_wrap.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let _ = font_card_wrap.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        attach_ellipsis(&dwrite_factory, &font_card_wrap);

        let font_medium = typo.create_ui_format(DWRITE_FONT_WEIGHT_MEDIUM, 13.0)?;
        let _ = font_medium.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        attach_ellipsis(&dwrite_factory, &font_medium);

        let font_bold = typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.5)?;
        let _ = font_bold.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        attach_ellipsis(&dwrite_factory, &font_bold);

        let font_small = typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 12.0)?;
        let _ = font_small.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        attach_ellipsis(&dwrite_factory, &font_small);

        let font_small_center = typo.create_ui_format(DWRITE_FONT_WEIGHT_MEDIUM, 12.0)?;
        let _ = font_small_center.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = font_small_center.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = font_small_center.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        attach_ellipsis(&dwrite_factory, &font_small_center);

        let font_empty_title = typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 15.0)?;
        let _ = font_empty_title.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = font_empty_title.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = font_empty_title.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        attach_ellipsis(&dwrite_factory, &font_empty_title);

        let font_empty_desc = typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 12.0)?;
        let _ = font_empty_desc.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
        let _ = font_empty_desc.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = font_empty_desc.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);

        let font_mono = typo.create_mono_format(12.5)?;
        let _ = font_mono.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);

        let panel_layer = surface.rt.CreateLayer(None).ok();
        let preview_layer = surface.rt.CreateLayer(None).ok();
        let img_layer = surface.rt.CreateLayer(None).ok();

        Ok(D2dResources {
            d2d_factory,
            dwrite_factory,
            typo,
            surface,
            brushes: None,
            panel_layer,
            preview_layer,
            img_layer,
            round_stroke,
            dash_stroke,
            font_body,
            font_card_wrap,
            font_medium,
            font_bold,
            font_small,
            font_small_center,
            font_empty_title,
            font_empty_desc,
            font_mono,
        })
    }
}

fn dpi_scale(hwnd: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        1.0
    } else {
        dpi as f32 / 96.0
    }
}

fn set_trigger_timer_active(rt: &mut AppRuntime, active: bool) {
    if active == rt.trigger_timer_running {
        return;
    }
    unsafe {
        if active {
            let _ = SetTimer(rt.hwnd, TIMER_TRIGGER_TICK, 36, None);
        } else {
            let _ = KillTimer(rt.hwnd, TIMER_TRIGGER_TICK);
        }
    }
    rt.trigger_timer_running = active;
}

/// While collapsed, lets the `WH_MOUSE_LL` hook drop cursor moves far below the top edge of the
/// pointer monitor (they can never trigger the island), avoiding a UI-thread message per move.
fn sync_cursor_band_filter(rt: &AppRuntime) {
    if rt.ui.visibility == IslandVisibility::Pill {
        let trig = &rt.engine.config().trigger;
        let band = (trig.edge_height_px.max(0) + trig.edge_bar_height_px.max(0) + 120).max(360);
        set_cursor_band_filter(Some((rt.pointer_monitor, band)));
    } else {
        set_cursor_band_filter(None);
    }
}

fn set_caret_timer_active(rt: &mut AppRuntime, active: bool) {
    let want = active && !rt.ui.low_power && rt.engine.config().performance.animations_enabled;
    if want == rt.caret_timer_running {
        return;
    }
    unsafe {
        if want {
            let _ = SetTimer(rt.hwnd, TIMER_CARET, 530, None);
        } else {
            let _ = KillTimer(rt.hwnd, TIMER_CARET);
        }
    }
    rt.caret_timer_running = want;
}

fn should_show_collapsed_surface(rt: &AppRuntime) -> bool {
    if rt.trigger_overlay_open {
        return false;
    }
    let trig = &rt.engine.config().trigger;
    if trig.show_icon {
        true
    } else if trig.show_edge_bar {
        let fs = rt.engine.runtime_state().fullscreen_detected;
        !(trig.disable_in_fullscreen && fs)
    } else {
        false
    }
}

fn sync_window_visibility_and_passthrough(rt: &mut AppRuntime) {
    let notif_banner_active = rt.ui.has_active_notif_banner();
    let collapsed_settled = rt.ui.visibility == IslandVisibility::Pill
        && rt.ui.anim.expand_t <= 0.005
        && !notif_banner_active;
    let click_through = collapsed_settled
        && !rt.engine.config().trigger.show_icon
        && rt.engine.config().trigger.show_edge_bar;
    if click_through != rt.click_through_active {
        unsafe {
            let ex = GetWindowLongPtrW(rt.hwnd, GWL_EXSTYLE);
            let next = if click_through {
                ex | (WS_EX_TRANSPARENT.0 as isize)
            } else {
                ex & !(WS_EX_TRANSPARENT.0 as isize)
            };
            SetWindowLongPtrW(rt.hwnd, GWL_EXSTYLE, next);
        }
        rt.click_through_active = click_through;
    }

    let want_visible = if rt.trigger_overlay_open {
        false
    } else if rt.ui.visibility == IslandVisibility::Expanded
        || rt.ui.anim.expand_t > 0.005
        || notif_banner_active
    {
        true
    } else {
        should_show_collapsed_surface(rt)
    };
    if want_visible != rt.window_visible {
        unsafe {
            let _ = ShowWindow(
                rt.hwnd,
                if want_visible {
                    SW_SHOWNOACTIVATE
                } else {
                    SW_HIDE
                },
            );
        }
        rt.window_visible = want_visible;
    }
}

fn open_trigger_overlay_from_runtime(rt: &mut AppRuntime) {
    let mut pt = POINT::default();
    let monitor = unsafe {
        if GetCursorPos(&mut pt).is_ok() {
            monitor_for_point(pt).0
        } else {
            rt.active_monitor
        }
    };
    rt.active_monitor = monitor;
    if rt.ui.visibility == IslandVisibility::Expanded {
        collapse_to_pill(rt);
    }
    rt.trigger_overlay_open = true;
    sync_window_visibility_and_passthrough(rt);
    open_trigger_overlay(
        rt.hwnd,
        monitor,
        rt.engine.config().trigger.clone(),
        rt.ui.dark_mode,
    );
}

fn finish_hidden_collapse_if_ready(rt: &mut AppRuntime) {
    if rt.ui.anim.notif_banner_target <= 0.001 && rt.ui.anim.notif_banner_t <= 0.001 {
        rt.ui.active_banner = None;
    }
    sync_window_visibility_and_passthrough(rt);
}

fn ensure_anim_timer(rt: &mut AppRuntime) {
    let paused = rt.engine.is_paused();
    let fs = rt.engine.runtime_state().fullscreen_detected;
    let sel_y = rt.ui.selected_row_target_y(paused, fs);
    let scroll_target = Some(rt.ui.active_scroll_offset() as f32);
    let instant = rt.ui.low_power || !rt.engine.config().performance.animations_enabled;

    if instant {
        rt.ui.step_animations(1.0, paused, fs, true);
        stop_anim_timer(rt);
        render_and_present(rt);
        finish_hidden_collapse_if_ready(rt);
        return;
    }

    if rt.ui.anim.is_animating_with_scroll(sel_y, scroll_target) || rt.ui.needs_visual_settle() {
        if !rt.anim_timer_running {
            rt.last_anim_instant = Instant::now();
            rt.vsync.set_active(true);
            rt.anim_timer_running = true;
        }
    } else {
        stop_anim_timer(rt);
        finish_hidden_collapse_if_ready(rt);
    }
}

fn stop_anim_timer(rt: &mut AppRuntime) {
    if rt.anim_timer_running {
        rt.vsync.set_active(false);
        rt.anim_timer_running = false;
    }
}

const NIGHTLY_DIGEST_APP_NAME: &str = "布吉岛今日复盘";

fn refresh_calendar_data(rt: &mut AppRuntime) {
    if let Ok(map) = rt
        .engine
        .calendar_month_summaries(rt.ui.cal_grid_year, rt.ui.cal_grid_month)
    {
        rt.ui.cal_month_summaries = map;
    }
    if let Ok(digest) = rt
        .engine
        .calendar_day_digest(rt.ui.cal_year, rt.ui.cal_month, rt.ui.cal_day)
    {
        rt.ui.cal_day_digest = Some(digest);
    }
}

fn refresh_list(rt: &mut AppRuntime) {
    if rt.ui.is_calendar_view() {
        refresh_calendar_data(rt);
    }
    if let Ok(page) = rt.engine.list(&rt.ui.to_list_query()) {
        rt.ui.replace_results(page.items, page.total);
        refresh_preview_data(rt);
        if rt.ui.needs_visual_settle() {
            ensure_anim_timer(rt);
        }
    }
}

fn open_calendar_day_in_island(rt: &mut AppRuntime, year: i32, month: u32, day: u32) {
    set_preview_open(rt, false);
    rt.ui.clear_batch();
    rt.ui.active_view = IslandView::Calendar;
    rt.ui.search_clear();
    rt.ui.set_calendar_date(year, month, day);
    rt.ui.anim.sel_y_initialized = false;
    rt.ui.anim.sel_x_initialized = false;
    rt.ui.anim.clear_refill();
    rt.ui.anim.scroll_visual_initialized = false;
    if rt.ui.visibility == IslandVisibility::Expanded {
        restart_results(rt);
        render_and_present(rt);
        unsafe {
            let _ = SetForegroundWindow(rt.hwnd);
        }
    } else {
        expand_island(rt, true);
    }
}

fn trigger_nightly_digest_notification(
    rt: &mut AppRuntime,
    year: i32,
    month: u32,
    day: u32,
    manual: bool,
) {
    let Ok(nightly) = rt.engine.build_nightly_digest_for_day(year, month, day) else {
        return;
    };
    if !manual && !nightly.has_content {
        return;
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    let sample = rt.notif_feed.push_local(
        NIGHTLY_DIGEST_APP_NAME,
        &nightly.title,
        &nightly.body,
        now_ms,
    );
    rt.last_nightly_digest_day = Some(nightly.day_key.clone());
    refresh_notifications_view(rt);
    if rt.ui.visibility == IslandVisibility::Expanded {
        rt.ui.toast_message = Some(format!("已推送{}晚间复盘到通知中心", nightly.day_key));
        render_and_present(rt);
    } else {
        trigger_notif_banner(rt, sample);
    }
}

/// Piggybacks on the 5-minute backup timer (zero extra polling): once local time reaches >= 20:00,
/// sends at most one privacy-safe nightly context digest citing today's tags & highlights.
fn maybe_auto_nightly_digest(rt: &mut AppRuntime) {
    if !rt.engine.config().notifications.enabled {
        return;
    }
    let now_local = chrono::Local::now();
    if chrono::Timelike::hour(&now_local) < 20 {
        return;
    }
    let (y, m, d) = today_local_ymd();
    let key = format_day_key(y, m, d);
    if rt.last_nightly_digest_day.as_deref() == Some(key.as_str()) {
        return;
    }
    if let Ok(digest) = rt.engine.calendar_day_digest(y, m, d) {
        if !digest.tags.is_empty() || digest.total_count >= 3 {
            trigger_nightly_digest_notification(rt, y, m, d, false);
        }
    }
}

fn refresh_notifications_view(rt: &mut AppRuntime) {
    let unread_only = rt.ui.notif_filter == NotifFilter::Unread;
    let query = if rt.ui.is_notifications_view() {
        rt.ui.search_query.as_str()
    } else {
        ""
    };
    let group_dups = rt.engine.config().notifications.group_duplicates;
    rt.ui.notifications = rt.notif_feed.filtered_grouped_with_expanded(
        unread_only,
        query,
        group_dups,
        &rt.ui.expanded_notif_groups,
    );
    if rt.notif_feed.items().is_empty() {
        rt.ui.expanded_notif_groups.clear();
    }
    rt.ui.unread_notifications = rt.notif_feed.unread_count();
    rt.ui.clamp_notif_selection();
    if rt.ui.needs_visual_settle() {
        ensure_anim_timer(rt);
    }
}

fn toggle_notif_group_at(rt: &mut AppRuntime, idx: usize, notif: &SystemNotification) {
    let expanded = rt.ui.toggle_notif_group_expanded(&notif.dedup_key());
    refresh_notifications_view(rt);
    if expanded {
        rt.ui.ensure_notif_group_visible(idx, notif.repeat_count);
    }
    ensure_anim_timer(rt);
    render_and_present(rt);
}

fn sync_notification_watcher(rt: &mut AppRuntime) {
    let ncfg = rt.engine.config().notifications.clone();
    rt.notif_feed.set_max_items(ncfg.max_items);
    if rt
        .notif_feed
        .prune_disallowed_apps(|app| ncfg.is_app_allowed(app))
    {
        if rt
            .ui
            .active_banner
            .as_ref()
            .is_some_and(|b| !ncfg.is_app_allowed(&b.app_name))
        {
            dismiss_notif_banner(rt);
        }
        rt.notif_status.total_synced = rt.notif_feed.items().len();
        update_notification_status(rt.notif_status.clone());
        refresh_notifications_view(rt);
        render_and_present(rt);
    }
    if ncfg.enabled {
        if rt.shell_hook_msg.is_none() {
            rt.shell_hook_msg = install_shell_hook(rt.hwnd);
        }
        if rt.notif_watcher.is_none() {
            let watcher = NotificationWatcher::start(
                rt.hwnd,
                ncfg.max_items,
                rt.shell_hook_msg.is_some(),
            );
            rt.notif_status = watcher.current_status();
            rt.notif_watcher = Some(watcher);
            update_notification_status(rt.notif_status.clone());
        }
    } else {
        if rt.shell_hook_msg.take().is_some() {
            uninstall_shell_hook(rt.hwnd);
        }
        if rt.notif_watcher.take().is_some() {
            rt.notif_status = NotificationListenerStatus {
                watching: false,
                db_found: rt.notif_status.db_found,
                shell_hook_active: false,
                live_uia_active: false,
                total_synced: rt.notif_feed.items().len(),
                last_error: None,
            };
            update_notification_status(rt.notif_status.clone());
        }
    }
}

fn trigger_notif_banner(rt: &mut AppRuntime, notif: SystemNotification) {
    let ncfg = &rt.engine.config().notifications;
    if !ncfg.island_banner || ncfg.do_not_disturb {
        return;
    }
    if ncfg.mute_in_fullscreen && rt.engine.runtime_state().fullscreen_detected {
        return;
    }
    if rt.trigger_overlay_open || rt.ui.visibility == IslandVisibility::Expanded {
        return;
    }
    let duration_ms = ncfg.banner_duration_ms.clamp(2000, 10000) as u32;
    rt.ui.toast_message = None;
    rt.ui.anim.toast_target = 0.0;
    rt.ui.active_banner = Some(notif);
    rt.ui.anim.notif_banner_target = 1.0;
    unsafe {
        let _ = KillTimer(rt.hwnd, TIMER_TOAST_HIDE);
        let _ = SetTimer(rt.hwnd, TIMER_NOTIF_BANNER_HIDE, duration_ms, None);
    }
    sync_window_visibility_and_passthrough(rt);
    ensure_anim_timer(rt);
    render_and_present(rt);
}

fn dismiss_notif_banner(rt: &mut AppRuntime) {
    unsafe {
        let _ = KillTimer(rt.hwnd, TIMER_NOTIF_BANNER_HIDE);
    }
    rt.ui.anim.notif_banner_target = 0.0;
    ensure_anim_timer(rt);
}

fn copy_notification_item(rt: &mut AppRuntime, notif: &SystemNotification, prefer_otp: bool) {
    rt.notif_feed.mark_read_ids(&notif.effective_ids());
    if notif.source_hwnd != 0 || notif.source_pid != 0 {
        rt.notif_feed.mark_shell_attention_read_for_window(
            notif.source_hwnd,
            notif.source_pid,
            Some(&notif.app_name),
        );
    }
    refresh_notifications_view(rt);
    let (payload, toast) = if prefer_otp {
        if let Some(ref otp) = notif.otp_code {
            (otp.clone(), format!("已复制验证码 {otp}"))
        } else {
            (notif.copyable_text(), "已复制通知内容".to_string())
        }
    } else {
        (notif.copyable_text(), "已复制通知内容".to_string())
    };
    let _ = write_plain_text(rt.hwnd, &rt.formats, &payload);
    if rt.ui.visibility == IslandVisibility::Expanded {
        collapse_to_pill(rt);
    }
    trigger_pill_toast(rt, &toast);
}

fn trigger_notification_primary_action(
    rt: &mut AppRuntime,
    notif: &SystemNotification,
    force_copy_only: bool,
    from_banner: bool,
) -> Option<PendingPopupMenu> {
    rt.notif_feed.mark_read_ids(&notif.effective_ids());
    if !force_copy_only && notif.app_name == NIGHTLY_DIGEST_APP_NAME {
        if from_banner {
            dismiss_notif_banner(rt);
        }
        refresh_notifications_view(rt);
        let (y, m, d) = today_local_ymd();
        open_calendar_day_in_island(rt, y, m, d);
        return None;
    }
    if notif.source_hwnd != 0 || notif.source_pid != 0 || notif.is_wechat_family() {
        rt.notif_feed.mark_shell_attention_read_for_window(
            notif.source_hwnd,
            notif.source_pid,
            Some(&notif.app_name),
        );
    }

    if !force_copy_only && notif.otp_code.is_none() && notif.can_activate_source() {
        refresh_notifications_view(rt);
        if from_banner {
            dismiss_notif_banner(rt);
            render_and_present(rt);
        } else if rt.ui.visibility == IslandVisibility::Expanded {
            collapse_to_pill(rt);
        }
        return Some(PendingPopupMenu::ActivateNotification {
            notif: notif.clone(),
            from_banner,
        });
    }

    if from_banner {
        dismiss_notif_banner(rt);
        refresh_notifications_view(rt);
        if let Some(ref otp) = notif.otp_code {
            let _ = write_plain_text(rt.hwnd, &rt.formats, otp);
            trigger_pill_toast(rt, &format!("已复制验证码 {otp}"));
        } else {
            rt.ui.active_view = IslandView::Notifications;
            expand_island(rt, true);
        }
        None
    } else {
        copy_notification_item(rt, notif, !force_copy_only);
        None
    }
}

fn run_activate_notification_deferred(notif: &SystemNotification, from_banner: bool) {
    let activated = activate_notification_window(notif);
    if !activated {
        APP.with(|slot| {
            let Ok(mut guard) = slot.try_borrow_mut() else {
                return;
            };
            let Some(ref mut rt) = *guard else {
                return;
            };
            if from_banner {
                rt.ui.active_view = IslandView::Notifications;
                expand_island(rt, true);
            } else {
                let _ = write_plain_text(rt.hwnd, &rt.formats, &notif.copyable_text());
                trigger_pill_toast(rt, "已复制通知内容");
            }
        });
    }
}

fn handle_shell_hook_event(wparam: WPARAM, lparam: LPARAM) {
    let code = (wparam.0 & 0xFFFF) as u32;
    let target_hwnd = HWND(lparam.0 as *mut core::ffi::c_void);
    if code == HSHELL_FLASH {
        let Some(origin) = inspect_window_origin(target_hwnd) else {
            return;
        };
        if origin.is_foreground || origin.exe_path.is_empty() {
            return;
        }
        let app_name = resolve_app_display_name(&origin.exe_path, None);
        let now_ms = chrono::Utc::now().timestamp_millis();
        APP.with(|slot| {
            let Ok(mut guard) = slot.try_borrow_mut() else {
                return;
            };
            let Some(ref mut rt) = *guard else {
                return;
            };
            if !rt.engine.config().notifications.enabled {
                return;
            }
            if rt.notif_feed.record_seen_app(&app_name) {
                update_notification_seen_apps(rt.notif_feed.seen_apps().to_vec());
            }
            if !rt.engine.config().notifications.is_app_allowed(&app_name) {
                return;
            }
            if let Some(item) = rt.notif_feed.ingest_shell_flash(
                &origin.exe_path,
                &origin.window_title,
                now_ms,
                origin.hwnd_raw,
                origin.pid,
            ) {
                rt.notif_status.total_synced = rt.notif_feed.items().len();
                update_notification_status(rt.notif_status.clone());
                refresh_notifications_view(rt);
                trigger_notif_banner(rt, item);
            }
        });
    } else if code == HSHELL_WINDOWACTIVATED || code == HSHELL_RUDEAPPACTIVATED {
        let Some(origin) = inspect_window_origin(target_hwnd) else {
            return;
        };
        let app_hint = (!origin.exe_path.is_empty())
            .then(|| resolve_app_display_name(&origin.exe_path, None));
        APP.with(|slot| {
            let Ok(mut guard) = slot.try_borrow_mut() else {
                return;
            };
            let Some(ref mut rt) = *guard else {
                return;
            };
            if rt.notif_feed.mark_shell_attention_read_for_window(
                origin.hwnd_raw,
                origin.pid,
                app_hint.as_deref(),
            ) {
                refresh_notifications_view(rt);
                if rt.ui.has_active_notif_banner()
                    && rt.ui.active_banner.as_ref().is_some_and(|b| {
                        (origin.hwnd_raw != 0 && b.source_hwnd == origin.hwnd_raw)
                            || (origin.pid != 0 && b.source_pid == origin.pid)
                            || app_hint
                                .as_deref()
                                .is_some_and(|h| b.app_name.eq_ignore_ascii_case(h))
                    })
                {
                    dismiss_notif_banner(rt);
                }
                render_and_present(rt);
            }
        });
    }
}

fn send_test_notification_from_runtime(rt: &mut AppRuntime) {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let sample = rt.notif_feed.push_local(
        "布吉岛通知中心",
        "系统消息接入测试",
        "您的登录验证码为 482916，点击顶部灵动岛横幅即可一键复制。",
        now_ms,
    );
    refresh_notifications_view(rt);
    if rt.ui.visibility == IslandVisibility::Expanded {
        render_and_present(rt);
    } else {
        let duration_ms = rt
            .engine
            .config()
            .notifications
            .banner_duration_ms
            .clamp(2000, 10000) as u32;
        rt.ui.toast_message = None;
        rt.ui.anim.toast_target = 0.0;
        rt.ui.active_banner = Some(sample);
        rt.ui.anim.notif_banner_target = 1.0;
        unsafe {
            let _ = KillTimer(rt.hwnd, TIMER_TOAST_HIDE);
            let _ = SetTimer(rt.hwnd, TIMER_NOTIF_BANNER_HIDE, duration_ms, None);
        }
        sync_window_visibility_and_passthrough(rt);
        ensure_anim_timer(rt);
        render_and_present(rt);
    }
}

fn shelf_transfer_label(ui: &IslandUiModel) -> String {
    let count = ui.shelf_scope().filter(|it| it.exists).count();
    format!("复制/拖出 {count}")
}

fn stage_files(rt: &mut AppRuntime, paths: Vec<PathBuf>, now_ms: i64) -> usize {
    let added = rt.shelf.add_paths(paths, now_ms);
    if added > 0 {
        rt.shelf_undo = None;
        rt.shelf_feedback = true;
        if rt.ui.is_shelf_view() {
            rt.ui.search_clear();
            restart_results(rt);
        }
    }
    added
}

fn remove_shelf_paths(rt: &mut AppRuntime, paths: &[PathBuf]) {
    if paths.is_empty() {
        return;
    }
    rt.shelf_undo = Some(rt.shelf.clone());
    rt.shelf.remove_paths(paths);
    rt.ui.anim.clear_refill();
    refresh_shelf_view(rt);
}

fn undo_shelf_removal(rt: &mut AppRuntime) {
    if let Some(previous) = rt.shelf_undo.take() {
        rt.shelf = previous;
        rt.ui.anim.clear_refill();
        refresh_shelf_view(rt);
        render_and_present(rt);
    }
}

fn refresh_shelf_view(rt: &mut AppRuntime) {
    // A filter change while the mouse is down invalidates the original row/selection.
    if matches!(rt.drag_candidate, Some(DragCandidate::ShelfItem { .. } | DragCandidate::ShelfAll { .. })) {
        rt.drag_candidate = None;
        unsafe { let _ = ReleaseCapture(); }
    }
    rt.ui.reset_shelf_marks();
    rt.shelf_feedback = false;
    rt.shelf.refresh_existence();
    rt.ui.shelf_items = rt.shelf.filtered(&rt.ui.search_query);
    rt.ui.clamp_shelf_selection();
    if rt.ui.needs_visual_settle() {
        ensure_anim_timer(rt);
    }
}

fn copy_shelf_paths_to_clipboard(rt: &mut AppRuntime, paths: &[PathBuf]) {
    let existing: Vec<String> = paths
        .iter()
        .filter(|p| p.exists())
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    if existing.is_empty() {
        rt.ui.toast_message = Some("原文件已移动或不存在".into());
        render_and_present(rt);
        return;
    }
    if write_file_drop(rt.hwnd, &rt.formats, &existing) {
        let count = existing.len();
        collapse_to_pill(rt);
        trigger_pill_toast(rt, &format!("已复制 {count} 个文件"));
    }
}

fn ensure_file_search_client(rt: &mut AppRuntime) -> &FileSearchClient {
    let hwnd = rt.hwnd;
    rt.file_search
        .get_or_insert_with(|| FileSearchClient::start(hwnd))
}

fn file_search_history_path(engine: &ClipIslandEngine) -> PathBuf {
    engine
        .config()
        .resolve_data_dir()
        .join("file_search_history.json")
}

fn push_file_search_history(history: &mut Vec<String>, query: &str) {
    let q = query.trim();
    if q.is_empty() {
        return;
    }
    history.retain(|item| !item.eq_ignore_ascii_case(q));
    history.insert(0, q.to_string());
    history.truncate(FILE_SEARCH_HISTORY_LIMIT);
}

fn normalize_file_search_history(items: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        let q = item.trim();
        if q.is_empty() || out.iter().any(|existing: &String| existing.eq_ignore_ascii_case(q)) {
            continue;
        }
        out.push(q.to_string());
        if out.len() >= FILE_SEARCH_HISTORY_LIMIT {
            break;
        }
    }
    out
}

fn load_file_search_history(engine: &ClipIslandEngine) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(file_search_history_path(engine)) else {
        return Vec::new();
    };
    let Ok(items) = serde_json::from_str::<Vec<String>>(&text) else {
        return Vec::new();
    };
    normalize_file_search_history(items)
}

fn remember_file_search_query(rt: &mut AppRuntime, query: &str) {
    let before = rt.file_search_history.clone();
    push_file_search_history(&mut rt.file_search_history, query);
    if rt.file_search_history == before {
        return;
    }
    let path = file_search_history_path(&rt.engine);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(&rt.file_search_history) {
        let _ = std::fs::write(path, text);
    }
}

fn apply_file_search_history(rt: &mut AppRuntime, idx: usize) {
    let Some(query) = rt.file_search_history.get(idx).cloned() else {
        return;
    };
    rt.ui.search_query = query.clone();
    rt.ui.search_cursor = rt.ui.search_query.len();
    rt.ui.search_select_all = false;
    rt.ui.caret_visible = true;
    rt.ui.file_search_hits.clear();
    rt.ui.file_search_selected_index = 0;
    rt.ui.file_search_scroll_offset = 0;
    rt.ui.file_search_elapsed_ms = 0;
    remember_file_search_query(rt, &query);
    refresh_file_search_view(rt);
    render_and_present(rt);
}

fn d2d_rect_contains(rect: &D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom
}

fn file_search_history_rows(
    ui: &IslandUiModel,
    history: &[String],
    paused: bool,
    fs: bool,
) -> Option<(D2D_RECT_F, Vec<D2D_RECT_F>)> {
    if !ui.is_files_view()
        || !ui.file_search_status.running
        || !ui.search_query.trim().is_empty()
        || history.is_empty()
    {
        return None;
    }
    let (ew, _) = ui.expanded_size();
    let (left, right, top) = if ui.is_horizontal() {
        (314.0, 634.0, 40.0)
    } else {
        let tb = ui.toolbar_top_y(paused, fs);
        (12.0, ew - 72.0, tb + 38.0)
    };
    let count = history.len().min(FILE_SEARCH_HISTORY_LIMIT);
    let pad_y = 6.0;
    let header_h = 18.0;
    let row_h = 30.0;
    let bottom = top + pad_y + header_h + count as f32 * row_h + pad_y;
    let panel = D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    };
    let mut rows = Vec::with_capacity(count);
    for i in 0..count {
        let row_top = top + pad_y + header_h + i as f32 * row_h;
        rows.push(D2D_RECT_F {
            left: left + 6.0,
            top: row_top,
            right: right - 6.0,
            bottom: row_top + row_h,
        });
    }
    Some((panel, rows))
}

fn refresh_file_search_view(rt: &mut AppRuntime) {
    let cfg = rt.engine.config().file_search.clone();
    let query = rt.ui.search_query.trim().to_string();
    let need_status = !rt.ui.file_search_status.running;
    if need_status {
        ensure_file_search_client(rt).request_status();
    }
    if query.is_empty() {
        rt.ui.file_search_seq = rt.ui.file_search_seq.wrapping_add(1);
        rt.ui.file_search_hits.clear();
        rt.ui.file_search_selected_index = 0;
        rt.ui.file_search_scroll_offset = 0;
        rt.ui.file_search_elapsed_ms = 0;
        return;
    }
    rt.ui.file_search_seq = rt.ui.file_search_seq.wrapping_add(1);
    let seq = rt.ui.file_search_seq;
    let client = ensure_file_search_client(rt);
    client.request_query(seq, query, cfg.max_results, cfg.filter_noise);
}

fn schedule_file_search_debounced(rt: &mut AppRuntime) {
    if rt.ui.search_query.trim().is_empty() {
        unsafe {
            let _ = KillTimer(rt.hwnd, TIMER_FILE_SEARCH_DEBOUNCE);
        }
        refresh_file_search_view(rt);
        return;
    }
    if !rt.ui.file_search_status.running {
        ensure_file_search_client(rt).request_status();
    }
    unsafe {
        let _ = SetTimer(
            rt.hwnd,
            TIMER_FILE_SEARCH_DEBOUNCE,
            FILE_SEARCH_DEBOUNCE_MS,
            None,
        );
    }
}

fn is_previewable_image_ext(ext: &str) -> bool {
    matches!(
        ext,
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" | "ico"
    )
}

fn is_previewable_text_ext(ext: &str, name_lower: &str) -> bool {
    matches!(
        ext,
        "txt"
            | "md"
            | "markdown"
            | "rs"
            | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "py"
            | "go"
            | "java"
            | "kt"
            | "c"
            | "cc"
            | "cpp"
            | "h"
            | "hpp"
            | "cs"
            | "json"
            | "toml"
            | "yaml"
            | "yml"
            | "xml"
            | "html"
            | "htm"
            | "css"
            | "scss"
            | "sql"
            | "sh"
            | "bash"
            | "bat"
            | "cmd"
            | "ps1"
            | "ini"
            | "cfg"
            | "conf"
            | "log"
            | "csv"
            | "env"
            | "gitignore"
            | "editorconfig"
            | "vue"
            | "svelte"
    ) || matches!(
        name_lower,
        "readme" | "license" | "makefile" | "dockerfile" | ".gitignore" | ".env"
    )
}

fn file_preview_bmp_key(path: &str) -> String {
    format!("file:{path}")
}

fn load_file_preview_info(path_str: &str, is_dir_hint: bool) -> FilePreviewInfo {
    const MAX_PREVIEW_IMG_BYTES: u64 = 8 * 1024 * 1024;
    const MAX_PREVIEW_TEXT_BYTES: u64 = 4096;
    const MAX_DIR_ENTRIES: usize = 12;

    let path = PathBuf::from(path_str);
    let mut info = FilePreviewInfo {
        path: path_str.to_string(),
        is_dir: is_dir_hint,
        is_image: false,
        size_bytes: None,
        modified_label: None,
        text_snippet: None,
        dir_entries: Vec::new(),
        dir_has_more: false,
        error: None,
    };

    let meta = match std::fs::metadata(&path) {
        Ok(m) => m,
        Err(e) => {
            info.error = Some(match e.kind() {
                std::io::ErrorKind::NotFound => "文件已被移动或删除".to_string(),
                std::io::ErrorKind::PermissionDenied => "无权限读取此项目".to_string(),
                _ => "无法读取文件详情".to_string(),
            });
            return info;
        }
    };

    info.is_dir = meta.is_dir();
    if let Ok(modified) = meta.modified() {
        let dt: chrono::DateTime<chrono::Local> = modified.into();
        info.modified_label = Some(dt.format("%Y-%m-%d %H:%M").to_string());
    }

    if info.is_dir {
        if let Ok(rd) = std::fs::read_dir(&path) {
            let mut entries: Vec<(String, bool)> = Vec::new();
            for entry in rd.flatten() {
                if entries.len() >= MAX_DIR_ENTRIES {
                    info.dir_has_more = true;
                    break;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                let child_is_dir = entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false);
                entries.push((name, child_is_dir));
            }
            entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
            info.dir_entries = entries;
        } else {
            info.error = Some("无权限列出目录内容".to_string());
        }
        return info;
    }

    let len = meta.len();
    info.size_bytes = Some(len);

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let name_lower = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if is_previewable_image_ext(&ext) && len > 0 && len <= MAX_PREVIEW_IMG_BYTES {
        info.is_image = true;
        return info;
    }

    if is_previewable_text_ext(&ext, &name_lower) && len > 0 {
        if let Ok(file) = std::fs::File::open(&path) {
            use std::io::Read;
            let mut buf = Vec::new();
            if file.take(MAX_PREVIEW_TEXT_BYTES).read_to_end(&mut buf).is_ok()
                && !buf.is_empty()
                && !buf.contains(&0)
            {
                let raw = String::from_utf8_lossy(&buf).replace("\r\n", "\n");
                let mut snippet: String = raw.lines().take(20).collect::<Vec<_>>().join("\n");
                if snippet.chars().count() > 1200 {
                    snippet = snippet.chars().take(1200).collect();
                    snippet.push('…');
                } else if len > MAX_PREVIEW_TEXT_BYTES || raw.lines().count() > 20 {
                    snippet.push_str("\n…");
                }
                if !snippet.trim().is_empty() {
                    info.text_snippet = Some(snippet);
                }
            }
        }
    }

    info
}

/// Enables the feature in a short `APP` borrow, then requests UAC/service installation with no
/// borrow held. `ShellExecuteW("runas")` dispatches nested messages (including mouse-up), so it
/// must never run inside an `APP.with` closure.
fn run_file_search_enable_deferred() {
    let prepared = APP.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return false;
        };
        let Some(ref mut rt) = *borrow else {
            return false;
        };
        let mut next_cfg = rt.engine.config().clone();
        if next_cfg.file_search.enabled {
            return true;
        }
        next_cfg.file_search.enabled = true;
        let protector = WindowsDpapiProtector;
        if rt.engine.update_config(next_cfg.clone(), &protector).is_err() {
            rt.ui.toast_message = Some("保存文件搜索设置失败，请重试".to_string());
            render_and_present(rt);
            return false;
        }
        refresh_settings_config(&next_cfg);
        true
    });
    if !prepared {
        return;
    }

    let launched = file_search_service::request_install_service_elevated();
    APP.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return;
        };
        let Some(ref mut rt) = *borrow else {
            return;
        };
        if launched {
            let client = ensure_file_search_client(rt);
            client.request_status();
            unsafe {
                let _ = SetTimer(rt.hwnd, TIMER_FILE_SEARCH_PROBE, 1800, None);
            }
            rt.ui.toast_message = Some("正在授权并启动全盘文件索引服务…".to_string());
        } else {
            rt.ui.toast_message = Some("已取消授权，可在设置中随时开启".to_string());
        }
        render_and_present(rt);
    });
}

/// Disables the feature and clears its UI state, then requests service removal outside any
/// `APP` borrow for the same re-entrancy reason as `run_file_search_enable_deferred`.
fn run_file_search_disable_deferred() {
    let prepared = APP.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return false;
        };
        let Some(ref mut rt) = *borrow else {
            return false;
        };
        let mut next_cfg = rt.engine.config().clone();
        if next_cfg.file_search.enabled {
            next_cfg.file_search.enabled = false;
            let protector = WindowsDpapiProtector;
            let _ = rt.engine.update_config(next_cfg.clone(), &protector);
            refresh_settings_config(&next_cfg);
        }
        rt.ui.file_search_hits.clear();
        rt.ui.file_search_selected_index = 0;
        rt.ui.file_search_scroll_offset = 0;
        rt.ui.file_search_status = Default::default();
        rt.file_preview_cache = None;
        rt.file_search_excluded_synced = false;
        update_file_search_status(rt.ui.file_search_status.clone());
        true
    });
    if !prepared {
        return;
    }

    let _ = file_search_service::request_uninstall_service_elevated();
    APP.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return;
        };
        let Some(ref mut rt) = *borrow else {
            return;
        };
        unsafe {
            let _ = SetTimer(rt.hwnd, TIMER_FILE_SEARCH_PROBE, 1800, None);
        }
        render_and_present(rt);
    });
}

/// Opens/reveals a file-search result after the `APP` borrow is gone. Shell activation can run
/// slow shell extensions or a DDE/UAC message loop, which previously caused `WM_LBUTTONUP`
/// to re-enter `APP` and panic.
fn run_file_search_open_deferred(path: &std::path::Path, reveal: bool) {
    if reveal {
        let _ = reveal_in_explorer(path);
        return;
    }
    let _ = open_shell_path(path);
    APP.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return;
        };
        if let Some(ref mut rt) = *borrow {
            collapse_to_pill(rt);
        }
    });
}

fn restart_results(rt: &mut AppRuntime) {
    rt.unified_files_for = None;
    unified::schedule(rt);
    rt.ui.file_search_seq = rt.ui.file_search_seq.wrapping_add(1);
    if unified::can_search_files(rt) {
        schedule_file_search_debounced(rt);
    }
    rt.trigger.set_interaction_locks(rt.ui.preview_pinned, unified::active(rt) || !rt.ui.search_query.is_empty());
    rt.ui.anim.scroll_visual_initialized = false;
    rt.ui.anim.sel_x_initialized = false;
    rt.ui.anim.clear_refill();
    match rt.ui.active_view {
        IslandView::Notifications => {
            rt.ui.notif_selected_index = 0;
            rt.ui.notif_scroll_offset = 0;
            rt.ui.anim.sel_y_initialized = false;
            refresh_notifications_view(rt);
        }
        IslandView::Shelf => {
            rt.ui.shelf_selected_index = 0;
            rt.ui.shelf_scroll_offset = 0;
            rt.ui.anim.sel_y_initialized = false;
            refresh_shelf_view(rt);
        }
        IslandView::Files => {
            rt.ui.file_search_selected_index = 0;
            rt.ui.file_search_scroll_offset = 0;
            rt.ui.anim.sel_y_initialized = false;
            rt.file_preview_cache = None;
            schedule_file_search_debounced(rt);
        }
        IslandView::Clipboard | IslandView::Calendar => {
            rt.ui.reset_results();
            refresh_list(rt);
        }
    }
}

fn load_more(rt: &mut AppRuntime, direction: isize) {
    if let Some(query) = rt.ui.next_page(direction) {
        if let Ok(page) = rt.engine.list(&query) {
            rt.ui.total_items = page.total;
            rt.ui.items.extend(page.items);
        }
    }
}

fn is_sensitive_locked(rt: &AppRuntime, item: &ClipboardItem) -> bool {
    item.sensitive
        && rt.engine.config().privacy.mask_by_default
        && !rt.ui.revealed_sensitive.contains(&item.id)
}

fn sync_preview_image_dims(rt: &mut AppRuntime, item: &ClipboardItem) {
    if item.item_type != ItemType::Image {
        rt.ui.preview_img_dims = None;
        return;
    }
    if let Some((_, w, h)) = rt.preview_bitmaps.get_cached(&item.id) {
        if w > 0 && h > 0 {
            rt.ui.preview_img_dims = Some((w, h));
            return;
        }
    }
    if let Some(dims) = IslandUiModel::extract_image_dims(&item.metadata_json) {
        rt.ui.preview_img_dims = Some(dims);
        return;
    }
    if let Some((_, w, h)) = rt.thumb_bitmaps.get_cached(&item.id) {
        if w > 0 && h > 0 {
            rt.ui.preview_img_dims = Some((w, h));
            return;
        }
    }
    rt.ui.preview_img_dims = None;
}

fn refresh_preview_data(rt: &mut AppRuntime) {
    if !rt.ui.preview_open {
        rt.ui.preview_text = None;
        rt.ui.preview_img_dims = None;
        rt.file_preview_cache = None;
        return;
    }
    if rt.ui.is_files_view() {
        rt.ui.preview_text = None;
        rt.ui.preview_img_dims = None;
        let Some(hit) = rt.ui.selected_file_hit().cloned() else {
            rt.file_preview_cache = None;
            return;
        };
        let needs_load = rt
            .file_preview_cache
            .as_ref()
            .map(|c| c.path.as_str())
            != Some(hit.path.as_str());
        if needs_load {
            let info = load_file_preview_info(&hit.path, hit.is_dir);
            if info.is_image {
                let key = file_preview_bmp_key(&info.path);
                if rt.preview_bitmaps.get_cached(&key).is_none() {
                    let img_path = PathBuf::from(&info.path);
                    rt.preview_decoder.request(&key, || {
                        let len = std::fs::metadata(&img_path).ok()?.len();
                        if len == 0 || len > 8 * 1024 * 1024 {
                            return None;
                        }
                        std::fs::read(&img_path).ok()
                    });
                }
            }
            rt.file_preview_cache = Some(info);
        }
        return;
    }
    if rt.ui.is_notifications_view() {
        rt.ui.preview_text = None;
        rt.ui.preview_img_dims = None;
        rt.file_preview_cache = None;
        return;
    }
    let Some(item) = rt.ui.preview_item().cloned() else {
        rt.ui.preview_text = None;
        rt.ui.preview_img_dims = None;
        return;
    };
    sync_preview_image_dims(rt, &item);
    if is_sensitive_locked(rt, &item) {
        rt.ui.preview_text = None;
        return;
    }

    let text = match item.item_type {
        ItemType::Text | ItemType::Rich => rt
            .engine
            .preview_text(&item.id)
            .map(|p| {
                if !p.truncated {
                    if let Some(col) = parse_color(&p.content) {
                        return format!(
                            "HEX  {}\nRGB  {}\nHSL  {}",
                            col.to_hex(),
                            col.to_rgb_string(),
                            col.to_hsl_string()
                        );
                    }
                    if let Some(pretty) = try_pretty_json(&p.content) {
                        return pretty;
                    }
                }
                if p.truncated {
                    format!(
                        "{}\n\n[前 {} 字 · {}]",
                        p.content,
                        p.char_count,
                        format_bytes(p.total_bytes)
                    )
                } else {
                    p.content
                }
            })
            .unwrap_or(item.preview),
        ItemType::Link => rt
            .engine
            .preview_link(&item.id)
            .map(|p| {
                let dom = extract_link_domain(&p.url).unwrap_or_default();
                let header = if dom.is_empty() {
                    String::new()
                } else {
                    format!("{dom}\n\n")
                };
                format!("{header}{}\n\n{}", p.url, p.markdown)
            })
            .unwrap_or(item.preview),
        ItemType::File => rt
            .engine
            .preview_files(&item.id)
            .map(|fp| {
                fp.files
                    .iter()
                    .map(|f| {
                        format!(
                            "{}{}\n{}  ({})",
                            f.name,
                            if f.exists { "" } else { " · 缺失" },
                            f.path,
                            format_bytes(f.size as usize)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n")
            })
            .unwrap_or(item.preview),
        ItemType::Image => extract_ocr_text(&item.metadata_json)
            .unwrap_or_else(|| format!("{} · {}", item.preview, format_bytes(item.size_bytes))),
    };
    rt.ui.preview_text = Some(text);
}

fn copy_selected_item(rt: &mut AppRuntime, plain_alt: bool) {
    let Some(item) = rt.ui.selected_item().cloned() else {
        return;
    };
    copy_with_policy(rt, item, plain_alt, !rt.ui.is_calendar_view());
}

fn copy_with_policy(rt: &mut AppRuntime, item: ClipboardItem, plain_alt: bool, allow_paste: bool) {
    let mut color_converted = false;
    let ok = match item.item_type {
        ItemType::Image => rt
            .engine
            .read_copy_image_png(&item.id)
            .map(|png| write_image_png(rt.hwnd, &rt.formats, &png))
            .unwrap_or(false),
        ItemType::File => {
            let paths: Vec<String> = item.files.iter().map(|f| f.path.clone()).collect();
            if plain_alt {
                write_plain_text(rt.hwnd, &rt.formats, &paths.join("\n"))
            } else {
                write_file_drop(rt.hwnd, &rt.formats, &paths)
            }
        }
        ItemType::Link => {
            if plain_alt {
                let md = rt
                    .engine
                    .preview_link(&item.id)
                    .map(|p| p.markdown)
                    .unwrap_or_else(|_| item.preview.clone());
                write_plain_text(rt.hwnd, &rt.formats, &md)
            } else {
                let url = item.link_url.clone().unwrap_or(item.preview.clone());
                write_plain_text(rt.hwnd, &rt.formats, &url)
            }
        }
        ItemType::Rich => {
            let Ok(plain) = rt.engine.read_copy_text(&item.id) else {
                rt.engine.record_error("MISSING_TEXT_BLOB");
                return;
            };
            if plain_alt {
                write_plain_text(rt.hwnd, &rt.formats, &plain)
            } else if let Ok(Some((ext, body))) = rt.engine.read_copy_rich(&item.id) {
                write_rich_text(rt.hwnd, &rt.formats, &plain, &ext, &body)
            } else {
                write_plain_text(rt.hwnd, &rt.formats, &plain)
            }
        }
        ItemType::Text => rt
            .engine
            .read_copy_text(&item.id)
            .map(|t| {
                if plain_alt {
                    if let Some(col) = parse_color(&t) {
                        color_converted = true;
                        let alt = col.alternate_format(&t);
                        return write_plain_text(rt.hwnd, &rt.formats, &alt);
                    }
                }
                write_plain_text(rt.hwnd, &rt.formats, &t)
            })
            .unwrap_or(false),
    };

    let msg = match (item.item_type, plain_alt) {
        _ if color_converted => "已转换色值",
        (ItemType::File, true) => "已复制路径",
        (ItemType::Link, true) => "已复制 Markdown",
        (ItemType::Rich, true) => "已复制纯文本",
        _ => "已复制",
    };
    finish_copy(rt, &item.id, ok, msg, allow_paste);
}

fn build_drag_payload(rt: &AppRuntime, item: &ClipboardItem) -> Option<DragPayload> {
    match item.item_type {
        ItemType::Image => {
            let png = rt.engine.read_copy_image_png(&item.id).ok()?;
            let dir = rt.engine.config().resolve_data_dir();
            let path = materialize_drag_image(&dir, &item.id, &png)?;
            Some(DragPayload::Image { path, png_bytes: png })
        }
        ItemType::File => {
            let paths: Vec<PathBuf> = item
                .files
                .iter()
                .map(|f| PathBuf::from(&f.path))
                .filter(|p| p.exists())
                .collect();
            if paths.is_empty() {
                None
            } else {
                Some(DragPayload::Files(paths))
            }
        }
        ItemType::Link => {
            let url = item.link_url.clone().unwrap_or_else(|| item.preview.clone());
            Some(DragPayload::Link(url))
        }
        ItemType::Text | ItemType::Rich => rt
            .engine
            .read_copy_text(&item.id)
            .ok()
            .map(DragPayload::Text),
    }
}

/// Briefly expands the compact 64x32 icon pill into a 156x32 macOS Live-Activity toast
/// for 1.4s (or pulses the hidden-mode blue edge bar for 0.85s), then smoothly retracts.
fn trigger_pill_toast(rt: &mut AppRuntime, message: &str) {
    if rt.ui.visibility == IslandVisibility::Pill && !should_show_collapsed_surface(rt) {
        return;
    }
    rt.ui.toast_message = Some(message.to_string());
    rt.ui.anim.toast_target = 1.0;
    let duration_ms = if rt.engine.config().trigger.show_icon {
        1400
    } else {
        850
    };
    unsafe {
        let _ = SetTimer(rt.hwnd, TIMER_TOAST_HIDE, duration_ms, None);
    }
    ensure_anim_timer(rt);
    render_and_present(rt);
}

fn delete_item_with_undo(rt: &mut AppRuntime, id: &str) {
    let deleted_pos = rt.ui.items.iter().position(|it| it.id == id);
    let prev_scroll = rt.ui.scroll_offset;
    let deleting_previewed =
        rt.ui.preview_open && rt.ui.preview_item().is_some_and(|item| item.id == id);
    if rt.engine.delete_with_undo(id).is_ok() {
        rt.ui.batch_selected.retain(|existing| existing != id);
        rt.ui.revealed_sensitive.remove(id);
        if deleting_previewed {
            rt.ui.preview_open = false;
            rt.ui.preview_pinned = false;
            rt.ui.preview_override_idx = None;
            rt.ui.preview_img_dims = None;
            rt.ui.anim.preview_target = 0.0;
            rt.trigger
                .set_interaction_locks(false, !rt.ui.search_query.is_empty());
        }
        rt.ui.undo_banner_active = true;
        rt.ui.toast_message = Some("已删除 1 条记录".into());
        refresh_list(rt);
        if let Some(pos) = deleted_pos {
            if rt.ui.scroll_offset == prev_scroll && pos < rt.ui.items.len() {
                rt.ui.anim.trigger_refill(pos);
            }
        }
        if rt.ui.needs_visual_settle() {
            ensure_anim_timer(rt);
        }
        render_and_present(rt);
        if crate::platform_win::settings_window::is_storage_tab_open() {
            sync_settings_clear_snapshot(rt, None);
        }
    }
}

fn trigger_undo_delete(rt: &mut AppRuntime) {
    if let Ok(Some(_)) = rt.engine.undo_last_delete() {
        rt.ui.undo_banner_active = false;
        rt.ui.toast_message = Some("已撤销删除".into());
        refresh_list(rt);
        if rt.ui.needs_visual_settle() {
            ensure_anim_timer(rt);
        }
        render_and_present(rt);
        if crate::platform_win::settings_window::is_storage_tab_open() {
            sync_settings_clear_snapshot(rt, None);
        }
    }
}

fn set_preview_open(rt: &mut AppRuntime, open: bool) {
    let was_open = rt.ui.preview_open;
    rt.ui.preview_override_idx = None;
    rt.ui.preview_open = open;
    if open && !was_open && rt.ui.anim.preview_t <= 0.01 {
        rt.ui.anim.reset_preview_motion();
    }
    if !open {
        rt.preview_pan_drag = None;
        rt.ui.reset_zoom_and_pan();
        rt.ui.preview_pinned = false;
        rt.ui.preview_img_dims = None;
        rt.ui.revealed_sensitive.clear();
        rt.trigger.set_interaction_locks(false, !rt.ui.search_query.is_empty());
    }
    rt.ui.anim.preview_target = if open { 1.0 } else { 0.0 };
    refresh_preview_data(rt);
    ensure_anim_timer(rt);
    render_and_present(rt);
}

/// Click-to-Preview adaptive image lightbox:
/// Single-clicking an Image card opens (or switches to) the adaptive lightbox; single-clicking the
/// already open image toggles it closed cleanly (while double-clicking copies/pastes it).
fn open_or_toggle_image_preview(rt: &mut AppRuntime, idx: usize) {
    if rt.ui.preview_open && rt.ui.selected_index == idx && rt.ui.preview_override_idx.is_none() {
        set_preview_open(rt, false);
    } else {
        rt.ui.selected_index = idx;
        rt.ui.reset_preview_transform();
        set_preview_open(rt, true);
    }
}

/// Returns the current image preview viewport `(img_l, img_t, img_w, img_h)` in island-local
/// logical DIPs alongside the effective rotated bitmap dimensions `(eff_w, eff_h)`.
fn preview_image_viewport_and_eff_dims(
    rt: &mut AppRuntime,
) -> Option<((f32, f32, f32, f32), (f32, f32))> {
    let (item_id, meta_json) = {
        let item = rt.ui.preview_item()?;
        if item.item_type != ItemType::Image || is_sensitive_locked(rt, item) {
            return None;
        }
        (item.id.clone(), item.metadata_json.clone())
    };
    let (rx, ry, pw, ph) = rt.ui.visual_preview_rect_logical();
    let pad = IslandUiModel::PREVIEW_IMG_PAD;
    let foot_h = IslandUiModel::PREVIEW_IMG_FOOTER_H;
    let img_l = rx + pad;
    let img_t = ry + pad;
    let img_w = (pw - pad * 2.0).max(24.0);
    let img_h = (ph - foot_h - pad * 1.5).max(24.0);
    let (bw, bh) = rt
        .ui
        .preview_img_dims
        .or_else(|| {
            rt.preview_bitmaps
                .get_cached(&item_id)
                .map(|(_, w, h)| (w, h))
        })
        .or_else(|| IslandUiModel::extract_image_dims(&meta_json))
        .unwrap_or((480, 320));
    let swapped = rt.ui.preview_rotation % 180 != 0;
    let eff_w = if swapped { bh } else { bw }.max(1) as f32;
    let eff_h = if swapped { bw } else { bh }.max(1) as f32;
    Some(((img_l, img_t, img_w, img_h), (eff_w, eff_h)))
}

fn sync_monitor_work_area(rt: &mut AppRuntime) -> f32 {
    use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let mr = rt.active_monitor;
    // The layered HWND stays on its old monitor until present(). Size the very first
    // frame for the destination and avoid querying the monitor on every VSync.
    let scale = match rt.monitor_scale {
        Some((rect, scale)) if rect == mr => scale,
        _ => unsafe {
            let monitor = MonitorFromPoint(
                POINT { x: mr.left + (mr.right - mr.left) / 2, y: mr.top + (mr.bottom - mr.top) / 2 },
                MONITOR_DEFAULTTONEAREST,
            );
            let (mut dx, mut dy) = (0, 0);
            if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() && dx > 0 {
                let scale = dx as f32 / 96.0;
                rt.monitor_scale = Some((mr, scale));
                scale
            } else {
                dpi_scale(rt.hwnd).max(0.5)
            }
        },
    };
    let w = (mr.right - mr.left) as f32 / scale;
    let h = (mr.bottom - mr.top) as f32 / scale;
    if w >= 640.0 && h >= 480.0 {
        rt.ui.monitor_work_w = w;
        rt.ui.monitor_work_h = h;
    }
    scale
}

/// Explicit destinations (file hotkey, drag target, calendar) bypass this preference.
fn open_home(rt: &mut AppRuntime, acquire_focus: bool) {
    if !rt.engine.config().hotkey.remember_view || rt.resume_search.is_some() {
        rt.ui.active_view = IslandView::Clipboard;
    }
    expand_island(rt, acquire_focus);
}

fn expand_island(rt: &mut AppRuntime, acquire_focus: bool) {
    let started = Instant::now();
    unsafe {
        let fg = GetForegroundWindow();
        if !fg.0.is_null() && fg != rt.hwnd {
            rt.prev_foreground = fg;
        }
        let _ = KillTimer(rt.hwnd, TIMER_TOAST_HIDE);
        let _ = KillTimer(rt.hwnd, TIMER_NOTIF_BANNER_HIDE);
        let _ = KillTimer(rt.hwnd, TIMER_AUTO_PASTE);
        rt.pending_paste = None;
        let _ = KillTimer(rt.hwnd, TIMER_IDLE_TRIM);
    }
    sync_monitor_work_area(rt);
    set_trigger_timer_active(rt, false);
    rt.drag_candidate = None;
    rt.ui.visibility = IslandVisibility::Expanded;
    sync_cursor_band_filter(rt);
    rt.ui.caret_visible = true;
    rt.ui.anim.expand_target = 1.0;
    rt.ui.anim.toast_target = 0.0;
    rt.ui.anim.toast_t = 0.0;
    rt.ui.anim.toast_vel = 0.0;
    rt.ui.anim.notif_banner_target = 0.0;
    rt.ui.anim.notif_banner_t = 0.0;
    rt.ui.anim.notif_banner_vel = 0.0;
    rt.ui.active_banner = None;
    rt.ui.anim.pill_hover_target = 0.0;
    rt.ui.anim.cue_target = 0.0;
    rt.ui.toast_message = None;
    rt.trigger.set_expanded_explicit(acquire_focus);
    if acquire_focus {
        rt.last_explicit_expand = Instant::now();
    }
    if !unified::resume(rt) { restart_results(rt); }
    set_caret_timer_active(rt, true);
    ensure_anim_timer(rt);
    // The VSync handler presents the first moving frame. Instant mode already rendered.
    sync_window_visibility_and_passthrough(rt);
    if acquire_focus {
        unsafe {
            let _ = SetForegroundWindow(rt.hwnd);
        }
    }
    rt.engine
        .record_trigger_latency(started.elapsed().as_millis() as u64);
}

/// Frees memory that is cheap to rebuild after the island has been collapsed for a while:
/// full-resolution preview bitmaps (up to ~32 MB each), SQLite page cache, and finally asks the
/// OS to trim the working set so idle footprint drops back to the baseline.
fn release_idle_memory(rt: &mut AppRuntime) {
    rt.preview_bitmaps.clear();
    rt.engine.release_idle_memory();
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

fn collapse_to_pill(rt: &mut AppRuntime) {
    rt.search_page = None;
    unsafe { let _ = KillTimer(rt.hwnd, TIMER_LOCAL_SEARCH); }
    rt.shelf_feedback = false;
    if rt.ui.is_files_view() && !rt.ui.search_query.trim().is_empty() {
        let query = rt.ui.search_query.clone();
        remember_file_search_query(rt, &query);
    }
    set_trigger_timer_active(rt, false);
    set_caret_timer_active(rt, false);
    rt.drag_candidate = None;
    rt.ui.drop_hover_active = false;
    rt.ui.active_tooltip = None;
    rt.ui.wheel_accum = 0;
    unsafe {
        let _ = KillTimer(rt.hwnd, TIMER_TOOLTIP);
        let _ = KillTimer(rt.hwnd, TIMER_FILE_SEARCH_DEBOUNCE);
    }
    rt.ui.visibility = IslandVisibility::Pill;
    sync_cursor_band_filter(rt);
    unsafe {
        let _ = SetTimer(rt.hwnd, TIMER_IDLE_TRIM, IDLE_TRIM_DELAY_MS, None);
    }
    rt.ui.revealed_sensitive.clear();
    rt.ui.search_clear();
    rt.ui.preview_text = None;
    rt.ui.preview_img_dims = None;
    rt.file_preview_cache = None;
    let instant = rt.ui.low_power || !rt.engine.config().performance.animations_enabled;
    if instant {
        rt.ui.anim.expand_t = 0.0;
        rt.ui.anim.preview_t = 0.0;
        sync_window_visibility_and_passthrough(rt);
    }
    rt.ui.preview_open = false;
    rt.ui.preview_pinned = false;
    rt.ui.preview_override_idx = None;
    rt.ui.hover = HoverTarget::None;
    rt.ui.clear_batch();
    rt.ui.anim.expand_target = 0.0;
    rt.ui.anim.preview_target = 0.0;
    rt.ui.anim.pill_hover_target = 0.0;
    rt.ui.anim.dwell_progress = 0.0;
    rt.ui.anim.cue_target = 0.0;
    rt.trigger.set_visibility(IslandVisibility::Pill);
    rt.trigger.set_interaction_locks(false, false);
    ensure_anim_timer(rt);
    if !rt.prev_foreground.0.is_null() {
        unsafe {
            let _ = SetForegroundWindow(rt.prev_foreground);
        }
    }
}

/// Returns an instant O(1) PerfSnapshot on the UI thread (zero recursive directory walks)
/// and spawns a quick background thread to refresh exact blob/thumb disk bytes asynchronously.
fn fast_perf_snapshot_and_schedule(rt: &AppRuntime) -> clipisland_core::model::PerfSnapshot {
    let (ws, handles) = query_process_metrics();
    let perf = rt
        .engine
        .perf_snapshot_fast(ws, handles, rt.cached_blob_bytes, rt.cached_thumb_bytes);
    let (blobs_dir, thumbs_dir) = rt.engine.storage_dirs();
    let hwnd_raw = rt.hwnd.0 as isize;
    let _ = std::thread::Builder::new()
        .name("clipisland-disk-stats".into())
        .spawn(move || {
            let blob_bytes = clipisland_core::diagnostics::dir_size_bytes(&blobs_dir);
            let thumb_bytes = clipisland_core::diagnostics::dir_size_bytes(&thumbs_dir);
            if let Ok(mut guard) = async_disk_stats_slot().lock() {
                *guard = Some((blob_bytes, thumb_bytes));
            }
            unsafe {
                let _ = PostMessageW(
                    HWND(hwnd_raw as *mut _),
                    WM_PERF_STATS_READY,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });
    perf
}

fn open_settings_from_runtime(rt: &AppRuntime) {
    open_settings_tab_from_runtime(rt, false);
}

fn open_settings_tab_from_runtime(rt: &AppRuntime, open_about: bool) {
    let perf = fast_perf_snapshot_and_schedule(rt);
    open_settings_window(
        rt.hwnd,
        rt.engine.config().clone(),
        perf,
        rt.hotkey_status,
        rt.update_state.clone(),
        open_about,
    );
}

fn open_storage_settings_from_runtime(rt: &AppRuntime) {
    let perf = fast_perf_snapshot_and_schedule(rt);
    open_storage_settings(
        rt.hwnd,
        rt.engine.config().clone(),
        perf,
        rt.hotkey_status,
        rt.update_state.clone(),
    );
    sync_settings_clear_snapshot(rt, None);
}

fn build_clear_storage_snapshot(
    rt: &AppRuntime,
    feedback: Option<String>,
) -> ClearStorageSnapshot {
    let draft = peek_clear_draft_filter();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let midnight_ms = local_today_midnight_ms();
    let core_filter = draft.to_core_filter(now_ms, midnight_ms);
    let preview = rt.engine.preview_clear(&core_filter).unwrap_or_default();
    let sources = rt
        .engine
        .list_source_app_stats(&core_filter)
        .unwrap_or_default();
    let all_preview = rt
        .engine
        .preview_clear(&ClearFilter {
            include_protected: true,
            ..Default::default()
        })
        .unwrap_or_default();
    ClearStorageSnapshot {
        preview,
        sources,
        total_items: all_preview.match_count,
        total_bytes: all_preview.estimated_bytes,
        feedback,
    }
}

fn sync_settings_clear_snapshot(rt: &AppRuntime, feedback: Option<String>) {
    let snap = build_clear_storage_snapshot(rt, feedback);
    update_clear_storage_snapshot(snap);
}

/// Executes a composable clipboard clear, clears Windows system clipboard when the newest or
/// sensitive entries were removed, invalidates D2D caches, and refreshes both Island & Settings.
fn execute_clipboard_clear(rt: &mut AppRuntime, filter: ClearFilter) -> Option<String> {
    let Ok(res) = rt.engine.clear_by_filter(&filter) else {
        return None;
    };
    let deleted = res.report.deleted_ids.len();
    if deleted == 0 {
        sync_settings_clear_snapshot(rt, None);
        return None;
    }

    let cleared_sys_cb = if res.cleared_latest || filter.type_filter == ClearTypeFilter::Sensitive {
        clear_system_clipboard(rt.hwnd, &rt.formats)
    } else {
        false
    };

    rt.thumb_bitmaps.clear();
    rt.preview_bitmaps.clear();
    rt.preview_decoder.clear_in_flight();
    rt.ui.batch_selected.clear();
    rt.ui.revealed_sensitive.clear();
    rt.ui.undo_banner_active = false;
    rt.ui.preview_open = false;
    rt.ui.preview_pinned = false;
    rt.ui.preview_override_idx = None;
    rt.ui.preview_img_dims = None;
    rt.ui.anim.preview_target = 0.0;
    rt.ui.anim.preview_t = 0.0;
    rt.ui.scroll_offset = 0;
    rt.ui.anim.scroll_visual = 0.0;
    rt.ui.anim.scroll_visual_initialized = false;
    rt.ui.hover = HoverTarget::None;
    rt.trigger
        .set_interaction_locks(false, !rt.ui.search_query.is_empty());
    refresh_list(rt);
    render_and_present(rt);

    let mut msg = format!("已清理 {} 条 · {}", deleted, format_bytes(res.estimated_bytes as usize));
    if res.protected_skipped > 0 {
        msg.push_str(&format!(" · 保留 {} 条置顶/收藏", res.protected_skipped));
    }
    if cleared_sys_cb {
        msg.push_str(" · 已清系统剪贴板");
    }
    if res.backup_created {
        msg.push_str(" · 已备份");
    }

    sync_settings_clear_snapshot(rt, Some(msg.clone()));
    trigger_pill_toast(rt, &format!("已清理 {} 条", deleted));
    Some(msg)
}

/// Executes a deferred Win32 modal popup menu or cross-window focus transfer AFTER releasing the `APP` `RefCell` borrow.
fn run_pending_popup_menu(menu: PendingPopupMenu) {
    if let PendingPopupMenu::ActivateNotification { notif, from_banner } = menu {
        run_activate_notification_deferred(&notif, from_banner);
        return;
    }
    APP.with(|slot| {
        if let Some(ref mut rt) = *slot.borrow_mut() {
            rt.popup_menu_active = true;
            set_trigger_timer_active(rt, false);
        }
    });
    match menu {
        PendingPopupMenu::SearchAll => unified::show(),
        PendingPopupMenu::ReadNote(id) => unified::open_note(&id, false),
        PendingPopupMenu::QuickNote => capture::show(),
        PendingPopupMenu::ClipboardClear => run_clipboard_clear_menu_deferred(),
        PendingPopupMenu::ClipboardContext { idx, anchor } => {
            run_clipboard_context_menu_deferred(idx, anchor)
        }
        PendingPopupMenu::CalendarTagMenu { day_key, anchor } => {
            run_calendar_tag_menu_deferred(&day_key, anchor)
        }
        PendingPopupMenu::ShelfContext(idx) => run_shelf_context_menu_deferred(idx),
        PendingPopupMenu::FileSearchContext(idx) => run_file_search_context_menu_deferred(idx),
        PendingPopupMenu::FileSearchEnable => run_file_search_enable_deferred(),
        PendingPopupMenu::FileSearchDisable => run_file_search_disable_deferred(),
        PendingPopupMenu::FileSearchOpen { path, reveal } => {
            run_file_search_open_deferred(&path, reveal)
        }
        PendingPopupMenu::NotifContext { idx, app_name } => {
            run_notif_context_menu_deferred(idx, &app_name)
        }
        PendingPopupMenu::ActivateNotification { .. } => {}
    }
    APP.with(|slot| {
        if let Some(ref mut rt) = *slot.borrow_mut() {
            rt.popup_menu_active = false;
            if rt.ui.hover != HoverTarget::None {
                rt.ui.hover = HoverTarget::None;
                render_and_present(rt);
            }
        }
    });
}

/// Right-click context menu for a notification card/row: one-click mute for the source app
/// (persisted to `notifications` filter config) or dismiss the single notification.
fn run_notif_context_menu_deferred(idx: usize, app_name: &str) {
    const CMD_MUTE_APP: usize = 0x790;
    const CMD_DISMISS_ONE: usize = 0x791;

    let snapshot = APP.with(|slot| {
        let borrow = slot.borrow();
        let rt = borrow.as_ref()?;
        Some((rt.hwnd, rt.ui.dark_mode))
    });
    let Some((hwnd, dark_mode)) = snapshot else {
        return;
    };

    let trimmed = app_name.trim();
    let can_mute = !trimmed.is_empty() && trimmed != "布吉岛" && trimmed != "布吉岛 · 日历复盘";
    let mute_label = format!("屏蔽「{trimmed}」的通知");
    let mut entries: Vec<MenuEntry<'_>> = Vec::with_capacity(2);
    if can_mute {
        entries.push(
            MenuEntry::action(CMD_MUTE_APP, &mute_label)
                .with_icon(KubaiIcon::Bell)
                .danger(),
        );
    }
    entries.push(MenuEntry::action(CMD_DISMISS_ONE, "忽略此条通知").with_icon(KubaiIcon::Trash));

    let cmd = show_popup_menu(hwnd, None, dark_mode, false, &entries);
    if cmd == 0 {
        return;
    }

    let mut updated_cfg: Option<AppConfig> = None;
    APP.with(|slot| {
        let Some(ref mut rt) = *slot.borrow_mut() else {
            return;
        };
        if cmd == CMD_MUTE_APP && can_mute {
            let mut next_cfg = rt.engine.config().clone();
            next_cfg.notifications.set_app_allowed(trimmed, false);
            let protector = WindowsDpapiProtector;
            if rt.engine.update_config(next_cfg.clone(), &protector).is_ok() {
                updated_cfg = Some(next_cfg);
                sync_notification_watcher(rt);
                trigger_pill_toast(rt, &format!("已屏蔽 {trimmed} 通知"));
            }
        } else if cmd == CMD_DISMISS_ONE {
            if let Some(notif) = rt.ui.notifications.get(idx).cloned() {
                if notif.is_group_header() {
                    rt.ui.expanded_notif_groups.remove(&notif.dedup_key());
                }
                rt.notif_feed.dismiss_ids(&notif.effective_ids());
                refresh_notifications_view(rt);
                render_and_present(rt);
            }
        }
    });
    if let Some(cfg) = updated_cfg {
        refresh_settings_config(&cfg);
    }
}

/// Direct2D popup menu for toggling context tags on a calendar day (`项目A` / `客户X` / `bug排查` / `发票资料` / `重点复盘`)
/// and optionally pushing that day's nightly context digest notification.
fn run_calendar_tag_menu_deferred(day_key: &str, anchor: Option<POINT>) {
    const CMD_TAG_BASE: usize = 0x760;
    const CMD_PUSH_DIGEST: usize = 0x780;

    let snapshot = APP.with(|slot| {
        let borrow = slot.borrow();
        let rt = borrow.as_ref()?;
        let tags = rt.engine.list_day_tags(day_key).unwrap_or_default();
        Some((rt.hwnd, rt.ui.dark_mode, tags))
    });
    let Some((hwnd, dark_mode, existing)) = snapshot else {
        return;
    };

    let mut entries: Vec<MenuEntry<'_>> = Vec::with_capacity(PRESET_DAY_TAGS.len() + 3);
    for (i, tag) in PRESET_DAY_TAGS.iter().enumerate() {
        let active = existing.iter().any(|t| t == tag);
        entries.push(
            MenuEntry::action(CMD_TAG_BASE + i, tag)
                .with_checked(active)
                .with_meta(if active { "已标记" } else { "" }),
        );
    }
    entries.push(MenuEntry::Separator);
    entries.push(
        MenuEntry::action(CMD_PUSH_DIGEST, "推送当日复盘通知").with_icon(KubaiIcon::Bell),
    );

    let cmd = show_popup_menu(hwnd, anchor, dark_mode, false, &entries);
    if cmd == 0 {
        return;
    }

    let mut tags_changed = false;
    APP.with(|slot| {
        let Some(ref mut rt) = *slot.borrow_mut() else {
            return;
        };
        if cmd == CMD_PUSH_DIGEST {
            if let Some((y, m, d)) = parse_day_key(day_key) {
                trigger_nightly_digest_notification(rt, y, m, d, true);
            }
        } else if cmd >= CMD_TAG_BASE && cmd < CMD_TAG_BASE + PRESET_DAY_TAGS.len() {
            let tag = PRESET_DAY_TAGS[cmd - CMD_TAG_BASE];
            if let Ok(added) = rt.engine.toggle_day_tag(day_key, tag) {
                tags_changed = true;
                refresh_calendar_data(rt);
                rt.ui.toast_message = Some(if added {
                    format!("已标记 #{tag}")
                } else {
                    format!("已移除 #{tag}")
                });
                render_and_present(rt);
            }
        }
    });
    if tags_changed {
        desktop_widgets::refresh_calendar_cards();
    }
}

/// Fast 60fps helper: returns friendly primary source app name, appending `+N` when a copy session
/// merged multiple source apps into the same history entry.
fn format_item_source_badge(item: &ClipboardItem) -> String {
    if item.metadata_json.contains("\"sources\"") {
        let sources = extract_merged_sources(&item.metadata_json, item.source_app.as_deref());
        if let Some(first) = sources.first() {
            let lead = friendly_app_name(Some(first.as_str()));
            if sources.len() > 1 {
                return format!("{lead} +{}", sources.len() - 1);
            }
            return lead;
        }
    }
    if item
        .source_app
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
    {
        friendly_app_name(item.source_app.as_deref())
    } else {
        "剪贴板".to_string()
    }
}

/// Returns true when a `File` history item's referenced files have all been moved or deleted.
#[inline]
fn is_broken_file_item(item: &ClipboardItem) -> bool {
    item.item_type == ItemType::File
        && !item.files.is_empty()
        && item.files.iter().all(|f| !f.exists)
}

/// Computes a clean screen anchor point beside the selected row/card for keyboard (`Ctrl+Enter`) Paste As menus.
fn compute_item_menu_anchor(rt: &AppRuntime, idx: usize) -> Option<POINT> {
    let sr = rt.last_panel_screen_rect;
    if sr.right <= sr.left || sr.bottom <= sr.top {
        return None;
    }
    let scale = rt.panel_scale;
    let vis = idx.saturating_sub(rt.ui.scroll_offset);
    let list_top_dip = IslandUiModel::HEADER_HEIGHT + IslandUiModel::FILTER_HEIGHT;
    let (ax, ay) = if rt.ui.is_horizontal() {
        let step = IslandUiModel::HORIZ_CARD_WIDTH + IslandUiModel::HORIZ_CARD_GAP;
        let lx = IslandUiModel::HORIZ_CARD_PAD_X + vis as f32 * step + 64.0;
        let ly = list_top_dip + 88.0;
        (sr.left + (lx * scale).round() as i32, sr.top + (ly * scale).round() as i32)
    } else {
        let ly = list_top_dip + vis as f32 * IslandUiModel::ROW_HEIGHT + 36.0;
        ((sr.left + sr.right) / 2, sr.top + (ly * scale).round() as i32)
    };
    Some(POINT {
        x: ax.clamp(sr.left + 24, (sr.right - 24).max(sr.left + 24)),
        y: ay.clamp(sr.top + 48, (sr.bottom - 24).max(sr.top + 48)),
    })
}

fn finish_copy(rt: &mut AppRuntime, item_id: &str, ok: bool, toast_copy: &str, allow_paste: bool) {
    if !ok {
        rt.engine.record_error("CLIPBOARD_WRITE_BUSY");
        rt.ui.toast_message = Some("剪贴板正忙，请重试".into());
        render_and_present(rt);
        return;
    }
    let _ = rt.engine.mark_used(item_id);
    if !rt.ui.preview_pinned {
        let target = rt.prev_foreground;
        let seq = super::clipboard::last_write_sequence();
        let foreground = unsafe { GetForegroundWindow() };
        let focus_ok = foreground == target || foreground == rt.hwnd;
        collapse_to_pill(rt);
        if allow_paste && focus_ok && rt.engine.config().hotkey.auto_paste && !target.0.is_null() && seq != 0 {
            rt.pending_paste = Some((target, seq));
            if unsafe { SetTimer(rt.hwnd, TIMER_AUTO_PASTE, 40, None) } != 0 {
                return;
            }
            rt.pending_paste = None;
        }
        trigger_pill_toast(rt, toast_copy);
    } else {
        rt.ui.toast_message = Some(toast_copy.into());
        render_and_present(rt);
    }
}

/// Direct2D "智能复制为 (Paste As)" context menu for any clipboard item (Right-Click or `Ctrl+Enter`).
/// Zero `RefCell` borrows are held while `show_popup_menu` runs its modal loop.
fn run_clipboard_context_menu_deferred(idx: usize, anchor: Option<POINT>) {
    const CMD_COPY_ONLY: usize = 0x72A;
    const CMD_COPY_PRIMARY: usize = 0x701;
    const CMD_COPY_PLAIN: usize = 0x702;
    const CMD_TEXT_CLEAN_WS: usize = 0x703;
    const CMD_TEXT_HALFWIDTH: usize = 0x704;
    const CMD_TEXT_MD_TABLE: usize = 0x705;
    const CMD_JSON_PRETTY: usize = 0x706;
    const CMD_JSON_MINIFY: usize = 0x707;
    const CMD_COLOR_HEX: usize = 0x708;
    const CMD_COLOR_RGB: usize = 0x709;
    const CMD_COLOR_HSL: usize = 0x70A;
    const CMD_LINK_MD: usize = 0x70B;
    const CMD_LINK_OPEN: usize = 0x70C;
    const CMD_PATH_POSIX: usize = 0x70D;
    const CMD_PATH_WSL: usize = 0x70E;
    const CMD_PATH_WIN: usize = 0x70F;
    const CMD_FILE_REVEAL: usize = 0x710;
    const CMD_STAGE_SHELF: usize = 0x711;
    const CMD_IMG_WHITE_BG: usize = 0x712;
    const CMD_IMG_JPEG_FILE: usize = 0x713;
    const CMD_IMG_OCR_TEXT: usize = 0x714;
    const CMD_IMG_EXPORT_PNG: usize = 0x715;
    const CMD_TOGGLE_PIN: usize = 0x716;
    const CMD_TOGGLE_FAV: usize = 0x717;
    const CMD_COPY_DIAG: usize = 0x718;
    const CMD_DELETE: usize = 0x719;
    const CMD_NOTE_NEW: usize = 0x71A;
    const CMD_NOTE_APPEND: usize = 0x71B;
    const CMD_NOTE_TODO: usize = 0x71C;
    const CMD_NOTE_DESKTOP: usize = 0x729;
    const CMD_NOTE_PICK: usize = 0x728;

    let snapshot = APP.with(|slot| {
        let borrow = slot.borrow();
        let rt = borrow.as_ref()?;
        let item = rt.ui.items.get(idx)?.clone();
        let locked = is_sensitive_locked(rt, &item);
        let plain_opt = if !locked
            && matches!(item.item_type, ItemType::Text | ItemType::Rich | ItemType::Link)
        {
            rt.engine.read_copy_text(&item.id).ok()
        } else {
            None
        };
        let html_opt = if !locked && item.item_type == ItemType::Rich {
            rt.engine
                .read_copy_rich(&item.id)
                .ok()
                .flatten()
                .and_then(|(ext, body)| (ext == "html").then_some(body))
        } else {
            None
        };
        let latest_note = (!locked)
            .then(|| capture::append_target(&rt.engine))
            .flatten();
        let auto_paste = !rt.ui.preview_pinned
            && rt.engine.config().hotkey.auto_paste
            && !rt.prev_foreground.0.is_null();
        Some((
            rt.hwnd,
            rt.ui.dark_mode,
            auto_paste,
            rt.prev_foreground,
            locked,
            item,
            plain_opt,
            html_opt,
            latest_note,
        ))
    });

    let Some((hwnd, dark_mode, auto_paste, target, locked, item, plain_opt, html_opt, latest_note)) =
        snapshot
    else {
        return;
    };

    let verb = if auto_paste { "粘贴" } else { "复制" };
    let target_name = if auto_paste { super::paste::target_name(target) } else { String::new() };
    let primary_lbl = if !target_name.is_empty() {
        format!("粘贴到 {target_name}")
    } else { match item.item_type {
        ItemType::Rich => format!("{verb}原富文本"),
        ItemType::Image => format!("{verb}原图"),
        ItemType::File => format!("{verb}文件引用"),
        ItemType::Link => format!("{verb}链接"),
        ItemType::Text => format!("{verb}原文"),
    }};
    let plain_str = plain_opt.as_deref().unwrap_or("");
    let can_table = !locked
        && matches!(item.item_type, ItemType::Text | ItemType::Rich)
        && can_convert_to_markdown_table(plain_str, html_opt.as_deref());
    let can_json = !locked
        && matches!(item.item_type, ItemType::Text | ItemType::Rich)
        && is_valid_json(plain_str);
    let parsed_col = if !locked && item.item_type == ItemType::Text {
        parse_color(plain_str)
    } else {
        None
    };
    let path_source: Option<String> = if item.item_type == ItemType::File && !item.files.is_empty() {
        Some(
            item.files
                .iter()
                .map(|f| f.path.clone())
                .collect::<Vec<_>>()
                .join("\n"),
        )
    } else if !locked && item.item_type == ItemType::Text && looks_like_file_path(plain_str) {
        Some(plain_str.to_string())
    } else {
        None
    };
    let broken_all = is_broken_file_item(&item);
    let has_any_existing_file = item.files.iter().any(|f| f.exists);
    let img_has_ocr = !locked && item.item_type == ItemType::Image && has_ocr_text(&item.metadata_json);

    let hex_meta = parsed_col.map(|c| c.to_hex()).unwrap_or_default();
    let rgb_meta = parsed_col.map(|c| c.to_rgb_string()).unwrap_or_default();
    let hsl_meta = parsed_col.map(|c| c.to_hsl_string()).unwrap_or_default();
    let fmt_summary = format_manifest_summary(&item.metadata_json)
        .unwrap_or_else(|| format!("{:?}", item.item_type));
    let merged_sources = extract_merged_sources(&item.metadata_json, item.source_app.as_deref());

    let mut entries: Vec<MenuEntry<'_>> = Vec::with_capacity(18);
    entries.push(
        MenuEntry::action(CMD_COPY_PRIMARY, &primary_lbl)
            .with_icon(KubaiIcon::Clipboard)
            .with_meta("Enter")
            .with_enabled(!(item.item_type == ItemType::File && broken_all)),
    );

    if auto_paste {
        entries.push(MenuEntry::action(CMD_COPY_ONLY, "仅复制")
            .with_icon(KubaiIcon::Clipboard)
            .with_enabled(!(item.item_type == ItemType::File && broken_all)));
    }
    if matches!(item.item_type, ItemType::Rich | ItemType::File) {
        let plain_lbl = if item.item_type == ItemType::File {
            "复制为纯路径文本"
        } else {
            "复制为纯文本（去格式）"
        };
        entries.push(
            MenuEntry::action(CMD_COPY_PLAIN, plain_lbl)
                .with_icon(KubaiIcon::AlignLeft)
                .with_meta(if auto_paste { "" } else { "Shift+Enter" }),
        );
    }

    if item.item_type == ItemType::Link {
        entries.push(
            MenuEntry::action(CMD_LINK_MD, "复制为 Markdown 链接")
                .with_icon(KubaiIcon::Code)
                .with_meta(if auto_paste { "" } else { "Shift+Enter" }),
        );
        entries.push(
            MenuEntry::action(CMD_LINK_OPEN, "在浏览器打开")
                .with_icon(KubaiIcon::Link)
                .with_meta("Ctrl+O"),
        );
    }

    entries.push(MenuEntry::Separator);
    entries.push(
        MenuEntry::action(
            CMD_TOGGLE_PIN,
            if item.pinned { "取消置顶" } else { "置顶" },
        )
        .with_icon(KubaiIcon::Pin)
        .with_meta("Ctrl+P"),
    );
    entries.push(
        MenuEntry::action(
            CMD_TOGGLE_FAV,
            if item.favorite { "取消收藏" } else { "收藏" },
        )
        .with_icon(KubaiIcon::Star)
        .with_meta("Ctrl+D"),
    );
    if !locked && matches!(item.item_type, ItemType::Text | ItemType::Rich) && !plain_str.is_empty() {
        entries.push(MenuEntry::Separator);
        entries.push(
            MenuEntry::action(CMD_TEXT_CLEAN_WS, "去首尾空白与多余空行")
                .with_icon(KubaiIcon::AlignLeft),
        );
        entries.push(
            MenuEntry::action(CMD_TEXT_HALFWIDTH, "全角转半角 · 统一引号")
                .with_icon(KubaiIcon::FileText),
        );
        if can_table {
            entries.push(
                MenuEntry::action(CMD_TEXT_MD_TABLE, "转为 Markdown 表格")
                    .with_icon(KubaiIcon::Code),
            );
        }
        if can_json {
            entries.push(
                MenuEntry::action(CMD_JSON_PRETTY, "格式化 JSON")
                    .with_icon(KubaiIcon::Braces),
            );
            entries.push(
                MenuEntry::action(CMD_JSON_MINIFY, "压缩单行 JSON")
                    .with_icon(KubaiIcon::Braces),
            );
        }
        if parsed_col.is_some() {
            entries.push(MenuEntry::Separator);
            entries.push(
                MenuEntry::action(CMD_COLOR_HEX, "复制 HEX")
                    .with_icon(KubaiIcon::Palette)
                    .with_meta(&hex_meta),
            );
            entries.push(
                MenuEntry::action(CMD_COLOR_RGB, "复制 RGB")
                    .with_icon(KubaiIcon::Palette)
                    .with_meta(&rgb_meta),
            );
            entries.push(
                MenuEntry::action(CMD_COLOR_HSL, "复制 HSL")
                    .with_icon(KubaiIcon::Palette)
                    .with_meta(&hsl_meta),
            );
        }
    }

    if path_source.is_some() {
        entries.push(MenuEntry::Separator);
        entries.push(
            MenuEntry::action(CMD_PATH_POSIX, "复制正斜杠路径 (C:/…)")
                .with_icon(KubaiIcon::Code),
        );
        entries.push(
            MenuEntry::action(CMD_PATH_WSL, "复制 WSL 路径 (/mnt/c/…)")
                .with_icon(KubaiIcon::Code),
        );
        entries.push(
            MenuEntry::action(CMD_PATH_WIN, "复制 Windows 路径 (C:\\…)")
                .with_icon(KubaiIcon::Folder),
        );
        if item.item_type == ItemType::File {
            entries.push(
                MenuEntry::action(CMD_FILE_REVEAL, "在资源管理器定位")
                    .with_icon(KubaiIcon::Folder)
                    .with_enabled(has_any_existing_file),
            );
            entries.push(
                MenuEntry::action(CMD_STAGE_SHELF, "放入中转站")
                    .with_icon(KubaiIcon::Inbox)
                    .with_enabled(has_any_existing_file),
            );
        }
    }

    if !locked && item.item_type == ItemType::Image {
        entries.push(MenuEntry::Separator);
        entries.push(
            MenuEntry::action(CMD_IMG_WHITE_BG, "复制白底图像（防黑边）")
                .with_icon(KubaiIcon::Image),
        );
        entries.push(
            MenuEntry::action(CMD_IMG_JPEG_FILE, "复制为压缩 JPG 文件")
                .with_icon(KubaiIcon::Image)
                .with_meta("86% · ≤2560px"),
        );
        if img_has_ocr {
            entries.push(
                MenuEntry::action(CMD_IMG_OCR_TEXT, "复制图中 OCR 文字")
                    .with_icon(KubaiIcon::FileText),
            );
        }
        entries.push(
            MenuEntry::action(CMD_IMG_EXPORT_PNG, "导出原图 PNG")
                .with_icon(KubaiIcon::HardDrive),
        );
        entries.push(
            MenuEntry::action(CMD_STAGE_SHELF, "放入中转站")
                .with_icon(KubaiIcon::Inbox),
        );
    }

    let note_source_text: Option<String> = if locked {
        None
    } else {
        match item.item_type {
            ItemType::Text | ItemType::Rich => plain_opt.clone(),
            ItemType::Link => plain_opt
                .clone()
                .or_else(|| item.link_url.clone())
                .or_else(|| Some(item.preview.clone())),
            ItemType::Image => extract_ocr_text(&item.metadata_json),
            ItemType::File => None,
        }
        .filter(|s| !s.trim().is_empty())
    };
    let append_label = latest_note
        .as_ref()
        .map(|(_, t)| format!("追加到「{}」", t.chars().take(12).collect::<String>()))
        .unwrap_or_default();
    let todo_converted = note_source_text
        .as_deref()
        .map(notes::split_lines_to_todos)
        .unwrap_or_default();
    let todo_lines = todo_converted.lines().count();
    let todo_meta = if todo_lines >= 2 {
        format!("拆成 {todo_lines} 条")
    } else {
        String::new()
    };

    if note_source_text.is_some() {
        entries.push(MenuEntry::Separator);
        entries.push(
            MenuEntry::action(CMD_NOTE_NEW, "新建便签").with_icon(KubaiIcon::FileText),
        );
        if latest_note.is_some() {
            entries.push(
                MenuEntry::action(CMD_NOTE_APPEND, &append_label)
                    .with_icon(KubaiIcon::FileText),
            );
            entries.push(
                MenuEntry::action(CMD_NOTE_PICK, "追加到其他便签…")
                    .with_icon(KubaiIcon::FileText),
            );
        }
        if !todo_converted.is_empty() {
            entries.push(
                MenuEntry::action(CMD_NOTE_TODO, "转为待办")
                    .with_icon(KubaiIcon::ListChecks)
                    .with_meta(&todo_meta),
            );
        }
        if !item.sensitive {
            let label = if item.item_type == ItemType::Image { "识别文字贴到桌面" } else { "贴到桌面" };
            entries.push(
                MenuEntry::action(CMD_NOTE_DESKTOP, label)
                    .with_icon(KubaiIcon::Pin)
                    .with_meta("便签"),
            );
        }
    }

    entries.push(MenuEntry::Separator);
    entries.push(
        MenuEntry::action(CMD_COPY_DIAG, "格式与来源诊断")
            .with_icon(KubaiIcon::Activity)
            .with_meta(&fmt_summary),
    );
    entries.push(MenuEntry::Separator);
    entries.push(
        MenuEntry::action(CMD_DELETE, "删除")
            .with_icon(KubaiIcon::Trash)
            .with_meta("Del")
            .danger(),
    );

    let selected_cmd = show_popup_menu(hwnd, anchor, dark_mode, false, &entries);
    if selected_cmd == 0 {
        return;
    }

    let append_target = if selected_cmd == CMD_NOTE_PICK {
        let Some(target) = capture::pick_target() else { return };
        Some(target)
    } else {
        latest_note.map(|(id, _)| id)
    };
    if selected_cmd == CMD_NOTE_TODO && todo_lines >= 2 {
        use windows::Win32::UI::WindowsAndMessaging::{
            MessageBoxW, IDOK, MB_ICONQUESTION, MB_OKCANCEL, MB_SETFOREGROUND, MB_TOPMOST,
        };
        let (total, preview) = notes::format_todo_confirm_preview(&todo_converted, 8);
        let msg = format!("将按行拆分为 {total} 条待办并新建便签：\n\n{preview}\n\n确认创建？");
        let text_w: Vec<u16> = msg.encode_utf16().chain(std::iter::once(0)).collect();
        let cap_w: Vec<u16> = "转为待办便签".encode_utf16().chain(std::iter::once(0)).collect();
        let res = unsafe {
            MessageBoxW(
                hwnd,
                PCWSTR(text_w.as_ptr()),
                PCWSTR(cap_w.as_ptr()),
                MB_OKCANCEL | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST,
            )
        };
        if res != IDOK {
            return;
        }
    }

    let mut synced_widget_cfg: Option<AppConfig> = None;
    APP.with(|slot| {
        let Some(ref mut rt) = *slot.borrow_mut() else {
            return;
        };
        match selected_cmd {
            CMD_COPY_PRIMARY => copy_with_policy(rt, item, false, auto_paste && target == rt.prev_foreground),
            CMD_COPY_ONLY => copy_with_policy(rt, item, false, false),
            CMD_COPY_PLAIN | CMD_LINK_MD => copy_with_policy(rt, item, true, false),
            CMD_LINK_OPEN => {
                let url = item.link_url.unwrap_or(item.preview);
                if open_url_in_browser(&url) {
                    collapse_to_pill(rt);
                    trigger_pill_toast(rt, "已打开链接");
                }
            }
            CMD_TEXT_CLEAN_WS => {
                let cleaned = clean_text_whitespace(plain_str);
                let ok = write_plain_text(rt.hwnd, &rt.formats, &cleaned);
                finish_copy(rt, &item.id, ok, "已复制净空文本", false);
            }
            CMD_TEXT_HALFWIDTH => {
                let norm = normalize_fullwidth_and_quotes(plain_str);
                let ok = write_plain_text(rt.hwnd, &rt.formats, &norm);
                finish_copy(rt, &item.id, ok, "已复制规范化文本", false);
            }
            CMD_TEXT_MD_TABLE => {
                if let Some(md) = convert_to_markdown_table(plain_str, html_opt.as_deref()) {
                    let ok = write_plain_text(rt.hwnd, &rt.formats, &md);
                    finish_copy(rt, &item.id, ok, "已复制 Markdown 表格", false);
                }
            }
            CMD_JSON_PRETTY => {
                if let Some(pretty) = try_pretty_json(plain_str) {
                    let ok = write_plain_text(rt.hwnd, &rt.formats, &pretty);
                    finish_copy(rt, &item.id, ok, "已复制格式化 JSON", false);
                }
            }
            CMD_JSON_MINIFY => {
                if let Some(mini) = try_minify_json(plain_str) {
                    let ok = write_plain_text(rt.hwnd, &rt.formats, &mini);
                    finish_copy(rt, &item.id, ok, "已复制单行 JSON", false);
                }
            }
            CMD_COLOR_HEX => {
                if let Some(c) = parsed_col {
                    let s = c.to_hex();
                    let ok = write_plain_text(rt.hwnd, &rt.formats, &s);
                    finish_copy(rt, &item.id, ok, "已复制 HEX", false);
                }
            }
            CMD_COLOR_RGB => {
                if let Some(c) = parsed_col {
                    let s = c.to_rgb_string();
                    let ok = write_plain_text(rt.hwnd, &rt.formats, &s);
                    finish_copy(rt, &item.id, ok, "已复制 RGB", false);
                }
            }
            CMD_COLOR_HSL => {
                if let Some(c) = parsed_col {
                    let s = c.to_hsl_string();
                    let ok = write_plain_text(rt.hwnd, &rt.formats, &s);
                    finish_copy(rt, &item.id, ok, "已复制 HSL", false);
                }
            }
            CMD_PATH_POSIX => {
                if let Some(ref src) = path_source {
                    let converted = convert_path_style(src, PathStyle::PosixSlash);
                    let ok = write_plain_text(rt.hwnd, &rt.formats, &converted);
                    finish_copy(rt, &item.id, ok, "已复制正斜杠路径", false);
                }
            }
            CMD_PATH_WSL => {
                if let Some(ref src) = path_source {
                    let converted = convert_path_style(src, PathStyle::WslMount);
                    let ok = write_plain_text(rt.hwnd, &rt.formats, &converted);
                    finish_copy(rt, &item.id, ok, "已复制 WSL 路径", false);
                }
            }
            CMD_PATH_WIN => {
                if let Some(ref src) = path_source {
                    let converted = convert_path_style(src, PathStyle::WindowsBackslash);
                    let ok = write_plain_text(rt.hwnd, &rt.formats, &converted);
                    finish_copy(rt, &item.id, ok, "已复制 Windows 路径", false);
                }
            }
            CMD_FILE_REVEAL => {
                if let Some(f) = item.files.iter().find(|f| f.exists) {
                    let _ = reveal_in_explorer(&PathBuf::from(&f.path));
                }
            }
            CMD_STAGE_SHELF => {
                let now_ms = chrono::Utc::now().timestamp_millis();
                let mut paths = Vec::new();
                if item.item_type == ItemType::File {
                    for f in &item.files {
                        let p = PathBuf::from(&f.path);
                        if p.exists() {
                            paths.push(p);
                        }
                    }
                } else if item.item_type == ItemType::Image {
                    if let Ok(png) = rt.engine.read_copy_image_png(&item.id) {
                        let dir = rt.engine.config().resolve_data_dir();
                        if let Some(p) = materialize_drag_image(&dir, &item.id, &png) {
                            paths.push(p);
                        }
                    }
                }
                if stage_files(rt, paths, now_ms) > 0 {
                    render_and_present(rt);
                }
            }
            CMD_IMG_WHITE_BG => {
                let ok = rt
                    .engine
                    .read_copy_image_png(&item.id)
                    .and_then(|png| flatten_png_onto_white_png(&png, None))
                    .map(|white_png| write_image_png(rt.hwnd, &rt.formats, &white_png))
                    .unwrap_or(false);
                finish_copy(rt, &item.id, ok, "已复制白底图像", false);
            }
            CMD_IMG_JPEG_FILE => {
                if let Ok(jpg_path) = rt.engine.save_image_jpeg_to_exports(&item.id, 86, Some(2560))
                {
                    let path_str = jpg_path.to_string_lossy().to_string();
                    let ok = write_file_drop(rt.hwnd, &rt.formats, &[path_str]);
                    finish_copy(rt, &item.id, ok, "已复制压缩 JPG", false);
                } else {
                    rt.ui.toast_message = Some("JPG 压缩失败".into());
                    render_and_present(rt);
                }
            }
            CMD_IMG_OCR_TEXT => {
                if let Some(ocr) = extract_ocr_text(&item.metadata_json) {
                    let ok = write_plain_text(rt.hwnd, &rt.formats, &ocr);
                    finish_copy(rt, &item.id, ok, "已复制 OCR 文字", false);
                }
            }
            CMD_IMG_EXPORT_PNG => {
                if let Ok(dest) = rt.engine.save_image_to_exports(&item.id) {
                    let _ = reveal_in_explorer(&dest);
                    rt.ui.toast_message = Some("已导出 PNG 原图".into());
                    render_and_present(rt);
                }
            }
            CMD_TOGGLE_PIN => {
                let _ = rt.engine.set_pinned(&item.id, !item.pinned);
                refresh_list(rt);
                render_and_present(rt);
            }
            CMD_TOGGLE_FAV => {
                let _ = rt.engine.set_favorite(&item.id, !item.favorite);
                refresh_list(rt);
                render_and_present(rt);
            }
            CMD_COPY_DIAG => {
                let srcs = if merged_sources.is_empty() {
                    "未知来源".to_string()
                } else {
                    merged_sources
                        .iter()
                        .map(|s| friendly_app_name(Some(s.as_str())))
                        .collect::<Vec<_>>()
                        .join(" + ")
                };
                let health = rt.engine.capture_reliability_summary().summary_line();
                let report = format!(
                    "类型: {:?} · 大小: {}\n来源会话: {}\n捕获格式清单: {}\n{}",
                    item.item_type,
                    format_bytes(item.size_bytes),
                    srcs,
                    fmt_summary,
                    health
                );
                let _ = write_plain_text(rt.hwnd, &rt.formats, &report);
                rt.ui.toast_message = Some(format!("已复制诊断 · {fmt_summary}"));
                render_and_present(rt);
            }
            CMD_DELETE => {
                delete_item_with_undo(rt, &item.id);
            }
            CMD_NOTE_DESKTOP if !item.sensitive => {
                if let Some(text) = note_source_text.as_deref() {
                    match pin_clip_in_rt(rt, &item.id, text) {
                        Ok(cfg) => {
                            synced_widget_cfg = Some(cfg);
                            trigger_pill_toast(rt, "已贴到桌面");
                        }
                        Err(msg) => trigger_pill_toast(rt, &msg),
                    }
                    sync_notes_view_if_open(rt, None);
                }
            }
            CMD_NOTE_NEW => {
                if let Some(ref text) = note_source_text {
                    match rt.engine.create_note("", text, Some(&item.id)) {
                        Ok(_) => {
                            sync_notes_view_if_open(rt, None);
                            trigger_pill_toast(rt, "已发到新便签");
                        }
                        Err(clipisland_core::model::CoreError::InvalidArgument(msg)) =>
                            trigger_pill_toast(rt, &msg),
                        Err(_) => trigger_pill_toast(rt, "创建便签失败"),
                    }
                }
            }
            CMD_NOTE_APPEND | CMD_NOTE_PICK => {
                if let (Some(ref text), Some(ref target_id)) = (&note_source_text, &append_target)
                {
                    match rt.engine.append_to_note(target_id, text) {
                        Ok(updated) => {
                            capture::remember_target(&rt.engine, target_id);
                            synced_widget_cfg =
                                sync_note_to_desktop_cards_in_rt(rt, &updated.id, None, &updated.body);
                            sync_notes_view_if_open(rt, None);
                            trigger_pill_toast(rt, "已追加到便签");
                        }
                        Err(clipisland_core::model::CoreError::InvalidArgument(msg)) =>
                            trigger_pill_toast(rt, &format!("未追加：{msg}")),
                        Err(_) => trigger_pill_toast(rt, "追加便签失败"),
                    }
                }
            }
            CMD_NOTE_TODO => {
                if !todo_converted.is_empty() {
                    if todo_converted.chars().nth(notes::NOTE_MAX_BODY_CHARS).is_some() {
                        trigger_pill_toast(rt, "待办内容过长，请分批转换");
                    } else if rt.engine.create_note("", &todo_converted, Some(&item.id)).is_ok() {
                        sync_notes_view_if_open(rt, None);
                        let msg = if todo_lines >= 2 {
                            format!("已拆分为 {todo_lines} 条待办便签")
                        } else {
                            "已转为待办便签".to_string()
                        };
                        trigger_pill_toast(rt, &msg);
                    } else {
                        trigger_pill_toast(rt, "创建待办失败");
                    }
                }
            }
            _ => {}
        }
    });
    if let Some(cfg) = synced_widget_cfg {
        desktop_widgets::sync(&cfg);
    }
}

/// Shows a native Win32 popup menu for high-frequency clipboard quick-clearing.
/// Safely splits data snapshot, modal `TrackPopupMenu` (zero borrows held), and action execution.
fn run_clipboard_clear_menu_deferred() {
    const CMD_CLEAR_CURRENT: usize = 0x601;
    const CMD_CLEAR_LAST_HOUR: usize = 0x602;
    const CMD_CLEAR_TODAY: usize = 0x603;
    const CMD_CLEAR_OLDER_7D: usize = 0x604;
    const CMD_CLEAR_IMAGES: usize = 0x605;
    const CMD_CLEAR_ALL_CONFIRM: usize = 0x606;
    const CMD_OPEN_PRECISION: usize = 0x607;
    const CMD_CLEAR_BROKEN_FILES: usize = 0x608;
    const CMD_SHOW_CAPTURE_HEALTH: usize = 0x609;

    let prepared = APP.with(|slot| {
        let borrow = slot.borrow();
        let rt = borrow.as_ref()?;
        let now_ms = chrono::Utc::now().timestamp_millis();
        let midnight_ms = local_today_midnight_ms();

        let kw = rt.ui.search_query.trim();
        let has_current_ctx = (rt.ui.active_filter != FilterTab::All
            && rt.ui.active_filter != FilterTab::Favorite)
            || !kw.is_empty();
        let current_filter = if has_current_ctx && rt.ui.active_filter != FilterTab::Favorite {
            let type_filter = match rt.ui.active_filter {
                FilterTab::Text => ClearTypeFilter::Text,
                FilterTab::Image => ClearTypeFilter::Image,
                FilterTab::Link => ClearTypeFilter::Link,
                FilterTab::File => ClearTypeFilter::File,
                FilterTab::All | FilterTab::Favorite => ClearTypeFilter::All,
            };
            Some(ClearFilter {
                type_filter,
                keyword: if kw.is_empty() { None } else { Some(kw.to_string()) },
                include_protected: false,
                ..Default::default()
            })
        } else {
            None
        };

        let make_time_filter = |preset: ClearTimePreset| {
            let (from_ts_ms, to_ts_ms) = preset.to_bounds(now_ms, midnight_ms);
            ClearFilter {
                from_ts_ms,
                to_ts_ms,
                include_protected: false,
                ..Default::default()
            }
        };
        let f_1h = make_time_filter(ClearTimePreset::LastHour);
        let f_today = make_time_filter(ClearTimePreset::Today);
        let f_7d = make_time_filter(ClearTimePreset::OlderThan7Days);
        let f_img = ClearFilter {
            type_filter: ClearTypeFilter::Image,
            include_protected: false,
            ..Default::default()
        };
        let f_all = ClearFilter {
            include_protected: false,
            ..Default::default()
        };

        let p_cur = current_filter
            .as_ref()
            .and_then(|f| rt.engine.preview_clear(f).ok());
        let p_1h = rt.engine.preview_clear(&f_1h).unwrap_or_default();
        let p_today = rt.engine.preview_clear(&f_today).unwrap_or_default();
        let p_7d = rt.engine.preview_clear(&f_7d).unwrap_or_default();
        let p_img = rt.engine.preview_clear(&f_img).unwrap_or_default();
        let p_all = rt.engine.preview_clear(&f_all).unwrap_or_default();
        let broken_files = rt.engine.count_broken_file_items();
        let diag_summary = rt.engine.capture_reliability_summary();
        let ctx_name = if !kw.is_empty() {
            "搜索结果".to_string()
        } else {
            format!("「{}」", rt.ui.active_filter.label())
        };
        Some((
            rt.hwnd,
            rt.ui.dark_mode,
            ctx_name,
            current_filter,
            f_1h,
            f_today,
            f_7d,
            f_img,
            f_all,
            p_cur,
            p_1h,
            p_today,
            p_7d,
            p_img,
            p_all,
            broken_files,
            diag_summary,
        ))
    });

    let Some((
        hwnd,
        dark_mode,
        ctx_name,
        current_filter,
        f_1h,
        f_today,
        f_7d,
        f_img,
        f_all,
        p_cur,
        p_1h,
        p_today,
        p_7d,
        p_img,
        p_all,
        broken_files,
        diag_summary,
    )) = prepared
    else {
        return;
    };

    let cur_lbl = format!("清理{ctx_name}");
    let cur_meta = p_cur
        .as_ref()
        .map(|pc| {
            if pc.match_count > 0 {
                format!(
                    "{} · {}",
                    pc.match_count,
                    format_bytes(pc.estimated_bytes as usize)
                )
            } else {
                "0".to_string()
            }
        })
        .unwrap_or_default();
    let m_1h = format!("{}", p_1h.match_count);
    let m_today = format!("{}", p_today.match_count);
    let m_7d = format!("{}", p_7d.match_count);
    let m_img = if p_img.match_count > 0 {
        format!(
            "{} · {}",
            p_img.match_count,
            format_bytes(p_img.estimated_bytes as usize)
        )
    } else {
        "0".to_string()
    };
    let m_broken = format!("{broken_files}");
    let m_diag = format!(
        "记录 {} · 合并 {} · 异常 {}",
        diag_summary.recorded, diag_summary.dedup_merged, diag_summary.failures
    );
    let m_all = if p_all.match_count > 0 {
        format!(
            "{} · {}",
            p_all.match_count,
            format_bytes(p_all.estimated_bytes as usize)
        )
    } else {
        "0".to_string()
    };
    let confirm_all = format!("再次点击清空 ({m_all})");

    let mut entries: Vec<MenuEntry<'_>> = Vec::with_capacity(13);
    if let Some(ref pc) = p_cur {
        entries.push(
            MenuEntry::action(CMD_CLEAR_CURRENT, &cur_lbl)
                .with_icon(KubaiIcon::Trash)
                .with_meta(&cur_meta)
                .with_enabled(pc.match_count > 0),
        );
        entries.push(MenuEntry::Separator);
    }
    entries.push(
        MenuEntry::action(CMD_CLEAR_LAST_HOUR, "近 1 小时")
            .with_icon(KubaiIcon::RotateCw)
            .with_meta(&m_1h)
            .with_enabled(p_1h.match_count > 0),
    );
    entries.push(
        MenuEntry::action(CMD_CLEAR_TODAY, "今天")
            .with_icon(KubaiIcon::RotateCw)
            .with_meta(&m_today)
            .with_enabled(p_today.match_count > 0),
    );
    entries.push(
        MenuEntry::action(CMD_CLEAR_OLDER_7D, "7 天前")
            .with_icon(KubaiIcon::RotateCw)
            .with_meta(&m_7d)
            .with_enabled(p_7d.match_count > 0),
    );
    entries.push(
        MenuEntry::action(CMD_CLEAR_IMAGES, "全部图片")
            .with_icon(KubaiIcon::Image)
            .with_meta(&m_img)
            .with_enabled(p_img.match_count > 0),
    );
    entries.push(
        MenuEntry::action(CMD_CLEAR_BROKEN_FILES, "失效文件引用")
            .with_icon(KubaiIcon::Folder)
            .with_meta(&m_broken)
            .with_enabled(broken_files > 0),
    );
    entries.push(MenuEntry::Separator);
    entries.push(
        MenuEntry::action(CMD_CLEAR_ALL_CONFIRM, "清空全部（保留收藏）")
            .with_icon(KubaiIcon::Trash)
            .with_meta(&m_all)
            .with_enabled(p_all.match_count > 0)
            .danger()
            .with_confirm(&confirm_all),
    );
    entries.push(MenuEntry::Separator);
    entries.push(
        MenuEntry::action(CMD_SHOW_CAPTURE_HEALTH, "捕获健康度")
            .with_icon(KubaiIcon::Activity)
            .with_meta(&m_diag),
    );
    entries.push(
        MenuEntry::action(CMD_OPEN_PRECISION, "精准清理…").with_icon(KubaiIcon::Settings),
    );

    let selected_cmd = show_popup_menu(hwnd, None, dark_mode, false, &entries);

    if selected_cmd == 0 {
        return;
    }

    APP.with(|slot| {
        if let Some(ref mut rt) = *slot.borrow_mut() {
            match selected_cmd {
                CMD_CLEAR_CURRENT => {
                    if let Some(f) = current_filter {
                        let _ = execute_clipboard_clear(rt, f);
                    }
                }
                CMD_CLEAR_LAST_HOUR => {
                    let _ = execute_clipboard_clear(rt, f_1h);
                }
                CMD_CLEAR_TODAY => {
                    let _ = execute_clipboard_clear(rt, f_today);
                }
                CMD_CLEAR_OLDER_7D => {
                    let _ = execute_clipboard_clear(rt, f_7d);
                }
                CMD_CLEAR_IMAGES => {
                    let _ = execute_clipboard_clear(rt, f_img);
                }
                CMD_CLEAR_BROKEN_FILES => {
                    if let Ok(rep) = rt.engine.clean_broken_file_items() {
                        let n = rep.deleted_ids.len();
                        refresh_list(rt);
                        sync_settings_clear_snapshot(rt, None);
                        rt.ui.toast_message = Some(format!("已清理 {n} 条失效文件引用"));
                        render_and_present(rt);
                    }
                }
                CMD_SHOW_CAPTURE_HEALTH => {
                    rt.ui.toast_message = Some(diag_summary.summary_line());
                    render_and_present(rt);
                }
                CMD_CLEAR_ALL_CONFIRM => {
                    let _ = execute_clipboard_clear(rt, f_all);
                }
                CMD_OPEN_PRECISION => {
                    open_storage_settings_from_runtime(rt);
                }
                _ => {}
            }
        }
    });
}

fn start_update_check(rt: &mut AppRuntime, silent: bool) {
    if matches!(
        rt.update_state,
        UpdateState::Checking | UpdateState::Downloading { .. } | UpdateState::Applying { .. }
    ) {
        return;
    }
    if !silent {
        rt.update_state = UpdateState::Checking;
        update_updater_state(rt.update_state.clone());
    }
    rt.updater.request_check(silent);
}

fn start_or_apply_update(rt: &mut AppRuntime) {
    match rt.update_state.clone() {
        UpdateState::Available(info) => {
            let staging_dir = rt.engine.config().resolve_data_dir().join("updates");
            rt.update_state = UpdateState::Downloading {
                version: info.version.clone(),
                downloaded: 0,
                total: info.asset_size,
            };
            update_updater_state(rt.update_state.clone());
            rt.updater.request_download(info, staging_dir);
        }
        UpdateState::ReadyToRestart {
            version,
            staged_exe,
        } => {
            perform_hot_swap(rt, version, staged_exe);
        }
        _ => {}
    }
}

fn perform_hot_swap(rt: &mut AppRuntime, version: String, staged_exe: PathBuf) {
    rt.update_state = UpdateState::Applying {
        version: version.clone(),
    };
    update_updater_state(rt.update_state.clone());
    let _ = rt.engine.create_backup();
    match apply_staged_update(&staged_exe) {
        Ok(()) => unsafe {
            PostQuitMessage(0);
        },
        Err(msg) => {
            rt.update_state = UpdateState::Error(msg);
            update_updater_state(rt.update_state.clone());
        }
    }
}

fn open_desktop_settings_from_runtime(_rt: &AppRuntime) {
    launch_desktop_settings(WidgetLaunch::List);
}

/// Saves a desktop-card detail edit back to its rightful target (fixed network card or user card).
pub(super) fn open_new_widget_detail_by_kind(kind: WidgetKind) {
    match kind {
        WidgetKind::Network => launch_desktop_settings(WidgetLaunch::EditNetwork),
        other => launch_desktop_settings(WidgetLaunch::NewCard(other)),
    }
}

pub(super) fn open_desktop_settings_from_anywhere() {
    launch_desktop_settings(WidgetLaunch::List);
}

fn launch_desktop_settings(launch: WidgetLaunch) {
    let args = APP.with(|slot| {
        slot.try_borrow().ok().and_then(|b| {
            b.as_ref().map(|rt| {
                let perf = fast_perf_snapshot_and_schedule(rt);
                (
                    rt.hwnd,
                    rt.engine.config().clone(),
                    perf,
                    rt.hotkey_status,
                    rt.update_state.clone(),
                )
            })
        })
    });
    if let Some((hwnd, config, perf, hotkey_status, update_state)) = args {
        open_desktop_widgets_settings(hwnd, config, perf, hotkey_status, update_state, launch);
    }
}

/// Opens the settings window's embedded detail view for an existing card id (fixed or user card).
pub(super) fn open_widget_detail_by_id(id: &str) {
    if id == clipisland_core::widgets::NETWORK_CARD_ID {
        launch_desktop_settings(WidgetLaunch::EditNetwork);
        return;
    }
    let idx = APP.with(|slot| {
        slot.try_borrow().ok().and_then(|b| {
            b.as_ref().and_then(|rt| {
                rt.engine
                    .config()
                    .desktop_widgets
                    .widgets
                    .iter()
                    .position(|w| w.id == id)
            })
        })
    });
    if let Some(i) = idx {
        launch_desktop_settings(WidgetLaunch::EditCard(i));
    }
}

fn build_notes_snapshot(
    rt: &AppRuntime,
    filter: NoteFilter,
    query: &str,
    feedback: Option<String>,
) -> notes_view::NotesSnapshot {
    let counts = rt.engine.note_counts().unwrap_or_default();
    let cards = &rt.engine.config().desktop_widgets;
    let desktop_note_ids: std::collections::HashSet<String> = cards.widgets.iter()
        .filter(|w| cards.enabled && w.kind.is_sticky_note() && w.visible && !w.note_id.is_empty())
        .map(|w| w.note_id.clone())
        .collect();
    if filter == NoteFilter::OpenTodos {
        let todos = rt.engine.list_open_todos(query).unwrap_or_default();
        return notes_view::NotesSnapshot {
            filter,
            query: query.to_string(),
            counts,
            items: Vec::new(),
            todos,
            desktop_note_ids,
            feedback,
        };
    }
    let items = rt
        .engine
        .list_notes(filter, query)
        .unwrap_or_default()
        .into_iter()
        .map(|n| {
            let display_title = n.display_title();
            let preview = n.preview(120);
            let (todo_done, todo_total) = n.todo_counts();
            let high_priority_todos = n.high_priority_open_todos();
            let on_desk = desktop_note_ids.contains(n.id.as_str());
            notes_view::NoteListItem {
                id: n.id,
                display_title,
                preview,
                body: n.body,
                pinned: n.pinned,
                todo_done,
                todo_total,
                high_priority_todos,
                has_source_clip: n.source_clipboard_id.is_some(),
                on_desktop: on_desk,
                updated_at: n.updated_at,
                deleted_at: n.deleted_at,
            }
        })
        .collect();
    notes_view::NotesSnapshot {
        filter,
        query: query.to_string(),
        counts,
        items,
        todos: Vec::new(),
        desktop_note_ids,
        feedback,
    }
}

fn sync_notes_view_if_open(rt: &AppRuntime, feedback: Option<String>) {
    if !notes_view::is_open() {
        return;
    }
    let (filter, query) = notes_view::current_query_state();
    let snap = build_notes_snapshot(rt, filter, &query, feedback);
    notes_view::update_snapshot(snap);
}

fn sync_note_to_desktop_cards_in_rt(
    rt: &mut AppRuntime,
    note_id: &str,
    new_title: Option<&str>,
    new_body: &str,
) -> Option<AppConfig> {
    let needs_update = rt
        .engine
        .config()
        .desktop_widgets
        .widgets
        .iter()
        .any(|w| {
            w.kind.is_sticky_note()
                && w.note_id == note_id
                && (w.body != new_body || new_title.is_some_and(|t| w.title != t))
        });
    if !needs_update {
        return None;
    }
    let mut cfg = rt.engine.config().clone();
    for w in &mut cfg.desktop_widgets.widgets {
        if w.kind.is_sticky_note() && w.note_id == note_id {
            if let Some(t) = new_title {
                w.title = t.to_string();
            }
            w.body = new_body.to_string();
        }
    }
    let protector = WindowsDpapiProtector;
    if rt.engine.update_config(cfg, &protector).is_ok() {
        let live = rt.engine.config().clone();
        refresh_settings_config(&live);
        Some(live)
    } else {
        rt.engine.record_error("CONFIG_SAVE_FAILED");
        None
    }
}

/// Persists a 500ms-debounced live draft from an active in-place sticky card editor straight to
/// SQLite without touching card z-order or tearing down the active editor.
pub(super) fn save_sticky_card_live(
    card_id: &str,
    note_id: &str,
    body: String,
    record_version: bool,
) -> bool {
    let mut ok = false;
    let h1 = clipisland_core::markdown::extract_h1_title(&body);
    APP.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return;
        };
        let Some(ref mut rt) = *borrow else {
            return;
        };
        let resolved_note_id = if !note_id.trim().is_empty() {
            note_id.to_string()
        } else {
            rt.engine
                .config()
                .desktop_widgets
                .widgets
                .iter()
                .find(|w| w.id == card_id && w.kind.is_sticky_note())
                .map(|w| w.note_id.clone())
                .unwrap_or_default()
        };
        if resolved_note_id.is_empty() {
            return;
        }
        let res = if record_version {
            rt.engine
                .save_note_content(&resolved_note_id, h1.as_deref(), &body)
        } else {
            rt.engine
                .save_note_content_live(&resolved_note_id, h1.as_deref(), &body)
        };
        if res.is_ok() {
            ok = true;
            sync_notes_view_if_open(rt, None);
        }
    });
    ok
}

/// Finalizes an in-place sticky card edit: persists the final body + synced `# Title` to SQLite
/// (recording at most one pre-edit version snapshot per session), updates the desktop card config,
/// and re-renders desktop widgets back to Markdown mode.
pub(super) fn commit_sticky_card_edit(
    card_id: &str,
    note_id: &str,
    body: String,
    record_version: bool,
) -> bool {
    let h1 = clipisland_core::markdown::extract_h1_title(&body);
    let mut updated: Option<AppConfig> = None;
    APP.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return;
        };
        let Some(ref mut rt) = *borrow else {
            return;
        };
        let resolved_note_id = if !note_id.trim().is_empty() {
            note_id.to_string()
        } else {
            rt.engine
                .config()
                .desktop_widgets
                .widgets
                .iter()
                .find(|w| w.id == card_id && w.kind.is_sticky_note())
                .map(|w| w.note_id.clone())
                .unwrap_or_default()
        };
        if !resolved_note_id.is_empty() {
            let _ = if record_version {
                rt.engine
                    .save_note_content(&resolved_note_id, h1.as_deref(), &body)
            } else {
                rt.engine
                    .save_note_content_live(&resolved_note_id, h1.as_deref(), &body)
            };
        }
        let mut cfg = rt.engine.config().clone();
        if let Some(w) = cfg
            .desktop_widgets
            .widgets
            .iter_mut()
            .find(|w| w.id == card_id)
        {
            w.body = body.clone();
            if let Some(ref title) = h1 {
                w.title = title.clone();
            }
        }
        let protector = WindowsDpapiProtector;
        match rt.engine.update_config(cfg, &protector) {
            Ok(()) => {
                let live = rt.engine.config().clone();
                refresh_settings_config(&live);
                sync_notes_view_if_open(rt, None);
                updated = Some(live);
            }
            Err(_) => {
                rt.engine.record_error("CONFIG_SAVE_FAILED");
            }
        }
    });
    if let Some(cfg) = updated {
        desktop_widgets::sync(&cfg);
        true
    } else {
        false
    }
}

/// Copies plain text to the Windows clipboard via the main island window's clipboard context.
pub(super) fn copy_text_to_clipboard(text: &str) -> bool {
    let args = APP.with(|slot| {
        slot.try_borrow()
            .ok()
            .and_then(|b| b.as_ref().map(|rt| (rt.hwnd, rt.formats)))
    });
    match args {
        Some((hwnd, formats)) => {
            crate::platform_win::clipboard::write_plain_text(hwnd, &formats, text)
        }
        None => false,
    }
}

/// Persists quick-swatch color changes on a sticky card while editing in-place without calling
/// `desktop_widgets::sync` (so the active in-place editor stays focused with zero z-order jitter).
pub(super) fn update_sticky_card_colors_live(
    card_id: &str,
    bg_hex: &str,
    text_hex: &str,
    accent_hex: &str,
) {
    APP.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return;
        };
        let Some(ref mut rt) = *borrow else {
            return;
        };
        let mut cfg = rt.engine.config().clone();
        if let Some(w) = cfg
            .desktop_widgets
            .widgets
            .iter_mut()
            .find(|w| w.id == card_id)
        {
            w.bg_color = bg_hex.to_string();
            w.text_color = text_hex.to_string();
            w.accent_color = accent_hex.to_string();
            let protector = WindowsDpapiProtector;
            if rt.engine.update_config(cfg, &protector).is_ok() {
                let live = rt.engine.config().clone();
                refresh_settings_config(&live);
            }
        }
    });
}

pub(super) fn open_notes_settings_from_anywhere() {
    let args = APP.with(|slot| {
        slot.try_borrow().ok().and_then(|b| {
            b.as_ref().map(|rt| {
                let perf = fast_perf_snapshot_and_schedule(rt);
                (
                    rt.hwnd,
                    rt.engine.config().clone(),
                    perf,
                    rt.hotkey_status,
                    rt.update_state.clone(),
                )
            })
        })
    });
    if let Some((hwnd, config, perf, hotkey_status, update_state)) = args {
        open_notes_settings(hwnd, config, perf, hotkey_status, update_state);
    }
}

/// Called on the same UI thread as the editor. The editor only advances its
/// baseline after SQLite confirms the write. Keep window refreshes asynchronous.
pub(super) fn save_notes_editor(
    note_id: &str,
    expected_body: &str,
    body: &str,
    record_version: bool,
    sync_desktop: bool,
) -> Result<(), &'static str> {
    const FAILED: &str = "保存失败，点完成重试";
    let h1 = clipisland_core::markdown::extract_h1_title(body);
    let config = APP.with(|slot| {
        let mut borrow = slot.try_borrow_mut().map_err(|_| FAILED)?;
        let rt = borrow.as_mut().ok_or(FAILED)?;
        let current = rt.engine.get_note(note_id).map_err(|_| FAILED)?.ok_or(FAILED)?;
        if current.deleted_at.is_some() {
            return Err("便签已删除，请复制草稿");
        }
        if current.body != expected_body && current.body != body {
            return Err("便签已变更，请复制草稿");
        }
        if current.body != body {
            let saved = if record_version {
                rt.engine.save_note_content(note_id, h1.as_deref(), body)
            } else {
                rt.engine.save_note_content_live(note_id, h1.as_deref(), body)
            };
            saved.map_err(|_| FAILED)?;
        }
        Ok(if sync_desktop {
            sync_note_to_desktop_cards_in_rt(rt, note_id, h1.as_deref(), body)
        } else {
            None
        })
    })?;
    if let Some(cfg) = config {
        desktop_widgets::sync(&cfg);
    }
    Ok(())
}

fn pin_clip_in_rt(rt: &mut AppRuntime, clip_id: &str, text: &str) -> Result<AppConfig, String> {
    // Only consider linked cards. A changed note is independent user data; never replace it.
    let body = DesktopWidgetConfig::normalize_body_newlines(text);
    let cards = &rt.engine.config().desktop_widgets.widgets;
    for card in cards.iter().filter(|w| w.kind.is_sticky_note() && w.body == body) {
        if let Ok(Some(note)) = rt.engine.get_note(&card.note_id) {
            if note.source_clipboard_id.as_deref() == Some(clip_id)
                && note.deleted_at.is_none() && note.body == body
            {
                return pin_note_in_rt(rt, &note);
            }
        }
    }
    if cards.len() >= MAX_DESKTOP_WIDGETS {
        return Err(format!("桌面卡已达上限 ({MAX_DESKTOP_WIDGETS})"));
    }
    let note = rt.engine.create_note("", &body, Some(clip_id)).map_err(|err| match err {
        clipisland_core::model::CoreError::InvalidArgument(msg) => msg,
        _ => "创建便签失败".to_owned(),
    })?;
    pin_note_in_rt(rt, &note).map_err(|_| "已保存到便签，未能显示到桌面".to_owned())
}

fn pin_note_in_rt(rt: &mut AppRuntime, note: &notes::Note) -> Result<AppConfig, String> {
    let mut cfg = rt.engine.config().clone();
    let dark = resolve_dark(&cfg);
    note.show_on_desktop(&mut cfg.desktop_widgets, dark).map_err(|err| match err {
        clipisland_core::model::CoreError::InvalidArgument(msg) => msg,
        _ => "无法显示便签".to_owned(),
    })?;
    rt.engine.update_config(cfg, &WindowsDpapiProtector).map_err(|_| {
        rt.engine.record_error("CONFIG_SAVE_FAILED");
        "保存桌面卡失败".to_owned()
    })?;
    let live = rt.engine.config().clone();
    refresh_settings_config(&live);
    Ok(live)
}

pub(super) fn pin_note_to_desktop(note_id: &str) -> Result<(), String> {
    let cfg = APP.with(|slot| -> Result<AppConfig, String> {
        let mut borrow = slot.try_borrow_mut().map_err(|_| "正在处理，请重试")?;
        let rt = borrow.as_mut().ok_or("便签不可用")?;
        let result = rt.engine.get_note(note_id).map_err(|_| "读取便签失败".to_owned())
            .and_then(|note| note.ok_or_else(|| "便签已移除".to_owned()))
            .and_then(|note| pin_note_in_rt(rt, &note));
        let feedback = match &result {
            Ok(_) => "已将整张便签贴到桌面".to_owned(),
            Err(msg) => msg.clone(),
        };
        sync_notes_view_if_open(rt, Some(feedback));
        result
    })?;
    desktop_widgets::sync(&cfg);
    Ok(())
}

fn handle_notes_commands() {
    for cmd in notes_view::drain_commands() {
        match cmd {
            notes_view::NotesCommand::Refresh { filter, query } => {
                APP.with(|slot| {
                    if let Ok(borrow) = slot.try_borrow() {
                        if let Some(ref rt) = *borrow {
                            let snap = build_notes_snapshot(rt, filter, &query, None);
                            notes_view::update_snapshot(snap);
                        }
                    }
                });
            }
            notes_view::NotesCommand::CreateNote => {
                let created_id = APP.with(|slot| {
                    let Ok(mut borrow) = slot.try_borrow_mut() else {
                        return None;
                    };
                    let rt = borrow.as_mut()?;
                    let Ok(note) = rt.engine.create_note("", "", None) else {
                        sync_notes_view_if_open(rt, Some("新建失败，请检查存储空间和便签数量".into()));
                        return None;
                    };
                    let snap = build_notes_snapshot(rt, NoteFilter::All, "", None);
                    notes_view::update_snapshot(snap);
                    Some(note.id)
                });
                if let Some(id) = created_id {
                    notes_view::select_and_edit_note(&id);
                }
            }
            notes_view::NotesCommand::TogglePinNote { note_id } => {
                APP.with(|slot| {
                    if let Ok(mut borrow) = slot.try_borrow_mut() {
                        if let Some(ref mut rt) = *borrow {
                            if let Ok(Some(pinned)) = rt.engine.toggle_note_pinned(&note_id) {
                                let msg = if pinned { "已置顶便签" } else { "已取消置顶" };
                                sync_notes_view_if_open(rt, Some(msg.to_string()));
                            }
                        }
                    }
                });
            }
            notes_view::NotesCommand::CopyNote { note_id } => {
                let body = APP.with(|slot| {
                    slot.try_borrow()
                        .ok()
                        .and_then(|b| b.as_ref().and_then(|rt| rt.engine.get_note(&note_id).ok().flatten()))
                        .map(|n| n.body)
                });
                if let Some(body) = body {
                    let ok = copy_text_to_clipboard(&body);
                    APP.with(|slot| {
                        if let Ok(borrow) = slot.try_borrow() {
                            if let Some(ref rt) = *borrow {
                                let msg = if ok { "已复制到剪贴板" } else { "复制失败" };
                                sync_notes_view_if_open(rt, Some(msg.to_string()));
                            }
                        }
                    });
                }
            }
            notes_view::NotesCommand::PinToDesktop { note_id } => {
                let _ = pin_note_to_desktop(&note_id);
            }
            notes_view::NotesCommand::TrashNote { note_id } => {
                let synced_cfg = APP.with(|slot| {
                    let mut borrow = slot.try_borrow_mut().ok()?;
                    let rt = borrow.as_mut()?;
                    if sticky_editor::is_editing_note(&note_id) {
                        sync_notes_view_if_open(rt, Some("请先完成桌面编辑".to_owned()));
                        return None;
                    }
                    let before = rt.engine.config().desktop_widgets.clone();
                    let message = match rt.engine.trash_note_and_detach(&note_id, &WindowsDpapiProtector) {
                        Ok(true) => "已移入回收站（保留 30 天）",
                        _ => "移入回收站失败，请重试",
                    };
                    sync_notes_view_if_open(rt, Some(message.to_owned()));
                    if rt.engine.config().desktop_widgets == before {
                        return None;
                    }
                    let live = rt.engine.config().clone();
                    refresh_settings_config(&live);
                    Some(live)
                });
                if let Some(cfg) = synced_cfg {
                    desktop_widgets::sync(&cfg);
                }
            }
            notes_view::NotesCommand::RestoreNote { note_id } => {
                APP.with(|slot| {
                    if let Ok(mut borrow) = slot.try_borrow_mut() {
                        if let Some(ref mut rt) = *borrow {
                            let _ = rt.engine.restore_note(&note_id);
                            sync_notes_view_if_open(rt, Some("已恢复便签".to_string()));
                        }
                    }
                });
            }
            notes_view::NotesCommand::DeleteForever { note_id } => {
                sticky_editor::discard_for_note(&note_id);
                APP.with(|slot| {
                    if let Ok(mut borrow) = slot.try_borrow_mut() {
                        if let Some(ref mut rt) = *borrow {
                            let _ = rt.engine.delete_note_forever(&note_id);
                            sync_notes_view_if_open(rt, Some("已彻底删除".to_string()));
                        }
                    }
                });
            }
            notes_view::NotesCommand::EmptyTrash => {
                APP.with(|slot| {
                    if let Ok(mut borrow) = slot.try_borrow_mut() {
                        if let Some(ref mut rt) = *borrow {
                            let n = rt.engine.empty_note_trash().unwrap_or(0);
                            sync_notes_view_if_open(rt, Some(format!("已清空回收站（{n} 条）")));
                        }
                    }
                });
            }
            notes_view::NotesCommand::ExportAllZip => {
                let exported = APP.with(|slot| {
                    let Ok(borrow) = slot.try_borrow() else {
                        return None;
                    };
                    let rt = borrow.as_ref()?;
                    match rt.engine.export_all_notes_zip() {
                        Ok((path, count)) => {
                            let msg = if count == 0 {
                                "暂无可导出的便签".to_string()
                            } else {
                                format!("已导出 {count} 条便签 (.zip)")
                            };
                            sync_notes_view_if_open(rt, Some(msg));
                            (count > 0).then_some(path)
                        }
                        Err(_) => {
                            sync_notes_view_if_open(rt, Some("导出 ZIP 失败".to_string()));
                            None
                        }
                    }
                });
                if let Some(path) = exported {
                    let _ = reveal_in_explorer(&path);
                }
            }
            notes_view::NotesCommand::ExportNoteMd { note_id } => {
                let exported = APP.with(|slot| {
                    let Ok(borrow) = slot.try_borrow() else {
                        return None;
                    };
                    let rt = borrow.as_ref()?;
                    match rt.engine.export_note_markdown(&note_id) {
                        Ok(path) => {
                            sync_notes_view_if_open(rt, Some("已导出 Markdown (.md)".to_string()));
                            Some(path)
                        }
                        Err(_) => {
                            sync_notes_view_if_open(rt, Some("导出 Markdown 失败".to_string()));
                            None
                        }
                    }
                });
                if let Some(path) = exported {
                    let _ = reveal_in_explorer(&path);
                }
            }
            notes_view::NotesCommand::LoadVersions { note_id } => {
                let snap = APP.with(|slot| {
                    let Ok(borrow) = slot.try_borrow() else {
                        return None;
                    };
                    let rt = borrow.as_ref()?;
                    let note = rt.engine.get_note(&note_id).ok().flatten()?;
                    let versions = rt
                        .engine
                        .list_note_versions(&note_id)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|v| {
                            let char_count = v.char_count();
                            let preview = v.preview(120);
                            notes_view::NoteVersionItem {
                                id: v.id,
                                saved_at: v.saved_at,
                                char_count,
                                preview,
                            }
                        })
                        .collect();
                    Some(notes_view::NoteVersionsSnapshot {
                        note_id: note.id.clone(),
                        note_title: note.display_title(),
                        versions,
                    })
                });
                if let Some(snap) = snap {
                    notes_view::update_versions(snap);
                }
            }
            notes_view::NotesCommand::RestoreVersion {
                note_id,
                version_id,
            } => {
                sticky_editor::discard_for_note(&note_id);
                let synced_cfg = APP.with(|slot| {
                    let Ok(mut borrow) = slot.try_borrow_mut() else {
                        return None;
                    };
                    let rt = borrow.as_mut()?;
                    match rt.engine.restore_note_version(&note_id, &version_id) {
                        Ok(restored) => {
                            let cfg = sync_note_to_desktop_cards_in_rt(
                                rt,
                                &restored.id,
                                Some(&restored.title),
                                &restored.body,
                            );
                            sync_notes_view_if_open(rt, Some("已恢复历史版本".to_string()));
                            cfg
                        }
                        Err(_) => {
                            sync_notes_view_if_open(rt, Some("恢复历史版本失败".to_string()));
                            None
                        }
                    }
                });
                if let Some(cfg) = synced_cfg {
                    desktop_widgets::sync(&cfg);
                }
            }
            notes_view::NotesCommand::ToggleTodoChecked { note_id, line_idx } => {
                sticky_editor::discard_for_note(&note_id);
                let synced_cfg = APP.with(|slot| {
                    let Ok(mut borrow) = slot.try_borrow_mut() else {
                        return None;
                    };
                    let rt = borrow.as_mut()?;
                    if let Ok(updated) = rt.engine.toggle_note_todo_checked(&note_id, line_idx) {
                        let cfg = sync_note_to_desktop_cards_in_rt(
                            rt,
                            &updated.id,
                            None,
                            &updated.body,
                        );
                        sync_notes_view_if_open(rt, Some("已完成 1 项待办".to_string()));
                        cfg
                    } else {
                        None
                    }
                });
                if let Some(cfg) = synced_cfg {
                    desktop_widgets::sync(&cfg);
                }
            }
            notes_view::NotesCommand::ToggleTodoPriority { note_id, line_idx } => {
                sticky_editor::discard_for_note(&note_id);
                let synced_cfg = APP.with(|slot| {
                    let Ok(mut borrow) = slot.try_borrow_mut() else {
                        return None;
                    };
                    let rt = borrow.as_mut()?;
                    if let Ok(updated) = rt.engine.toggle_note_todo_priority(&note_id, line_idx) {
                        let cfg = sync_note_to_desktop_cards_in_rt(
                            rt,
                            &updated.id,
                            None,
                            &updated.body,
                        );
                        sync_notes_view_if_open(rt, None);
                        cfg
                    } else {
                        None
                    }
                });
                if let Some(cfg) = synced_cfg {
                    desktop_widgets::sync(&cfg);
                }
            }
        }
    }
}

thread_local! {
    static PREVIEW_NET_IF: std::cell::RefCell<Option<i32>> = const { std::cell::RefCell::new(None) };
    static PREVIEW_SYS_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// While the settings detail view previews a network module, keeps the sampler running for it.
pub(super) fn set_widget_preview_net_demand(scope: Option<i32>) {
    PREVIEW_NET_IF.with(|s| *s.borrow_mut() = scope);
    APP.with(|slot| {
        if let Ok(slot_ref) = slot.try_borrow() {
            if let Some(ref rt) = *slot_ref {
                configure_net_monitor(rt);
            }
        }
    });
}

/// While the settings detail view previews a SystemMonitor card, keeps sys_monitor active.
pub(super) fn set_widget_preview_sys_demand(active: bool) {
    PREVIEW_SYS_ACTIVE.with(|c| c.set(active));
    APP.with(|slot| {
        if let Ok(slot_ref) = slot.try_borrow() {
            if let Some(ref rt) = *slot_ref {
                configure_net_monitor(rt);
            }
        }
    });
}

/// Forces an immediate async weather refresh for `city` (empty = auto IP locate).
pub(super) fn refresh_weather_city(city: &str) {
    APP.with(|slot| {
        if let Ok(slot_ref) = slot.try_borrow() {
            if let Some(ref rt) = *slot_ref {
                weather_monitor::refresh(city, rt.hwnd);
            }
        }
    });
}

fn compact_speed_short(bps: f64) -> String {
    let s = format_speed_rate(bps, SpeedUnit::Auto);
    s.replace(" MB/s", "M")
        .replace(" KB/s", "K")
        .replace(" GB/s", "G")
        .replace(" B/s", "B")
}

/// Formats the collapsed Dynamic Island pill's live telemetry readout according to `trigger.pill_mode`.
fn refresh_pill_live_telemetry(rt: &mut AppRuntime) -> bool {
    let trig = &rt.engine.config().trigger;
    if !trig.show_icon {
        return rt.ui.set_pill_live_text(None);
    }
    let effective_mode = match trig.pill_mode {
        IslandPillMode::Cycle => {
            let secs = chrono::Utc::now().timestamp().max(0) as u64;
            match (secs / 6) % 3 {
                0 => IslandPillMode::SysMonitor,
                1 => IslandPillMode::NetSpeed,
                _ => IslandPillMode::Weather,
            }
        }
        other => other,
    };

    let text = match effective_mode {
        IslandPillMode::Icon => None,
        IslandPillMode::SysMonitor => {
            let s = sys_monitor::snapshot();
            if s.has_sample {
                Some(format!("CPU {:.0}% · 内存 {:.0}%", s.cpu_percent.round(), s.mem_percent.round()))
            } else {
                Some("CPU — · 内存 —".to_string())
            }
        }
        IslandPillMode::NetSpeed => {
            let st = net_monitor::scope_stats(0);
            if st.has_sample {
                Some(format!("↓ {}  ↑ {}", compact_speed_short(st.rx_bps), compact_speed_short(st.tx_bps)))
            } else {
                Some("↓ 0B  ↑ 0B".to_string())
            }
        }
        IslandPillMode::Weather => {
            let city = rt
                .engine
                .config()
                .desktop_widgets
                .visible_weather_cities()
                .into_iter()
                .next()
                .unwrap_or_default();
            let w = weather_monitor::snapshot(&city, rt.hwnd);
            if w.ready {
                let loc = if w.city.is_empty() { "本地" } else { w.city.as_str() };
                Some(format!("{} {} {}", loc, w.condition_label, w.format_temp(false)))
            } else {
                Some("天气获取中…".to_string())
            }
        }
        IslandPillMode::Cycle => None,
    };
    rt.ui.set_pill_live_text(text)
}

/// Computes sampling demand across Network, SystemMonitor, and Weather monitors from
/// visible desktop cards, active settings preview, and the collapsed Dynamic Island pill mode.
fn configure_net_monitor(rt: &AppRuntime) {
    let cfg = rt.engine.config();
    let dw = &cfg.desktop_widgets;
    let nc = &dw.network_card;
    let pill_visible = cfg.trigger.show_icon;
    let pill_mode = cfg.trigger.pill_mode;

    if let Some(ref mon) = rt.net_monitor {
        let mut scopes: Vec<i32> = Vec::new();
        let mut min_interval_ms: u32 = 60_000;
        if dw.enabled && nc.visible {
            scopes.push(nc.net_if_index);
            min_interval_ms = nc.refresh_interval_ms;
        }
        if pill_visible && pill_mode.needs_net() {
            if !scopes.contains(&0) {
                scopes.push(0);
            }
            min_interval_ms = min_interval_ms.min(1_000);
        }
        if let Some(preview_scope) = PREVIEW_NET_IF.with(|s| *s.borrow()) {
            if !scopes.contains(&preview_scope) {
                scopes.push(preview_scope);
            }
            min_interval_ms = min_interval_ms.min(1_000);
        }
        let interval_ms = if scopes.is_empty() { 1_000 } else { min_interval_ms.clamp(500, 60_000) };
        let traffic = net_monitor::TrafficRule {
            mode: nc.traffic_mode,
            cycle_hours: nc.cycle_hours,
            reset_at: nc.traffic_reset_at,
        };
        let mut probe_scopes: Vec<i32> = Vec::new();
        if dw.enabled && nc.visible && (nc.show_info() || nc.show_probe()) {
            probe_scopes.push(nc.net_if_index);
        }
        if let Some(preview_scope) = PREVIEW_NET_IF.with(|s| *s.borrow()) {
            if !probe_scopes.contains(&preview_scope) {
                probe_scopes.push(preview_scope);
            }
        }
        mon.configure(scopes, probe_scopes, interval_ms, cfg.resolve_data_dir(), traffic);
    }

    // On-demand SystemMonitor (CPU / RAM / Disk / Uptime)
    let need_sys = dw.any_visible_system_monitor()
        || (pill_visible && pill_mode.needs_sys())
        || PREVIEW_SYS_ACTIVE.with(|c| c.get());
    sys_monitor::configure(need_sys, rt.hwnd, 1_000);

    // On-demand Weather cache hydration (20-min TTL, 0% idle CPU)
    let mut weather_cities = dw.visible_weather_cities();
    if pill_visible && pill_mode.needs_weather() && weather_cities.is_empty() {
        weather_cities.push(String::new());
    }
    for city in weather_cities {
        let _ = weather_monitor::snapshot(&city, rt.hwnd);
    }
}

/// Immediate "重新小计" action triggered from the card button or context menu.
pub(super) fn trigger_traffic_subtotal_reset(_id: &str) {
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let _ = apply_app_config_change(move |cfg| {
        cfg.desktop_widgets.network_card.traffic_reset_at = now_secs;
    });
    APP.with(|slot| {
        if let Ok(slot_ref) = slot.try_borrow() {
            if let Some(ref rt) = *slot_ref {
                if let Some(ref mon) = rt.net_monitor {
                    mon.reset_traffic_now();
                    configure_net_monitor(rt);
                }
            }
        }
    });
}

/// Persists dragged sticker positions on a text card.
pub(super) fn persist_widget_elements(id: &str, elements: Vec<WidgetElement>) -> bool {
    apply_app_config_change(move |cfg| {
        if let Some(w) = cfg.desktop_widgets.widgets.iter_mut().find(|w| w.id == id) {
            w.elements = elements;
        }
    })
}

/// Persists a desktop-widget change through `engine.update_config` (atomic config save),
/// refreshes the settings copy and re-syncs widget windows.
fn apply_app_config_change(change: impl FnOnce(&mut AppConfig)) -> bool {
    let mut updated: Option<AppConfig> = None;
    APP.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return;
        };
        let Some(ref mut rt) = *borrow else {
            return;
        };
        let mut cfg = rt.engine.config().clone();
        change(&mut cfg);
        let protector = WindowsDpapiProtector;
        match rt.engine.update_config(cfg, &protector) {
            Ok(()) => {
                let normalized = rt.engine.config().clone();
                refresh_settings_config(&normalized);
                sync_notes_view_if_open(rt, None);
                updated = Some(normalized);
            }
            Err(_) => {
                rt.engine.record_error("CONFIG_SAVE_FAILED");
            }
        }
    });
    if let Some(cfg) = updated {
        desktop_widgets::sync(&cfg);
        desktop_zones::sync(&cfg);
        APP.with(|slot| {
            if let Ok(borrow) = slot.try_borrow() {
                if let Some(ref rt) = *borrow {
                    configure_net_monitor(rt);
                }
            }
        });
        true
    } else {
        false
    }
}

pub(super) fn persist_widget_geometry(id: &str, x: i32, y: i32, width: i32, height: i32) -> bool {
    apply_app_config_change(move |cfg| {
        if id == clipisland_core::widgets::NETWORK_CARD_ID {
            let w = &mut cfg.desktop_widgets.network_card;
            w.x = x;
            w.y = y;
            w.width = width;
            w.height = height;
        } else if let Some(w) = cfg.desktop_widgets.widgets.iter_mut().find(|w| w.id == id) {
            w.x = x;
            w.y = y;
            w.width = width;
            w.height = height;
        }
    })
}

pub(super) fn update_desktop_widget(
    id: &str,
    change: impl FnOnce(&mut DesktopWidgetConfig),
) -> bool {
    apply_app_config_change(move |cfg| {
        if id == clipisland_core::widgets::NETWORK_CARD_ID {
            change(&mut cfg.desktop_widgets.network_card);
        } else if let Some(w) = cfg.desktop_widgets.widgets.iter_mut().find(|w| w.id == id) {
            change(w);
        }
    })
}

pub(super) fn remove_desktop_widget(id: &str) -> bool {
    apply_app_config_change(|cfg| {
        cfg.desktop_widgets.widgets.retain(|w| w.id != id);
    })
}

pub(super) fn resync_desktop_widgets() {
    let cfg = APP.with(|slot| {
        slot.try_borrow()
            .ok()
            .and_then(|b| b.as_ref().map(|rt| rt.engine.config().clone()))
    });
    if let Some(cfg) = cfg {
        desktop_widgets::sync(&cfg);
    }
}

pub(super) fn update_desktop_zone_config(zone: DesktopZoneConfig) {
    let _ = apply_app_config_change(|cfg| {
        if let Some(existing) = cfg.desktop_zones.zones.iter_mut().find(|z| z.id == zone.id) {
            *existing = zone;
        }
    });
}

pub(super) fn set_desktop_zone_overrides(pairs: Vec<(String, String)>) {
    let _ = apply_app_config_change(|cfg| {
        for (key, zid) in pairs {
            cfg.desktop_zones.manual_overrides.insert(key, zid);
        }
    });
}

pub(super) fn clear_desktop_zone_override(key: &str) {
    let _ = apply_app_config_change(|cfg| {
        cfg.desktop_zones.manual_overrides.remove(key);
    });
}

pub(super) fn reset_desktop_zones_layout() {
    let (l, t, r, b) = desktop_zones::primary_work_area();
    let _ = apply_app_config_change(|cfg| {
        cfg.desktop_zones.reset_default_layout();
        cfg.desktop_zones.layout_for_work_area(l, t, r, b);
    });
}

pub(super) fn set_all_desktop_zones_rolled_up(rolled_up: bool) {
    let _ = apply_app_config_change(|cfg| {
        cfg.desktop_zones.set_all_rolled_up(rolled_up);
    });
}

pub(super) fn add_custom_desktop_zone(title: String) {
    let _ = apply_app_config_change(|cfg| {
        let _ = cfg.desktop_zones.add_custom_zone(title);
    });
}

pub(super) fn remove_desktop_zone(zone_id: &str) {
    let _ = apply_app_config_change(|cfg| {
        let _ = cfg.desktop_zones.remove_zone(zone_id);
    });
}

fn read_clipboard_plain_text(hwnd: HWND) -> Option<String> {
    unsafe {
        if OpenClipboard(hwnd).is_err() {
            return None;
        }
        let result = (|| {
            let h = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
            let ptr = GlobalLock(HGLOBAL(h.0)) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while len < 512 && *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let text = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(HGLOBAL(h.0));
            Some(text)
        })();
        let _ = CloseClipboard();
        result
    }
}

pub(super) fn current_ui_dark_mode() -> bool {
    APP.with(|slot| {
        slot.try_borrow()
            .ok()
            .and_then(|b| b.as_ref().map(|rt| rt.ui.dark_mode))
    })
    .unwrap_or_else(crate::platform_win::dwm::is_system_dark_mode)
}

fn run_shelf_context_menu_deferred(idx: usize) {
    let prepared = APP.with(|slot| {
        let borrow = slot.borrow();
        let rt = borrow.as_ref()?;
        let item = rt.ui.shelf_items.get(idx)?;
        let paths = if rt.ui.shelf_marked.contains(&item.path) {
            rt.ui.shelf_scope().map(|it| it.path.clone()).collect()
        } else {
            vec![item.path.clone()]
        };
        Some((rt.hwnd, rt.ui.dark_mode, paths))
    });
    let Some((hwnd, dark_mode, paths)) = prepared else {
        return;
    };
    let Some(first) = paths.first() else { return };
    let multi = paths.len() > 1;
    let meta = if multi { format!("{} 项", paths.len()) } else { String::new() };

    const CMD_OPEN: usize = 0x501;
    const CMD_REVEAL: usize = 0x502;
    const CMD_COPY_FILE: usize = 0x503;
    const CMD_COPY_PATH: usize = 0x504;
    const CMD_REMOVE: usize = 0x505;
    let mut entries = Vec::new();
    if !multi {
        entries.push(MenuEntry::action(CMD_OPEN, "打开").with_icon(KubaiIcon::Eye));
        entries.push(MenuEntry::action(CMD_REVEAL, "定位文件").with_icon(KubaiIcon::Folder));
        entries.push(MenuEntry::Separator);
    }
    entries.extend([
        MenuEntry::action(CMD_COPY_FILE, "复制文件").with_icon(KubaiIcon::Clipboard).with_meta(&meta),
        MenuEntry::action(CMD_COPY_PATH, "复制路径").with_icon(KubaiIcon::Link).with_meta(&meta),
        MenuEntry::Separator,
        MenuEntry::action(CMD_REMOVE, "从中转站移除")
            .with_icon(KubaiIcon::Trash)
            .with_meta(&meta)
            .danger(),
    ]);
    let selected_cmd = show_popup_menu(hwnd, None, dark_mode, false, &entries);
    if selected_cmd == 0 {
        return;
    }
    if matches!(selected_cmd, CMD_OPEN | CMD_REVEAL) {
        run_file_search_open_deferred(first, selected_cmd == CMD_REVEAL);
        return;
    }

    APP.with(|slot| {
        if let Some(ref mut rt) = *slot.borrow_mut() {
            match selected_cmd {
                CMD_COPY_FILE => copy_shelf_paths_to_clipboard(rt, &paths),
                CMD_COPY_PATH => {
                    let p = paths.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>().join("\r\n");
                    if write_plain_text(rt.hwnd, &rt.formats, &p) {
                        collapse_to_pill(rt);
                        trigger_pill_toast(rt, "已复制路径");
                    }
                }
                CMD_REMOVE => {
                    remove_shelf_paths(rt, &paths);
                    render_and_present(rt);
                }
                _ => {}
            }
        }
    });
}

fn run_file_search_context_menu_deferred(idx: usize) {
    let prepared = APP.with(|slot| {
        let borrow = slot.borrow();
        let rt = borrow.as_ref()?;
        let hit = rt.ui.file_search_hits.get(idx)?.clone();
        Some((rt.hwnd, rt.ui.dark_mode, hit))
    });
    let Some((hwnd, dark_mode, hit)) = prepared else {
        return;
    };

    const CMD_OPEN: usize = 0x521;
    const CMD_REVEAL: usize = 0x522;
    const CMD_COPY_FILE: usize = 0x523;
    const CMD_COPY_PATH: usize = 0x524;
    const CMD_ADD_SHELF: usize = 0x525;
    let entries = [
        MenuEntry::action(CMD_OPEN, "打开").with_icon(KubaiIcon::Eye),
        MenuEntry::action(CMD_REVEAL, "定位文件").with_icon(KubaiIcon::Folder),
        MenuEntry::Separator,
        MenuEntry::action(CMD_COPY_FILE, "复制文件").with_icon(KubaiIcon::Clipboard),
        MenuEntry::action(CMD_COPY_PATH, "复制路径").with_icon(KubaiIcon::Link),
        MenuEntry::Separator,
        MenuEntry::action(CMD_ADD_SHELF, "放入中转站").with_icon(KubaiIcon::Inbox),
    ];
    let selected_cmd = show_popup_menu(hwnd, None, dark_mode, false, &entries);
    if selected_cmd == 0 {
        return;
    }

    let path = PathBuf::from(&hit.path);
    // Shell activation may pump nested messages. Run it with no `APP` borrow held, matching the
    // deferred handling used for the enable/disable UAC actions.
    if selected_cmd == CMD_OPEN {
        let _ = open_shell_path(&path);
        APP.with(|slot| {
            if let Some(ref mut rt) = *slot.borrow_mut() {
                collapse_to_pill(rt);
            }
        });
        return;
    }
    if selected_cmd == CMD_REVEAL {
        let _ = reveal_in_explorer(&path);
        return;
    }

    APP.with(|slot| {
        if let Some(ref mut rt) = *slot.borrow_mut() {
            match selected_cmd {
                CMD_COPY_FILE => copy_shelf_paths_to_clipboard(rt, &[path]),
                CMD_COPY_PATH => {
                    if write_plain_text(rt.hwnd, &rt.formats, &hit.path) {
                        collapse_to_pill(rt);
                        trigger_pill_toast(rt, "已复制路径");
                    }
                }
                CMD_ADD_SHELF => {
                    let now_ms = chrono::Utc::now().timestamp_millis();
                    stage_files(rt, vec![path], now_ms);
                    render_and_present(rt);
                }
                _ => {}
            }
        }
    });
}

pub(super) fn disable_hide_native_desktop_icons() {
    let _ = apply_app_config_change(|cfg| {
        cfg.desktop_zones.hide_native_icons = false;
    });
}

fn open_desktop_zones_settings_from_runtime(rt: &AppRuntime) {
    let perf = fast_perf_snapshot_and_schedule(rt);
    open_zones_settings_win(
        rt.hwnd,
        rt.engine.config().clone(),
        perf,
        rt.hotkey_status,
        rt.update_state.clone(),
    );
}

pub(super) fn open_desktop_zones_settings() {
    let args = APP.with(|slot| {
        slot.try_borrow().ok().and_then(|b| {
            b.as_ref().map(|rt| {
                let perf = fast_perf_snapshot_and_schedule(rt);
                (
                    rt.hwnd,
                    rt.engine.config().clone(),
                    perf,
                    rt.hotkey_status,
                    rt.update_state.clone(),
                )
            })
        })
    });
    if let Some((hwnd, config, perf, hotkey_status, update_state)) = args {
        open_zones_settings_win(hwnd, config, perf, hotkey_status, update_state);
    }
}

/// Live zero-polling snapshot for Desktop Calendar Cards (`WidgetKind::Calendar`).
pub(super) fn calendar_card_live_snapshot(
    view_year: i32,
    view_month: u32,
    sel_ymd: (i32, u32, u32),
) -> CalendarCardLive {
    let mut live = CalendarCardLive {
        view_year,
        view_month,
        sel_year: sel_ymd.0,
        sel_month: sel_ymd.1,
        sel_day: sel_ymd.2,
        ..Default::default()
    };
    APP.with(|slot| {
        let Ok(borrow) = slot.try_borrow() else {
            return;
        };
        let Some(ref rt) = *borrow else {
            return;
        };
        if let Ok(map) = rt.engine.calendar_month_summaries(view_year, view_month) {
            live.month_summaries = map;
        }
        if let Ok(digest) = rt.engine.calendar_day_digest(sel_ymd.0, sel_ymd.1, sel_ymd.2) {
            live.sel_total_count = digest.total_count;
            live.sel_tags = digest.tags;
            live.sel_narrative = digest.narrative;
        }
    });
    live
}

pub(super) fn calendar_day_tags_snapshot(day_key: &str) -> Vec<String> {
    APP.with(|slot| {
        slot.try_borrow()
            .ok()
            .and_then(|b| b.as_ref().and_then(|rt| rt.engine.list_day_tags(day_key).ok()))
            .unwrap_or_default()
    })
}

pub(super) fn toggle_calendar_day_tag_from_external(day_key: &str, tag: &str) {
    APP.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return;
        };
        let Some(ref mut rt) = *borrow else {
            return;
        };
        if rt.engine.toggle_day_tag(day_key, tag).is_ok() && rt.ui.is_calendar_view() {
            refresh_calendar_data(rt);
            render_and_present(rt);
        }
    });
}

pub(super) fn open_calendar_day_from_external(year: i32, month: u32, day: u32) {
    APP.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return;
        };
        let Some(ref mut rt) = *borrow else {
            return;
        };
        open_calendar_day_in_island(rt, year, month, day);
    });
}

/// Adds files into the Top File Drop Shelf from another component (such as a Desktop Zone menu).
pub(super) fn add_files_to_shelf_from_external(paths: Vec<PathBuf>) {
    APP.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return;
        };
        let Some(ref mut rt) = *borrow else {
            return;
        };
        let now_ms = chrono::Utc::now().timestamp_millis();
        if rt.ui.visibility != IslandVisibility::Expanded {
            rt.ui.active_view = IslandView::Shelf;
        }
        let added = stage_files(rt, paths, now_ms);
        if added > 0 {
            if rt.ui.visibility == IslandVisibility::Expanded {
                render_and_present(rt);
            } else {
                trigger_pill_toast(rt, &format!("已暂存 {added} 个文件"));
            }
        }
    });
}

fn is_key_down(vk: u16) -> bool {
    unsafe { (GetKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

/// Converts window-client physical coords into Island-local logical DIPs (subtracting shadow margin).
fn to_panel_coords(hwnd: HWND, lparam: LPARAM) -> (f32, f32) {
    // WM_DPICHANGED and SetWindowPos can interleave. Hit-test against the painted frame.
    let scale = APP.with(|slot| slot.try_borrow().ok().and_then(|s| s.as_ref().map(|rt| rt.panel_scale)))
        .unwrap_or_else(|| dpi_scale(hwnd));
    let lx = (lparam.0 & 0xFFFF) as i16 as f32 / scale - IslandUiModel::SHADOW_PAD_X as f32;
    let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale - IslandUiModel::SHADOW_PAD_TOP as f32;
    (lx, ly)
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CLIPBOARDUPDATE => {
            APP.with(|slot| {
                if let Some(rt) = slot.borrow_mut().as_mut() {
                    rt.capture.request(&mut rt.engine);
                }
            });
            LRESULT(0)
        }
        WM_CAPTURE_READY => {
            let mut committed = false;
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    if let Some(result) = rt.capture.receive(&mut rt.engine) {
                        match result.and_then(|capture| match capture {
                            Some(prepared) => rt.engine.commit_capture(prepared),
                            None => Ok(None),
                        }) {
                            Ok(Some(item)) => {
                                committed = true;
                                rt.ui.undo_banner_active = false;
                                if item.item_type == ItemType::Image
                                    && rt.engine.config().performance.ocr_enabled
                                {
                                    if let Ok(png) = rt.engine.read_copy_image_png(&item.id) {
                                        rt.ocr.enqueue(item.id.clone(), png);
                                    }
                                }
                                if rt.ui.visibility == IslandVisibility::Pill {
                                    let tag = match item.item_type {
                                        ItemType::Image => "已记录截图",
                                        ItemType::Link => "已记录链接",
                                        ItemType::File => "已记录文件",
                                        _ => "已记录",
                                    };
                                    trigger_pill_toast(rt, tag);
                                } else {
                                    if rt.ui.is_calendar_view() {
                                        refresh_calendar_data(rt);
                                    }
                                    let mut query = rt.ui.to_list_query();
                                    // Allow a newly inserted row without dropping the previous last selection.
                                    query.limit += 1;
                                    if let Ok(page) = rt.engine.list(&query) {
                                        rt.ui.replace_results(page.items, page.total);
                                        refresh_preview_data(rt);
                                    }
                                    render_and_present(rt);
                                }
                                if crate::platform_win::settings_window::is_storage_tab_open() {
                                    sync_settings_clear_snapshot(rt, None);
                                }
                            }
                            Ok(None) => {}
                            Err(_) => rt.engine.record_error("CAPTURE_FAILED"),
                        }
                    }
                }
            });
            if committed {
                desktop_widgets::refresh_calendar_cards();
            }
            LRESULT(0)
        }
        WM_OCR_READY => {
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    let mut updated = false;
                    while let Some(res) = rt.ocr.try_recv() {
                        if rt
                            .engine
                            .update_item_ocr_text(&res.item_id, &res.text)
                            .is_ok()
                        {
                            updated = true;
                        }
                    }
                    if updated && rt.ui.visibility == IslandVisibility::Expanded {
                        refresh_list(rt);
                        render_and_present(rt);
                    }
                }
            });
            LRESULT(0)
        }
        WM_PREVIEW_BMP_READY => {
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    let ready = rt.preview_decoder.drain_ready();
                    if !ready.is_empty() {
                        if let Some(ref d2d) = rt.d2d {
                            let d2d_rt: ID2D1RenderTarget = d2d.surface.rt.clone().into();
                            for decoded in ready {
                                rt.preview_bitmaps.insert_decoded(&d2d_rt, decoded);
                            }
                        }
                        if rt.ui.preview_open {
                            if let Some(item) = rt.ui.preview_item().cloned() {
                                sync_preview_image_dims(rt, &item);
                            }
                            if rt.ui.needs_visual_settle() {
                                ensure_anim_timer(rt);
                            }
                            render_and_present(rt);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_PERF_STATS_READY => {
            let disk = async_disk_stats_slot()
                .lock()
                .ok()
                .and_then(|mut g| g.take());
            if let Some((blob_bytes, thumb_bytes)) = disk {
                APP.with(|slot| {
                    if let Some(ref mut rt) = *slot.borrow_mut() {
                        rt.cached_blob_bytes = blob_bytes;
                        rt.cached_thumb_bytes = thumb_bytes;
                        let (ws, handles) = query_process_metrics();
                        let perf = rt.engine.perf_snapshot_fast(
                            ws,
                            handles,
                            rt.cached_blob_bytes,
                            rt.cached_thumb_bytes,
                        );
                        update_perf_snapshot(perf);
                    }
                });
            }
            LRESULT(0)
        }
        WM_EDGE_CURSOR => {
            let (x, y) = take_latest_cursor_xy();
            APP.with(|slot| {
                let Ok(mut borrow) = slot.try_borrow_mut() else {
                    return;
                };
                if let Some(ref mut rt) = *borrow {
                    let pm = rt.pointer_monitor;
                    let (mon_rect, rel_y) = if pm.right > pm.left
                        && x >= pm.left
                        && x < pm.right
                        && y >= pm.top
                        && y < pm.bottom
                    {
                        (pm, y - pm.top)
                    } else {
                        let pt = POINT { x, y };
                        let found = monitor_for_point(pt);
                        if rt.pointer_monitor != found.0 {
                            rt.pointer_monitor = found.0;
                            rt.trigger.reset_pointer();
                            rt.ui.anim.cue_target = 0.0;
                            rt.ui.anim.dwell_progress = 0.0;
                            set_trigger_timer_active(rt, false);
                        }
                        found
                    };
                    sync_cursor_band_filter(rt);
                    let collapsed = rt.ui.visibility == IslandVisibility::Pill;
                    // Fast path: check cached visual panel bounds directly (zero GetWindowRect /
                    // GetDpiForWindow syscalls, and accurate even while the fixed-envelope HWND
                    // canvas holds expanded bounds during collapse morphing).
                    let inside = if collapsed && (!rt.engine.config().trigger.show_icon || rel_y > 120) {
                        false
                    } else {
                        let sr = rt.last_panel_screen_rect;
                        sr.right > sr.left
                            && x >= sr.left
                            && x <= sr.right
                            && y >= if collapsed { sr.top } else { rt.active_monitor.top }
                            && y <= sr.bottom
                    };

                    if rt.ui.visibility == IslandVisibility::Expanded {
                        if !inside {
                            // Cursor left the expanded island/preview completely: start auto-collapse
                            // countdown only for hover-triggered opens (never hotkey / explicit opens
                            // or active drag-and-drop gestures).
                            if !rt.ui.preview_pinned
                                && !rt.ui.preview_open
                                && rt.ui.search_query.is_empty()
                                && !rt.trigger.is_explicit_open()
                                && !rt.ole_drag_active
                                && !rt.popup_menu_active
                                && !rt.ui.drop_hover_active
                            {
                                set_trigger_timer_active(rt, true);
                            }
                            if !rt.popup_menu_active && rt.ui.hover != HoverTarget::None {
                                rt.ui.hover = HoverTarget::None;
                                render_and_present(rt);
                            }
                        } else {
                            // Cursor back inside expanded panel: pause trigger countdown timer
                            set_trigger_timer_active(rt, false);
                        }
                    }

                    if rt.trigger_overlay_open || rt.popup_menu_active {
                        return;
                    }
                    // NotchNook/Dropover-style drag-to-top wake-up: if the user drags with LMB
                    // held toward the top center of the screen while collapsed, immediately open
                    // the Top File Drop Shelf so the native OLE IDropTarget receives the drop!
                    if collapsed
                        && rt.engine.config().shelf.enabled
                        && rel_y <= 24
                        && is_key_down(VK_LBUTTON.0)
                    {
                        let mon_w = mon_rect.right - mon_rect.left;
                        let center_x = mon_w / 2;
                        let rel_x = x - mon_rect.left;
                        if (rel_x - center_x).abs() <= 260 {
                            rt.active_monitor = mon_rect;
                            rt.ui.active_view = IslandView::Shelf;
                            rt.ui.drop_hover_active = true;
                            expand_island(rt, false);
                            return;
                        }
                    }
                    let now = rt.boot_instant.elapsed().as_millis() as u64;
                    match rt.trigger.on_cursor_move(x - mon_rect.left, rel_y, mon_rect.right - mon_rect.left, inside, now) {
                        TriggerAction::ShowMicroCue => {
                            rt.active_monitor = mon_rect;
                            set_trigger_timer_active(rt, true);
                            if should_show_collapsed_surface(rt) {
                                rt.ui.anim.cue_target = 1.0;
                                rt.ui.anim.dwell_progress = rt.trigger.dwell_progress(now);
                                if rt.engine.config().trigger.show_icon {
                                    rt.ui.anim.pill_hover_target = 1.0;
                                }
                                ensure_anim_timer(rt);
                            }
                        }
                        TriggerAction::HideMicroCue => {
                            rt.ui.anim.cue_target = 0.0;
                            rt.ui.anim.dwell_progress = 0.0;
                            if rt.ui.visibility == IslandVisibility::Pill {
                                set_trigger_timer_active(rt, false);
                                rt.ui.anim.pill_hover_target = if inside { 1.0 } else { 0.0 };
                            }
                            ensure_anim_timer(rt);
                        }
                        TriggerAction::Expand { .. } => {
                            rt.active_monitor = mon_rect;
                            open_home(rt, false);
                        }
                        TriggerAction::CollapseToPill => collapse_to_pill(rt),
                        TriggerAction::None => {
                            if rt.ui.visibility == IslandVisibility::Pill {
                                if rt.ui.anim.cue_target > 0.5 {
                                    rt.ui.anim.dwell_progress = rt.trigger.dwell_progress(now);
                                }
                                let next_hover = if inside || rt.ui.anim.cue_target > 0.5 {
                                    1.0
                                } else {
                                    0.0
                                };
                                if (rt.ui.anim.pill_hover_target - next_hover).abs() > 0.01 {
                                    rt.ui.anim.pill_hover_target = next_hover;
                                    ensure_anim_timer(rt);
                                }
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_SETTINGS_APPLIED => {
            if let Some(next_cfg) = take_updated_config() {
                let mut synced_cfg: Option<AppConfig> = None;
                APP.with(|slot| {
                    if let Ok(mut guard) = slot.try_borrow_mut() {
                        if let Some(ref mut rt) = *guard {
                            let protector = WindowsDpapiProtector;
                            let change_autostart = next_cfg.autostart != rt.engine.config().autostart;
                            let change_hotkey = next_cfg.hotkey.open != rt.engine.config().hotkey.open
                                || next_cfg.hotkey.pause != rt.engine.config().hotkey.pause
                                || next_cfg.hotkey.file_search != rt.engine.config().hotkey.file_search
                                || next_cfg.hotkey.quick_note != rt.engine.config().hotkey.quick_note;
                            let change_excluded_drives = next_cfg.file_search.excluded_drives
                                != rt.engine.config().file_search.excluded_drives;
                            if rt.engine.update_config(next_cfg.clone(), &protector).is_ok() {
                                if change_autostart {
                                    let _ = set_autostart(next_cfg.autostart);
                                }
                                if change_hotkey {
                                    let hk = register_configured_hotkeys(hwnd, &next_cfg.hotkey);
                                    rt.hotkey_status = hk;
                                    update_hotkey_status(hk);
                                    if hk.has_conflict() {
                                        rt.engine.record_error("HOTKEY_CONFLICT");
                                    }
                                }
                                if change_excluded_drives {
                                    let excluded = next_cfg.file_search.excluded_drives.clone();
                                    rt.file_search_excluded_synced = true;
                                    ensure_file_search_client(rt)
                                        .request_set_excluded_drives(excluded);
                                    if (rt.ui.is_files_view() || unified::can_search_files(rt)) && !rt.ui.search_query.trim().is_empty() {
                                        rt.unified_files_for = None;
                                        rt.ui.file_search_seq = rt.ui.file_search_seq.wrapping_add(1);
                                        schedule_file_search_debounced(rt);
                                    }
                                }
                                rt.trigger.update_config(next_cfg.trigger.clone());
                                rt.ui.revealed_sensitive.clear();
                                rt.ui.anim.cue_target = 0.0;
                                rt.ui.anim.dwell_progress = 0.0;
                                rt.ui.anim.pill_hover_target = 0.0;
                                rt.ui.dark_mode = resolve_dark(&next_cfg);
                                rt.ui.bg_opacity_percent = next_cfg.appearance.bg_opacity_percent;
                                rt.ui.layout_mode = next_cfg.appearance.layout_mode;
                                rt.ui.low_power = next_cfg.performance.low_power;
                                sync_notification_watcher(rt);
                                let live_cfg = rt.engine.config().clone();
                                rt.popup_blocker.update_config(&live_cfg.popup_blocker);
                                refresh_settings_config(&live_cfg);
                                sync_notes_view_if_open(rt, None);
                                configure_net_monitor(rt);
                                synced_cfg = Some(live_cfg);
                                rt.ui.scroll_offset = 0;
                                rt.ui.anim.sel_y_initialized = false;
                                if rt.ui.visibility == IslandVisibility::Expanded {
                                    set_caret_timer_active(rt, true);
                                }
                                rt.thumb_bitmaps.clear();
                                rt.preview_bitmaps.clear();
                                rt.preview_decoder.clear_in_flight();
                                refresh_list(rt);
                                refresh_notifications_view(rt);
                                refresh_shelf_view(rt);
                                let _ = refresh_pill_live_telemetry(rt);
                                render_and_present(rt);
                                sync_window_visibility_and_passthrough(rt);
                                if rt.trigger_overlay_open {
                                    sync_trigger_overlay(next_cfg.trigger.clone(), rt.ui.dark_mode);
                                }
                            } else {
                                rt.engine.record_error("CONFIG_SAVE_FAILED");
                                restore_settings(rt.engine.config());
                            }
                        }
                    }
                });
                if let Some(ref cfg) = synced_cfg {
                    desktop_widgets::sync(cfg);
                    desktop_zones::sync(cfg);
                }
            }
            LRESULT(0)
        }
        WM_SETTINGS_HOTKEY_RECORDING => {
            let active = wparam.0 != 0;
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    if active {
                        unregister_all_hotkeys(hwnd);
                    } else {
                        let hk = register_configured_hotkeys(hwnd, &rt.engine.config().hotkey);
                        rt.hotkey_status = hk;
                        update_hotkey_status(hk);
                    }
                }
            });
            LRESULT(0)
        }
        WM_SETTINGS_ACTION_TEST_NOTIFICATION => {
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    send_test_notification_from_runtime(rt);
                }
            });
            LRESULT(0)
        }
        WM_DESKTOP_ZONES_UPDATED => {
            desktop_zones::refresh_now();
            LRESULT(0)
        }
        WM_SETTINGS_ACTION_RESET_ZONES => {
            reset_desktop_zones_layout();
            LRESULT(0)
        }
        WM_SETTINGS_ACTION_RESTORE_DESKTOP_ICONS => {
            desktop_zones::force_restore_native_desktop_icons();
            disable_hide_native_desktop_icons();
            LRESULT(0)
        }
        WM_NOTIFICATIONS_UPDATED => {
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    let events = rt
                        .notif_watcher
                        .as_ref()
                        .map(NotificationWatcher::drain_events)
                        .unwrap_or_default();
                    let mut newest_arrived: Option<SystemNotification> = None;
                    let mut list_changed = false;
                    for ev in events {
                        match ev {
                            NotificationWorkerEvent::Snapshot { mut items, status } => {
                                let mut seen_added = false;
                                for item in &items {
                                    if rt.notif_feed.record_seen_app(&item.app_name) {
                                        seen_added = true;
                                    }
                                }
                                if seen_added {
                                    update_notification_seen_apps(
                                        rt.notif_feed.seen_apps().to_vec(),
                                    );
                                }
                                {
                                    let ncfg = &rt.engine.config().notifications;
                                    items.retain(|i| ncfg.is_app_allowed(&i.app_name));
                                }
                                let newly = rt.notif_feed.ingest_wpn_snapshot(items);
                                let mut next_status = status;
                                next_status.total_synced = rt.notif_feed.items().len();
                                rt.notif_status = next_status.clone();
                                update_notification_status(next_status);
                                if let Some(latest) = newly.into_iter().last() {
                                    newest_arrived = Some(latest);
                                }
                                list_changed = true;
                            }
                            NotificationWorkerEvent::LiveToast {
                                app_id,
                                app_name,
                                title,
                                body,
                                arrived_at_ms,
                                source_hwnd,
                                source_pid,
                                source_exe,
                            } => {
                                if rt.notif_feed.record_seen_app(&app_name) {
                                    update_notification_seen_apps(
                                        rt.notif_feed.seen_apps().to_vec(),
                                    );
                                }
                                if rt.engine.config().notifications.is_app_allowed(&app_name) {
                                    if let Some(latest) = rt.notif_feed.ingest_live_toast(
                                        app_id,
                                        app_name,
                                        title,
                                        body,
                                        None,
                                        arrived_at_ms,
                                        source_hwnd,
                                        source_pid,
                                        source_exe,
                                    ) {
                                        newest_arrived = Some(latest);
                                    }
                                    rt.notif_status.total_synced = rt.notif_feed.items().len();
                                    update_notification_status(rt.notif_status.clone());
                                    list_changed = true;
                                }
                            }
                            NotificationWorkerEvent::Status(status) => {
                                let mut next_status = status;
                                next_status.total_synced = rt.notif_feed.items().len();
                                rt.notif_status = next_status.clone();
                                update_notification_status(next_status);
                            }
                        }
                    }
                    if list_changed {
                        refresh_notifications_view(rt);
                        if let Some(latest) = newest_arrived {
                            trigger_notif_banner(rt, latest);
                        } else if rt.ui.visibility == IslandVisibility::Expanded
                            || rt.ui.unread_notifications > 0
                        {
                            render_and_present(rt);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_SETTINGS_ACTION_REBUILD_FTS => {
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    let _ = rt.engine.rebuild_index();
                    trigger_pill_toast(rt, "已重建索引");
                }
            });
            LRESULT(0)
        }
        WM_SETTINGS_ACTION_CLEAR_THUMBS => {
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    let _ = rt.engine.clear_thumb_cache();
                    rt.thumb_bitmaps.clear();
                    rt.preview_bitmaps.clear();
                    rt.preview_decoder.clear_in_flight();
                    trigger_pill_toast(rt, "已清空缓存");
                }
            });
            LRESULT(0)
        }
        WM_SETTINGS_ACTION_CLEAR_PREVIEW => {
            APP.with(|slot| {
                if let Some(ref rt) = *slot.borrow() {
                    sync_settings_clear_snapshot(rt, None);
                }
            });
            LRESULT(0)
        }
        WM_SETTINGS_ACTION_CLEAR_EXECUTE => {
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    let draft = peek_clear_draft_filter();
                    let now_ms = chrono::Utc::now().timestamp_millis();
                    let midnight_ms = local_today_midnight_ms();
                    let filter = draft.to_core_filter(now_ms, midnight_ms);
                    let _ = execute_clipboard_clear(rt, filter);
                }
            });
            LRESULT(0)
        }
        WM_SETTINGS_ACTION_NOTES => {
            handle_notes_commands();
            LRESULT(0)
        }
        WM_SETTINGS_ACTION_EXPORT_CSV => {
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    let _ = rt.engine.export_csv(None);
                    trigger_pill_toast(rt, "已导出 CSV");
                }
            });
            LRESULT(0)
        }
        WM_SETTINGS_ACTION_CHECK_UPDATE => {
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    start_update_check(rt, false);
                }
            });
            LRESULT(0)
        }
        WM_SETTINGS_ACTION_APPLY_UPDATE => {
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    start_or_apply_update(rt);
                }
            });
            LRESULT(0)
        }
        WM_SETTINGS_ACTION_OPEN_RELEASES => {
            APP.with(|slot| {
                if let Some(ref rt) = *slot.borrow() {
                    let url = match &rt.update_state {
                        UpdateState::Available(info) => info.html_url.as_str(),
                        _ => RELEASES_PAGE_URL,
                    };
                    let _ = open_url_in_browser(url);
                }
            });
            LRESULT(0)
        }
        WM_SETTINGS_ACTION_OPEN_TRIGGER_OVERLAY => {
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    open_trigger_overlay_from_runtime(rt);
                }
            });
            LRESULT(0)
        }
        WM_SETTINGS_ACTION_PICK_POPUP => {
            popup_blocker::start_window_picker(hwnd, current_settings_hwnd());
            LRESULT(0)
        }
        WM_SETTINGS_ACTION_FILE_SEARCH => {
            let action = wparam.0;
            let mut pending_file_search_action: Option<PendingPopupMenu> = None;
            APP.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut rt) = *guard {
                        match action {
                            1 => {
                                pending_file_search_action = Some(PendingPopupMenu::FileSearchEnable)
                            }
                            2 => {
                                pending_file_search_action = Some(PendingPopupMenu::FileSearchDisable)
                            }
                            3 => {
                                let client = ensure_file_search_client(rt);
                                client.request_rebuild();
                                rt.ui.toast_message = Some("正在后台重建全盘文件索引…".to_string());
                                render_and_present(rt);
                            }
                            4 => {
                                let client = ensure_file_search_client(rt);
                                client.request_status();
                            }
                            _ => {}
                        }
                    }
                }
            });
            if let Some(menu) = pending_file_search_action {
                run_pending_popup_menu(menu);
            }
            LRESULT(0)
        }
        WM_FILE_SEARCH_READY => {
            let mut latest_status_for_settings = None;
            APP.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut rt) = *guard {
                        let events = rt
                            .file_search
                            .as_ref()
                            .map(|c| c.drain_events())
                            .unwrap_or_default();
                        let mut changed = false;
                        for ev in events {
                            match ev {
                                FileSearchEvent::QueryResult {
                                    seq,
                                    hits,
                                    elapsed_ms,
                                    indexed_total,
                                    service_running,
                                    ..
                                } => {
                                    if service_running {
                                        rt.ui.file_search_status.running = true;
                                        rt.ui.file_search_status.indexed_files = indexed_total;
                                    } else {
                                        // A single query can lose the race with the service
                                        // recreating its listening pipe instance. Do not flip the
                                        // UI to "not running" on that transient failure; ask for
                                        // an authoritative Status event instead.
                                        if let Some(client) = rt.file_search.as_ref() {
                                            client.request_status();
                                        }
                                    }
                                    latest_status_for_settings =
                                        Some(rt.ui.file_search_status.clone());
                                    if seq == rt.ui.file_search_seq {
                                        if service_running && unified::can_search_files(rt) {
                                            rt.unified_files_for = Some(rt.ui.search_query.clone());
                                        }
                                        rt.ui.set_file_search_results(hits, elapsed_ms);
                                        unified::files_ready(rt);
                                        if rt.ui.preview_open && rt.ui.is_files_view() {
                                            if rt.ui.file_search_hits.is_empty() {
                                                rt.ui.preview_open = false;
                                                rt.file_preview_cache = None;
                                            } else {
                                                refresh_preview_data(rt);
                                            }
                                        }
                                        changed = true;
                                    }
                                }
                                FileSearchEvent::Status(st) => {
                                    let was_running = rt.ui.file_search_status.running;
                                    let now_running = st.running;
                                    rt.ui.file_search_status = st.clone();
                                    latest_status_for_settings = Some(st);
                                    changed = true;
                                    if now_running && !rt.file_search_excluded_synced {
                                        rt.file_search_excluded_synced = true;
                                        let excluded =
                                            rt.engine.config().file_search.excluded_drives.clone();
                                        if !excluded.is_empty() {
                                            ensure_file_search_client(rt)
                                                .request_set_excluded_drives(excluded);
                                        }
                                    } else if !now_running {
                                        rt.file_search_excluded_synced = false;
                                    }
                                    if !was_running
                                        && now_running
                                        && (rt.ui.is_files_view() || unified::can_search_files(rt))
                                        && !rt.ui.search_query.trim().is_empty()
                                    {
                                        refresh_file_search_view(rt);
                                    }
                                }
                            }
                        }
                        if changed {
                            render_and_present(rt);
                        }
                    }
                }
            });
            if let Some(st) = latest_status_for_settings {
                update_file_search_status(st);
            }
            LRESULT(0)
        }
        WM_POPUP_BLOCKED => {
            APP.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut rt) = *guard {
                        let events = rt.popup_blocker.drain_pending_events();
                        if !events.is_empty() {
                            let mut next_cfg = rt.engine.config().clone();
                            for ev in &events {
                                next_cfg.popup_blocker.record_block_hit(&ev.rule_id);
                            }
                            let notify = next_cfg.popup_blocker.notify_on_block;
                            let protector = WindowsDpapiProtector;
                            let _ = rt.engine.update_config(next_cfg.clone(), &protector);
                            rt.popup_blocker.update_config(&next_cfg.popup_blocker);
                            refresh_settings_config(&next_cfg);
                            if notify {
                                if let Some(last) = events.last() {
                                    let short_proc = last.process_name.trim_end_matches(".exe");
                                    trigger_pill_toast(rt, &format!("已拦截弹窗 · {short_proc}"));
                                }
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_POPUP_PICKED => {
            if let Some(snap) = popup_blocker::take_picked_popup_snapshot() {
                APP.with(|slot| {
                    if let Ok(mut guard) = slot.try_borrow_mut() {
                        if let Some(ref mut rt) = *guard {
                            let mut next_cfg = rt.engine.config().clone();
                            let now_ms = chrono::Utc::now().timestamp_millis();
                            if let Some(rule) =
                                next_cfg.popup_blocker.add_rule_from_snapshot(&snap, now_ms)
                            {
                                let protector = WindowsDpapiProtector;
                                if rt.engine.update_config(next_cfg.clone(), &protector).is_ok() {
                                    rt.popup_blocker.update_config(&next_cfg.popup_blocker);
                                    refresh_settings_config(&next_cfg);
                                    trigger_pill_toast(
                                        rt,
                                        &format!("已拦截并记住 · {}", rule.name),
                                    );
                                }
                            }
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_TRIGGER_OVERLAY_CHANGED => {
            if let Some(next_trig) = take_overlay_trigger_config() {
                APP.with(|slot| {
                    if let Some(ref mut rt) = *slot.borrow_mut() {
                        let mut next_cfg = rt.engine.config().clone();
                        next_cfg.trigger = next_trig.clone();
                        let protector = WindowsDpapiProtector;
                        if rt.engine.update_config(next_cfg, &protector).is_ok() {
                            rt.trigger.update_config(next_trig.clone());
                            sync_settings_trigger_config(next_trig);
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_TRIGGER_OVERLAY_CLOSED => {
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    rt.trigger_overlay_open = false;
                    rt.ui.anim.cue_target = 0.0;
                    rt.ui.anim.dwell_progress = 0.0;
                    render_and_present(rt);
                    sync_window_visibility_and_passthrough(rt);
                }
            });
            LRESULT(0)
        }
        WM_WIDGET_NET_SAMPLE => {
            APP.with(|slot| {
                if let Some(rt) = slot.borrow_mut().as_mut() {
                    if let Some(ref mon) = rt.net_monitor {
                        for ev in mon.drain_events() {
                            net_monitor::record_event(&ev);
                        }
                        for ev in mon.drain_probe_events() {
                            net_monitor::record_probe_event(&ev);
                        }
                    }
                    configure_net_monitor(rt);
                    if refresh_pill_live_telemetry(rt)
                        && rt.ui.visibility == IslandVisibility::Pill
                        && rt.ui.anim.expand_t <= 0.005
                        && !rt.anim_timer_running
                        && rt.ui.anim.toast_t < 0.05
                        && !rt.ui.has_active_notif_banner()
                    {
                        render_and_present(rt);
                    }
                }
            });
            desktop_widgets::refresh_network_cards();
            widget_detail_view::invalidate_preview();
            LRESULT(0)
        }
        WM_SYS_SAMPLE => {
            APP.with(|slot| {
                if let Some(rt) = slot.borrow_mut().as_mut() {
                    if refresh_pill_live_telemetry(rt)
                        && rt.ui.visibility == IslandVisibility::Pill
                        && rt.ui.anim.expand_t <= 0.005
                        && !rt.anim_timer_running
                        && rt.ui.anim.toast_t < 0.05
                        && !rt.ui.has_active_notif_banner()
                    {
                        render_and_present(rt);
                    }
                }
            });
            desktop_widgets::refresh_system_monitor_cards();
            widget_detail_view::invalidate_preview();
            LRESULT(0)
        }
        WM_WEATHER_UPDATED => {
            APP.with(|slot| {
                if let Some(rt) = slot.borrow_mut().as_mut() {
                    if refresh_pill_live_telemetry(rt)
                        && rt.ui.visibility == IslandVisibility::Pill
                        && rt.ui.anim.expand_t <= 0.005
                        && !rt.anim_timer_running
                        && rt.ui.anim.toast_t < 0.05
                        && !rt.ui.has_active_notif_banner()
                    {
                        render_and_present(rt);
                    }
                }
            });
            desktop_widgets::refresh_weather_cards();
            widget_detail_view::invalidate_preview();
            LRESULT(0)
        }
        WM_UPDATE_EVENT => {
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    let events = rt.updater.drain_events();
                    for ev in events {
                        match ev {
                            UpdateEvent::CheckedUpToDate { checked_at, silent } => {
                                rt.update_state = UpdateState::UpToDate { checked_at };
                                update_updater_state(rt.update_state.clone());
                                if !silent {
                                    trigger_pill_toast(rt, "已是最新版本");
                                }
                            }
                            UpdateEvent::CheckedAvailable { info } => {
                                let ver = info.version.clone();
                                rt.update_state = UpdateState::Available(info);
                                update_updater_state(rt.update_state.clone());
                                trigger_pill_toast(rt, &format!("新版本 v{ver}"));
                            }
                            UpdateEvent::Progress {
                                version,
                                downloaded,
                                total,
                            } => {
                                rt.update_state = UpdateState::Downloading {
                                    version,
                                    downloaded,
                                    total,
                                };
                                update_updater_state(rt.update_state.clone());
                            }
                            UpdateEvent::DownloadedReady {
                                version,
                                staged_exe,
                            } => {
                                rt.update_state = UpdateState::ReadyToRestart {
                                    version: version.clone(),
                                    staged_exe: staged_exe.clone(),
                                };
                                update_updater_state(rt.update_state.clone());
                                perform_hot_swap(rt, version, staged_exe);
                            }
                            UpdateEvent::Failed { message, silent } => {
                                if silent {
                                    if matches!(rt.update_state, UpdateState::Checking) {
                                        rt.update_state = UpdateState::Idle;
                                        update_updater_state(rt.update_state.clone());
                                    }
                                } else {
                                    rt.update_state = UpdateState::Error(message);
                                    update_updater_state(rt.update_state.clone());
                                }
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_ANIM_VSYNC => {
            APP.with(|slot| {
                let Ok(mut borrow) = slot.try_borrow_mut() else {
                    return;
                };
                if let Some(ref mut rt) = *borrow {
                    rt.vsync.consume_frame();
                    let now = Instant::now();
                    let dt = (now - rt.last_anim_instant).as_secs_f32();
                    rt.last_anim_instant = now;
                    // Frame-exact dwell-to-expand on the VSync cadence (no 36ms WM_TIMER stall).
                    if rt.ui.visibility == IslandVisibility::Pill && rt.ui.anim.cue_target > 0.5 {
                        let now_ms = rt.boot_instant.elapsed().as_millis() as u64;
                        if matches!(rt.trigger.on_tick(0, now_ms), TriggerAction::Expand { .. }) {
                            let mut pt = POINT::default();
                            let _ = GetCursorPos(&mut pt);
                            rt.active_monitor = monitor_for_point(pt).0;
                            open_home(rt, false);
                            // Consume this VSync rather than waiting another refresh.
                            if !rt.anim_timer_running {
                                return;
                            }
                        }
                    }
                    let paused = rt.engine.is_paused();
                    let fs = rt.engine.runtime_state().fullscreen_detected;
                    let instant =
                        rt.ui.low_power || !rt.engine.config().performance.animations_enabled;
                    let mut still_going = rt.ui.step_animations(dt, paused, fs, instant);
                    if rt.ui.visibility == IslandVisibility::Pill && rt.ui.anim.cue_target > 0.5 {
                        let now_ms = rt.boot_instant.elapsed().as_millis() as u64;
                        let next_p = rt.trigger.dwell_progress(now_ms);
                        if (next_p - rt.ui.anim.dwell_progress).abs() > 0.002 {
                            rt.ui.anim.dwell_progress = next_p;
                        }
                        if next_p < 0.999 {
                            still_going = true;
                        }
                    }
                    render_and_present(rt);
                    if !still_going {
                        stop_anim_timer(rt);
                        finish_hidden_collapse_if_ready(rt);
                    }
                }
            });
            LRESULT(0)
        }
        WM_FS_STATE_CHANGED => {
            clear_fs_pending();
            APP.with(|slot| {
                let Ok(mut borrow) = slot.try_borrow_mut() else {
                    return;
                };
                if let Some(ref mut rt) = *borrow {
                    let prev_fs = rt.engine.runtime_state().fullscreen_detected;
                    let (fs, rdp) = detect_fullscreen_and_rdp(hwnd);
                    rt.trigger.set_environment(fs, rdp);
                    rt.engine.set_fullscreen_detected(fs);
                    if prev_fs != fs && rt.ui.visibility == IslandVisibility::Pill {
                        sync_window_visibility_and_passthrough(rt);
                        if should_show_collapsed_surface(rt) {
                            render_and_present(rt);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_SHELL_ICON_READY => {
            APP.with(|slot| {
                let Ok(mut borrow) = slot.try_borrow_mut() else {
                    return;
                };
                if let Some(ref mut rt) = *borrow {
                    if rt.ui.visibility == IslandVisibility::Expanded && rt.ui.is_shelf_view() {
                        render_and_present(rt);
                    }
                }
            });
            LRESULT(0)
        }
        WM_TIMER => {
            let id = wparam.0;
            if id == TIMER_STARTUP_SHORTCUT_PROMPT {
                let _ = KillTimer(hwnd, TIMER_STARTUP_SHORTCUT_PROMPT);
                let flags = APP.with(|slot| {
                    slot.try_borrow().ok().and_then(|b| {
                        b.as_ref().map(|rt| {
                            let cfg = rt.engine.config();
                            (cfg.portable_mode, cfg.desktop_shortcut_prompted, cfg.autostart)
                        })
                    })
                });
                if let Some((portable, prompted, autostart)) = flags {
                    let outcome = shortcut::maybe_prompt_for_desktop_shortcut(
                        portable,
                        prompted,
                        autostart,
                    );
                    if !matches!(outcome, shortcut::ShortcutPromptOutcome::Skip) {
                        let _ = apply_app_config_change(|cfg| cfg.desktop_shortcut_prompted = true);
                        if matches!(outcome, shortcut::ShortcutPromptOutcome::Created) {
                            APP.with(|slot| {
                                if let Ok(mut borrow) = slot.try_borrow_mut() {
                                    if let Some(ref mut rt) = *borrow {
                                        trigger_pill_toast(rt, "已创建桌面快捷方式");
                                    }
                                }
                            });
                        }
                    }
                }
                return LRESULT(0);
            }
            APP.with(|slot| {
                let Ok(mut borrow) = slot.try_borrow_mut() else {
                    return;
                };
                if let Some(ref mut rt) = *borrow {
                    if id == TIMER_TOOLTIP {
                        let _ = KillTimer(hwnd, TIMER_TOOLTIP);
                        if rt.ui.visibility == IslandVisibility::Expanded
                            && IslandUiModel::header_tooltip_text(rt.ui.hover, rt.engine.is_paused())
                                .is_some()
                        {
                            rt.ui.active_tooltip = Some(rt.ui.hover);
                            render_and_present(rt);
                        }
                    } else if id == TIMER_TOAST_HIDE {
                        let _ = KillTimer(hwnd, TIMER_TOAST_HIDE);
                        rt.ui.anim.toast_target = 0.0;
                        ensure_anim_timer(rt);
                    } else if id == TIMER_NOTIF_BANNER_HIDE {
                        dismiss_notif_banner(rt);
                    } else if id == TIMER_AUTO_PASTE {
                        let _ = KillTimer(hwnd, TIMER_AUTO_PASTE);
                        if let Some((target, seq)) = rt.pending_paste.take() {
                            let msg = if send_direct_paste(target, seq) {
                                "已发送粘贴快捷键"
                            } else if windows::Win32::System::DataExchange::GetClipboardSequenceNumber() != seq {
                                "剪贴板已变化，未粘贴"
                            } else {
                                "已复制，未粘贴"
                            };
                            trigger_pill_toast(rt, msg);
                        }
                    } else if id == TIMER_STARTUP_UPDATE_CHECK {
                        let _ = KillTimer(hwnd, TIMER_STARTUP_UPDATE_CHECK);
                        if rt.engine.config().auto_check_updates {
                            start_update_check(rt, true);
                        }
                    } else if id == TIMER_CARET {
                        if rt.ui.visibility == IslandVisibility::Expanded {
                            rt.ui.caret_visible = !rt.ui.caret_visible;
                            render_and_present(rt);
                        } else {
                            set_caret_timer_active(rt, false);
                        }
                    } else if id == TIMER_TRIGGER_TICK {
                        let now = rt.boot_instant.elapsed().as_millis() as u64;
                        match rt.trigger.on_tick(0, now) {
                            TriggerAction::Expand { .. } => {
                                let mut pt = POINT::default();
                                let _ = GetCursorPos(&mut pt);
                                rt.active_monitor = monitor_for_point(pt).0;
                                open_home(rt, false);
                            }
                            TriggerAction::CollapseToPill if !rt.popup_menu_active => {
                                collapse_to_pill(rt);
                            }
                            _ => {
                                if rt.ui.visibility == IslandVisibility::Pill
                                    && should_show_collapsed_surface(rt)
                                {
                                    let p = rt.trigger.dwell_progress(now);
                                    if (p - rt.ui.anim.dwell_progress).abs() > 0.01 {
                                        rt.ui.anim.dwell_progress = p;
                                        if !rt.anim_timer_running {
                                            render_and_present(rt);
                                        }
                                    }
                                }
                            }
                        }
                    } else if id == TIMER_IDLE_TRIM {
                        let _ = KillTimer(hwnd, TIMER_IDLE_TRIM);
                        if rt.ui.visibility == IslandVisibility::Pill {
                            release_idle_memory(rt);
                        }
                    } else if id == TIMER_FILE_SEARCH_PROBE {
                        let _ = KillTimer(hwnd, TIMER_FILE_SEARCH_PROBE);
                        let client = ensure_file_search_client(rt);
                        client.request_status();
                    } else if id == TIMER_LOCAL_SEARCH {
                        unified::refresh(rt);
                        render_and_present(rt);
                    } else if id == TIMER_FILE_SEARCH_DEBOUNCE {
                        let _ = KillTimer(hwnd, TIMER_FILE_SEARCH_DEBOUNCE);
                        if rt.ui.is_files_view() || unified::can_search_files(rt) {
                            refresh_file_search_view(rt);
                        }
                    } else if id == TIMER_BACKUP {
                        if rt.backup.as_ref().is_none_or(|task| task.is_finished()) {
                            let layout = StorageLayout::new(rt.engine.config().resolve_data_dir());
                            rt.backup = Some(std::thread::spawn(move || {
                                if let Err(error) = SqliteStorage::backup_database(&layout) {
                                    eprintln!("布吉岛 backup failed: {error}");
                                }
                            }));
                        }
                        maybe_auto_nightly_digest(rt);
                        if rt.engine.purge_note_trash().unwrap_or(0) > 0 {
                            sync_notes_view_if_open(rt, None);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == 0 {
                // WA_INACTIVE: user clicked another window or switched apps.
                // Use try_borrow_mut so modal context menus / OLE drag loops never re-enter.
                APP.with(|slot| {
                    if let Ok(mut guard) = slot.try_borrow_mut() {
                        if let Some(ref mut rt) = *guard {
                            if rt.ui.visibility == IslandVisibility::Expanded
                                && !rt.ui.preview_pinned
                                && !rt.trigger_overlay_open
                                && !rt.ole_drag_active
                                && !rt.popup_menu_active
                                && !rt.ui.drop_hover_active
                                && rt.last_explicit_expand.elapsed().as_millis() >= 250
                            {
                                collapse_to_pill(rt);
                            }
                        }
                    }
                });
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        0x0305 /* WM_RENDERFORMAT */ => {
            if wparam.0 as u32 == windows::Win32::System::Ole::CF_DIB.0 as u32 {
                crate::platform_win::clipboard::render_delayed_dib_format();
            }
            LRESULT(0)
        }
        0x0306 /* WM_RENDERALLFORMATS */ => {
            crate::platform_win::clipboard::render_all_delayed_formats(hwnd);
            LRESULT(0)
        }
        0x0307 /* WM_DESTROYCLIPBOARD */ => {
            crate::platform_win::clipboard::clear_delayed_image();
            LRESULT(0)
        }
        WM_HOTKEY => {
            if wparam.0 as i32 == super::hotkey::HOTKEY_ID_QUICK_NOTE {
                if APP.with(|slot| slot.try_borrow().is_ok_and(|app| app.as_ref().is_some_and(|rt| !rt.popup_menu_active))) {
                    capture::show();
                }
                return LRESULT(0);
            }
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    let id = wparam.0 as i32;
                    if id == HOTKEY_ID_OPEN {
                        if rt.ui.visibility == IslandVisibility::Expanded {
                            collapse_to_pill(rt);
                        } else {
                            let mut pt = POINT::default();
                            let _ = GetCursorPos(&mut pt);
                            rt.active_monitor = monitor_for_point(pt).0;
                            open_home(rt, true);
                        }
                    } else if id == HOTKEY_ID_PAUSE {
                        let next = !rt.engine.is_paused();
                        rt.engine.set_paused(next);
                        if let Some(ref tray) = rt.tray {
                            tray.update_status(next);
                        }
                        render_and_present(rt);
                    } else if id == HOTKEY_ID_FILE_SEARCH {
                        if rt.ui.visibility == IslandVisibility::Expanded
                            && rt.ui.is_files_view()
                        {
                            collapse_to_pill(rt);
                        } else {
                            let mut pt = POINT::default();
                            let _ = GetCursorPos(&mut pt);
                            rt.active_monitor = monitor_for_point(pt).0;
                            rt.ui.active_view = IslandView::Files;
                            rt.search_page = None;
                            rt.ui.caret_visible = true;
                            rt.ui.anim.sel_y_initialized = false;
                            rt.ui.anim.sel_x_initialized = false;
                            rt.ui.anim.clear_refill();
                            refresh_file_search_view(rt);
                            if rt.ui.visibility != IslandVisibility::Expanded {
                                expand_island(rt, true);
                            } else {
                                let _ = SetForegroundWindow(rt.hwnd);
                                render_and_present(rt);
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            if lparam.0 as u32 == WM_RBUTTONUP {
                // Copy the menu inputs out, mark popup_menu_active, and drop the `APP` borrow
                // BEFORE opening the modal TrackPopupMenu loop so nested timers/samples never
                // re-enter `APP` and an expanded island never auto-collapses behind the menu.
                let menu_inputs = APP.with(|slot| {
                    slot.try_borrow_mut().ok().and_then(|mut guard| {
                        guard.as_mut().and_then(|rt| {
                            if rt.tray.is_some() {
                                rt.popup_menu_active = true;
                                Some((
                                    rt.engine.is_paused(),
                                    rt.engine.config().hotkey.open.clone(),
                                    rt.engine.config().desktop_widgets.hidden_count(),
                                    rt.ui.dark_mode,
                                ))
                            } else {
                                None
                            }
                        })
                    })
                });
                if let Some((paused, open_hotkey, hidden_widgets, dark_mode)) = menu_inputs {
                    crate::platform_win::tray::show_context_menu(
                        hwnd,
                        paused,
                        &open_hotkey,
                        hidden_widgets,
                        dark_mode,
                    );
                    APP.with(|slot| {
                        if let Ok(mut guard) = slot.try_borrow_mut() {
                            if let Some(ref mut rt) = *guard {
                                rt.popup_menu_active = false;
                            }
                        }
                    });
                }
            } else if lparam.0 as u32 == WM_LBUTTONDOWN {
                APP.with(|slot| {
                    if let Some(ref mut rt) = *slot.borrow_mut() {
                        open_home(rt, true);
                    }
                });
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let cmd = wparam.0 & 0xFFFF;
            // Handle commands that open/close child windows or re-borrow APP BEFORE taking a
            // mutable `APP` borrow (prevents RefCell double-borrow re-entrancy).
            match cmd {
                MENU_ID_SETTINGS => {
                    APP.with(|slot| {
                        if let Ok(slot_ref) = slot.try_borrow() {
                            if let Some(ref rt) = *slot_ref {
                                open_settings_from_runtime(rt);
                            }
                        }
                    });
                    return LRESULT(0);
                }
                MENU_ID_DESKTOP_WIDGETS => {
                    APP.with(|slot| {
                        if let Ok(slot_ref) = slot.try_borrow() {
                            if let Some(ref rt) = *slot_ref {
                                open_desktop_settings_from_runtime(rt);
                            }
                        }
                    });
                    return LRESULT(0);
                }
                MENU_ID_SHOW_HIDDEN_WIDGETS => {
                    apply_app_config_change(|cfg| {
                        cfg.desktop_widgets.show_all();
                    });
                    APP.with(|slot| {
                        if let Some(ref mut rt) = *slot.borrow_mut() {
                            trigger_pill_toast(rt, "已显示全部桌面卡");
                        }
                    });
                    return LRESULT(0);
                }
                MENU_ID_CREATE_SHORTCUT => {
                    match shortcut::create_desktop_shortcut() {
                        Ok(_) => {
                            let _ = apply_app_config_change(|cfg| {
                                cfg.desktop_shortcut_prompted = true;
                            });
                            APP.with(|slot| {
                                if let Some(ref mut rt) = *slot.borrow_mut() {
                                    trigger_pill_toast(rt, "已创建桌面快捷方式");
                                }
                            });
                        }
                        Err(err) => shortcut::show_error(&format!("创建桌面快捷方式失败：{err}")),
                    }
                    return LRESULT(0);
                }
                _ => {}
            }
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    match cmd {
                        MENU_ID_OPEN => open_home(rt, true),
                        MENU_ID_PAUSE => {
                            let next = !rt.engine.is_paused();
                            rt.engine.set_paused(next);
                            if let Some(ref tray) = rt.tray {
                                tray.update_status(next);
                            }
                            render_and_present(rt);
                        }
                        MENU_ID_TRIGGER_OVERLAY => open_trigger_overlay_from_runtime(rt),
                        MENU_ID_DESKTOP_ZONES => open_desktop_zones_settings_from_runtime(rt),
                        MENU_ID_RESTORE_DESKTOP_ICONS => {
                            desktop_zones::force_restore_native_desktop_icons();
                            let mut cfg = rt.engine.config().clone();
                            cfg.desktop_zones.hide_native_icons = false;
                            let protector = WindowsDpapiProtector;
                            let _ = rt.engine.update_config(cfg, &protector);
                            refresh_settings_config(rt.engine.config());
                            trigger_pill_toast(rt, "已恢复系统桌面图标");
                        }
                        MENU_ID_CHECK_UPDATE => {
                            open_settings_tab_from_runtime(rt, true);
                            start_update_check(rt, false);
                        }
                        MENU_ID_EXPORT_JSON => {
                            let _ = rt.engine.export_json();
                        }
                        MENU_ID_EXPORT_CSV => {
                            let _ = rt.engine.export_csv(None);
                        }
                        MENU_ID_EXPORT_IMAGES => {
                            let _ = rt.engine.export_images_bundle(None);
                        }
                        MENU_ID_CLEAR => {
                            let _ = execute_clipboard_clear(
                                rt,
                                ClearFilter {
                                    include_protected: false,
                                    ..Default::default()
                                },
                            );
                        }
                        MENU_ID_QUIT => PostQuitMessage(0),
                        _ => {}
                    }
                }
            });
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let show_pan_cursor = APP.with(|slot| {
                slot.try_borrow().ok().is_some_and(|b| {
                    b.as_ref().is_some_and(|rt| {
                        rt.ui.preview_open
                            && (rt.ui.preview_panning
                                || (rt.ui.hover == HoverTarget::PreviewBody
                                    && rt.ui.preview_zoom > 1.02
                                    && rt
                                        .ui
                                        .preview_item()
                                        .is_some_and(|i| i.item_type == ItemType::Image)))
                    })
                })
            });
            if show_pan_cursor {
                SetCursor(LoadCursorW(None, IDC_SIZEALL).unwrap_or_default());
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = to_panel_coords(hwnd, lparam);
            let mut pending_popup: Option<PendingPopupMenu> = None;
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    let px = to_island_local_x(rt, x);
                    let hit = hit_test_hover(rt, px, y);
                    if unified::hit(rt, px, y).is_some() {
                        pending_popup = unified::click(rt, hit);
                        return;
                    }
                    let (_, prev_y, _, prev_h) = rt.ui.visual_preview_rect_logical();
                    // Grab-and-pan inside the Image Preview canvas (never resets zoom on click!)
                    if rt.ui.visibility == IslandVisibility::Expanded
                        && rt.ui.preview_open
                        && hit == HoverTarget::PreviewBody
                        && y < prev_y + prev_h - IslandUiModel::PREVIEW_IMG_FOOTER_H
                        && rt
                            .ui
                            .preview_item()
                            .is_some_and(|it| it.item_type == ItemType::Image && !is_sensitive_locked(rt, it))
                    {
                        rt.drag_candidate = None;
                        rt.preview_pan_drag = Some((px, y));
                        rt.ui.preview_panning = true;
                        SetCapture(hwnd);
                        return;
                    }
                    if let HoverTarget::ShelfRow(idx) = hit {
                        let ctrl = is_key_down(VK_CONTROL.0);
                        let shift = is_key_down(VK_SHIFT.0);
                        rt.ui.mark_shelf_row(idx, ctrl, shift);
                        if ctrl || shift {
                            ensure_anim_timer(rt);
                            render_and_present(rt);
                            return;
                        }
                    }
                    // A drag and a click resolve to the same visible file set.
                    if rt.ui.visibility == IslandVisibility::Expanded
                        && !rt.ui.batch_mode
                        && !is_key_down(VK_CONTROL.0)
                    {
                        match hit {
                            HoverTarget::Row(idx) if idx < rt.ui.items.len() => {
                                let was_previewed = rt.ui.preview_open
                                    && rt
                                        .ui
                                        .preview_item()
                                        .is_some_and(|it| it.id == rt.ui.items[idx].id);
                                rt.ui.selected_index = idx;
                                rt.drag_candidate = Some(DragCandidate::ClipboardItem {
                                    sx: px,
                                    sy: y,
                                    idx,
                                    was_previewed,
                                });
                                SetCapture(hwnd);
                                ensure_anim_timer(rt);
                                render_and_present(rt);
                                return;
                            }
                            HoverTarget::ShelfRow(idx) if idx < rt.ui.shelf_items.len() => {
                                rt.ui.shelf_selected_index = idx;
                                rt.drag_candidate = Some(DragCandidate::ShelfItem {
                                    sx: px,
                                    sy: y,
                                    idx,
                                });
                                SetCapture(hwnd);
                                ensure_anim_timer(rt);
                                render_and_present(rt);
                                return;
                            }
                            HoverTarget::ShelfDragAll if !rt.ui.shelf_items.is_empty() => {
                                rt.drag_candidate = Some(DragCandidate::ShelfAll { sx: px, sy: y });
                                SetCapture(hwnd);
                                return;
                            }
                            HoverTarget::FilesRow(idx) if idx < rt.ui.file_search_hits.len() => {
                                let was_previewed =
                                    rt.ui.preview_open && rt.ui.file_search_selected_index == idx;
                                rt.ui.file_search_selected_index = idx;
                                rt.drag_candidate = Some(DragCandidate::FileSearchItem {
                                    sx: px,
                                    sy: y,
                                    idx,
                                    was_previewed,
                                });
                                SetCapture(hwnd);
                                ensure_anim_timer(rt);
                                render_and_present(rt);
                                return;
                            }
                            _ => {}
                        }
                    }
                    rt.drag_candidate = None;
                    pending_popup = handle_left_click(rt, px, y);
                }
            });
            if let Some(menu) = pending_popup {
                run_pending_popup_menu(menu);
            }
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let (x, y) = to_panel_coords(hwnd, lparam);
            let mut pending_file_search_action: Option<PendingPopupMenu> = None;
            APP.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut rt) = *guard {
                        let px = to_island_local_x(rt, x);
                        if unified::active(rt) { return; }
                        if rt.drag_candidate.take().is_some() {
                            let _ = ReleaseCapture();
                        }
                        if rt.preview_pan_drag.take().is_some() {
                            rt.ui.preview_panning = false;
                            let _ = ReleaseCapture();
                        }
                        if rt.ui.visibility != IslandVisibility::Expanded {
                            return;
                        }
                        match hit_test_hover(rt, px, y) {
                            HoverTarget::Row(idx)
                                if idx < rt.ui.items.len()
                                    && !rt.ui.batch_mode
                                    && !is_key_down(VK_CONTROL.0) =>
                            {
                                // Double-click on any clipboard row copies/pastes directly!
                                rt.ui.selected_index = idx;
                                copy_selected_item(rt, is_key_down(VK_SHIFT.0));
                            }
                            HoverTarget::NotifRow(idx) => {
                                if let Some(notif) = rt.ui.notifications.get(idx).cloned() {
                                    rt.ui.notif_selected_index = idx;
                                    if notif.can_activate_source() && !is_key_down(VK_SHIFT.0) {
                                        rt.notif_feed.mark_read_ids(&notif.effective_ids());
                                        refresh_notifications_view(rt);
                                        collapse_to_pill(rt);
                                        let _ = activate_notification_window(&notif);
                                    } else {
                                        copy_notification_item(
                                            rt,
                                            &notif,
                                            notif.otp_code.is_some() && !is_key_down(VK_SHIFT.0),
                                        );
                                    }
                                }
                            }
                            HoverTarget::FilesRow(idx) => {
                                if let Some(hit) = rt.ui.file_search_hits.get(idx).cloned() {
                                    rt.ui.file_search_selected_index = idx;
                                    let query = rt.ui.search_query.clone();
                                    remember_file_search_query(rt, &query);
                                    pending_file_search_action =
                                        Some(PendingPopupMenu::FileSearchOpen {
                                            path: PathBuf::from(&hit.path),
                                            reveal: is_key_down(VK_SHIFT.0),
                                        });
                                }
                            }
                            HoverTarget::PreviewBody
                                if !rt.ui.is_notifications_view()
                                    && !rt.ui.is_files_view()
                                    && rt
                                        .ui
                                        .preview_item()
                                        .is_some_and(|i| {
                                            i.item_type == ItemType::Image
                                                && !is_sensitive_locked(rt, i)
                                        }) =>
                            {
                                // Double-click on zoomed/panned image resets smoothly to 100%;
                                // double-click at 100% zooms into 200% anchored at the cursor!
                                if (rt.ui.preview_zoom - 1.0).abs() > 0.02
                                    || rt.ui.preview_pan_x.abs() > 0.5
                                    || rt.ui.preview_pan_y.abs() > 0.5
                                {
                                    rt.ui.reset_zoom_and_pan();
                                } else if let Some(((img_l, img_t, img_w, img_h), (eff_w, eff_h))) =
                                    preview_image_viewport_and_eff_dims(rt)
                                {
                                    let rel_x = (px - (img_l + img_w * 0.5))
                                        .clamp(-img_w * 0.5, img_w * 0.5);
                                    let rel_y = (y - (img_t + img_h * 0.5))
                                        .clamp(-img_h * 0.5, img_h * 0.5);
                                    rt.ui.zoom_preview_around(
                                        rel_x, rel_y, 2.0, img_w, img_h, eff_w, eff_h,
                                    );
                                }
                                ensure_anim_timer(rt);
                                render_and_present(rt);
                            }
                            _ => {}
                        }
                    }
                }
            });
            if let Some(menu) = pending_file_search_action {
                run_pending_popup_menu(menu);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut pending_file_search_action: Option<PendingPopupMenu> = None;
            APP.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut rt) = *guard {
                    if rt.preview_pan_drag.take().is_some() {
                        rt.ui.preview_panning = false;
                        let _ = ReleaseCapture();
                        return;
                    }
                    if let Some(cand) = rt.drag_candidate.take() {
                        let _ = ReleaseCapture();
                        let shift = is_key_down(VK_SHIFT.0);
                        match cand {
                            DragCandidate::ClipboardItem { idx, was_previewed, .. } => {
                                if let Some(item) = rt.ui.items.get(idx) {
                                    let preview_on_click =
                                        (!rt.ui.is_horizontal() || item.item_type == ItemType::Image)
                                            && !shift;
                                    if preview_on_click {
                                        if was_previewed {
                                            set_preview_open(rt, false);
                                        } else {
                                            rt.ui.selected_index = idx;
                                            rt.ui.reset_preview_transform();
                                            set_preview_open(rt, true);
                                        }
                                    } else {
                                        rt.ui.selected_index = idx;
                                        copy_selected_item(rt, shift);
                                    }
                                }
                            }
                            DragCandidate::ShelfItem { idx, .. } => {
                                let paths = rt.ui.shelf_action_paths(Some(idx));
                                copy_shelf_paths_to_clipboard(rt, &paths);
                            }
                            DragCandidate::ShelfAll { .. } => {
                                let paths = rt.ui.shelf_action_paths(None);
                                copy_shelf_paths_to_clipboard(rt, &paths);
                            }
                            DragCandidate::FileSearchItem {
                                idx,
                                was_previewed,
                                ..
                            } => {
                                if let Some(hit) = rt.ui.file_search_hits.get(idx).cloned() {
                                    rt.ui.file_search_selected_index = idx;
                                    let query = rt.ui.search_query.clone();
                                    remember_file_search_query(rt, &query);
                                    if !shift && !rt.ui.is_horizontal() {
                                        set_preview_open(rt, !was_previewed);
                                    } else {
                                        pending_file_search_action =
                                            Some(PendingPopupMenu::FileSearchOpen {
                                                path: PathBuf::from(&hit.path),
                                                reveal: shift,
                                            });
                                    }
                                }
                            }
                        }
                    }
                    }
                }
            });
            if let Some(menu) = pending_file_search_action {
                run_pending_popup_menu(menu);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = to_panel_coords(hwnd, lparam);
            enum DragLaunch {
                Clipboard { item_id: String, payload: DragPayload },
                Shelf { paths: Vec<PathBuf> },
                FileSearch { paths: Vec<PathBuf> },
            }
            // Prepare OLE Drag-Out outside the APP RefCell borrow because DoDragDrop runs a modal loop!
            let mut drag_to_launch: Option<DragLaunch> = None;
            APP.with(|slot| {
                let Ok(mut borrow) = slot.try_borrow_mut() else {
                    return;
                };
                if let Some(ref mut rt) = *borrow {
                    let px = to_island_local_x(rt, x);
                    if let Some((last_px, last_py)) = rt.preview_pan_drag {
                        if (wparam.0 & MK_LBUTTON.0 as usize) != 0 {
                            let dx = px - last_px;
                            let dy = y - last_py;
                            rt.preview_pan_drag = Some((px, y));
                            if dx.abs() > 0.01 || dy.abs() > 0.01 {
                                rt.ui.preview_pan_x += dx;
                                rt.ui.preview_pan_y += dy;
                                if let Some(((_, _, img_w, img_h), (eff_w, eff_h))) =
                                    preview_image_viewport_and_eff_dims(rt)
                                {
                                    rt.ui.clamp_preview_pan(img_w, img_h, eff_w, eff_h);
                                }
                                rt.ui.anim.preview_pan_x_vis = rt.ui.preview_pan_x;
                                rt.ui.anim.preview_pan_y_vis = rt.ui.preview_pan_y;
                                render_and_present(rt);
                            }
                            return;
                        } else {
                            rt.preview_pan_drag = None;
                            rt.ui.preview_panning = false;
                            let _ = ReleaseCapture();
                        }
                    }
                    if (wparam.0 & MK_LBUTTON.0 as usize) != 0 {
                        if let Some(cand) = rt.drag_candidate {
                            let (sx, sy) = match cand {
                                DragCandidate::ClipboardItem { sx, sy, .. }
                                | DragCandidate::ShelfItem { sx, sy, .. }
                                | DragCandidate::ShelfAll { sx, sy }
                                | DragCandidate::FileSearchItem { sx, sy, .. } => (sx, sy),
                            };
                            if (px - sx).hypot(y - sy) >= 6.0 {
                                rt.drag_candidate = None;
                                let _ = ReleaseCapture();
                                match cand {
                                    DragCandidate::ClipboardItem { idx, .. } => {
                                        if let Some(item) = rt.ui.items.get(idx).cloned() {
                                            if let Some(payload) = build_drag_payload(rt, &item) {
                                                drag_to_launch = Some(DragLaunch::Clipboard {
                                                    item_id: item.id,
                                                    payload,
                                                });
                                            }
                                        }
                                    }
                                    DragCandidate::ShelfItem { idx, .. } => {
                                        let paths = rt.ui.shelf_action_paths(Some(idx));
                                        if !paths.is_empty() {
                                            drag_to_launch = Some(DragLaunch::Shelf { paths });
                                        }
                                    }
                                    DragCandidate::ShelfAll { .. } => {
                                        let paths = rt.ui.shelf_action_paths(None);
                                        if !paths.is_empty() {
                                            drag_to_launch = Some(DragLaunch::Shelf { paths });
                                        }
                                    }
                                    DragCandidate::FileSearchItem { idx, .. } => {
                                        if let Some(hit) = rt.ui.file_search_hits.get(idx) {
                                            let path = PathBuf::from(&hit.path);
                                            if path.exists() {
                                                drag_to_launch = Some(DragLaunch::FileSearch {
                                                    paths: vec![path],
                                                });
                                            }
                                        }
                                    }
                                }
                                return;
                            }
                        }
                    } else if rt.drag_candidate.take().is_some() {
                        let _ = ReleaseCapture();
                    }

                    let next_hover = hit_test_hover(rt, px, y);
                    let changed = rt.ui.hover != next_hover;
                    if changed {
                        rt.ui.hover = next_hover;
                        if rt.ui.active_tooltip.is_some() {
                            rt.ui.active_tooltip = None;
                        }
                        if IslandUiModel::header_tooltip_text(next_hover, rt.engine.is_paused())
                            .is_some()
                        {
                            let _ = SetTimer(hwnd, TIMER_TOOLTIP, 400, None);
                        } else {
                            let _ = KillTimer(hwnd, TIMER_TOOLTIP);
                        }
                        render_and_present(rt);
                    }
                }
            });

            if let Some(launch) = drag_to_launch {
                // Temporarily make the Island click-through while dragging out so the cursor
                // passes cleanly to any target app underneath and never triggers self-drop.
                let prev_ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                let _ = SetWindowLongPtrW(
                    hwnd,
                    GWL_EXSTYLE,
                    prev_ex | WS_EX_TRANSPARENT.0 as isize,
                );
                APP.with(|slot| {
                    if let Ok(mut guard) = slot.try_borrow_mut() {
                        if let Some(ref mut rt) = *guard {
                            rt.ole_drag_active = true;
                            set_trigger_timer_active(rt, false);
                        }
                    }
                });
                match launch {
                    DragLaunch::Clipboard { item_id, payload } => {
                        let dropped = start_ole_drag(payload);
                        let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, prev_ex);
                        APP.with(|slot| {
                            if let Ok(mut guard) = slot.try_borrow_mut() {
                                if let Some(ref mut rt) = *guard {
                                    rt.ole_drag_active = false;
                                    if dropped {
                                        let _ = rt.engine.mark_used(&item_id);
                                        if !rt.ui.preview_pinned {
                                            collapse_to_pill(rt);
                                            trigger_pill_toast(rt, "已拖放");
                                        }
                                    }
                                }
                            }
                        });
                    }
                    DragLaunch::Shelf { paths } => {
                        let count = paths.len();
                        let dropped = start_ole_drag(DragPayload::Files(paths.clone()));
                        let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, prev_ex);
                        APP.with(|slot| {
                            if let Ok(mut guard) = slot.try_borrow_mut() {
                                if let Some(ref mut rt) = *guard {
                                    rt.ole_drag_active = false;
                                    if dropped {
                                        if rt.engine.config().shelf.auto_clear_after_drag {
                                            remove_shelf_paths(rt, &paths);
                                        }
                                        if !rt.ui.preview_pinned {
                                            collapse_to_pill(rt);
                                            trigger_pill_toast(rt, &format!("已拖出 {count} 个文件"));
                                        } else {
                                            render_and_present(rt);
                                        }
                                    }
                                }
                            }
                        });
                    }
                    DragLaunch::FileSearch { paths } => {
                        let dropped = start_ole_drag(DragPayload::Files(paths));
                        let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, prev_ex);
                        APP.with(|slot| {
                            if let Ok(mut guard) = slot.try_borrow_mut() {
                                if let Some(ref mut rt) = *guard {
                                    rt.ole_drag_active = false;
                                    if dropped && !rt.ui.preview_pinned {
                                        collapse_to_pill(rt);
                                        trigger_pill_toast(rt, "已拖出文件");
                                    }
                                }
                            }
                        });
                    }
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let (x, y) = to_panel_coords(hwnd, lparam);
            let mut pending_popup: Option<PendingPopupMenu> = None;
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    if rt.ui.visibility == IslandVisibility::Expanded {
                        let px = to_island_local_x(rt, x);
                        if rt.ui.is_shelf_view() {
                            if let HoverTarget::ShelfRow(idx) | HoverTarget::ShelfRemove(idx) =
                                hit_test_hover(rt, px, y)
                            {
                                rt.ui.shelf_selected_index = idx;
                                ensure_anim_timer(rt);
                                render_and_present(rt);
                                pending_popup = Some(PendingPopupMenu::ShelfContext(idx));
                            }
                        } else if rt.ui.is_files_view() {
                            if let HoverTarget::FilesRow(idx) = hit_test_hover(rt, px, y) {
                                if idx < rt.ui.file_search_hits.len() {
                                    rt.ui.file_search_selected_index = idx;
                                    ensure_anim_timer(rt);
                                    render_and_present(rt);
                                    pending_popup = Some(PendingPopupMenu::FileSearchContext(idx));
                                }
                            }
                        } else if rt.ui.is_notifications_view() {
                            if let HoverTarget::NotifRow(idx)
                            | HoverTarget::NotifCopyOtp(idx)
                            | HoverTarget::NotifDismiss(idx) = hit_test_hover(rt, px, y)
                            {
                                if let Some(notif) = rt.ui.notifications.get(idx) {
                                    let app_name = notif.app_name.clone();
                                    rt.ui.notif_selected_index = idx;
                                    ensure_anim_timer(rt);
                                    render_and_present(rt);
                                    pending_popup = Some(PendingPopupMenu::NotifContext {
                                        idx,
                                        app_name,
                                    });
                                }
                            }
                        } else if matches!(
                            rt.ui.active_view,
                            IslandView::Clipboard | IslandView::Calendar
                        ) {
                            if let HoverTarget::Row(idx) | HoverTarget::RowAction(idx, _) =
                                hit_test_hover(rt, px, y)
                            {
                                rt.ui.selected_index = idx;
                                refresh_preview_data(rt);
                                ensure_anim_timer(rt);
                                render_and_present(rt);
                                pending_popup = Some(PendingPopupMenu::ClipboardContext {
                                    idx,
                                    anchor: None,
                                });
                            }
                        }
                    }
                }
            });
            if let Some(menu) = pending_popup {
                run_pending_popup_menu(menu);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
            let mut wheel_pt = POINT {
                x: (lparam.0 & 0xFFFF) as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            let _ = ScreenToClient(hwnd, &mut wheel_pt);
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    if rt.ui.visibility == IslandVisibility::Expanded {
                        if unified::active(rt) {
                            unified::scroll(rt, -(delta.signum() as isize));
                            return;
                        }
                        let zooming_preview = rt.ui.preview_open
                            && rt.ui.hover.is_preview()
                            && rt
                                .ui
                                .preview_item()
                                .map(|i| i.item_type == ItemType::Image && !is_sensitive_locked(rt, i))
                                .unwrap_or(false);
                        if zooming_preview {
                            let scale = rt.panel_scale;
                            let lx = wheel_pt.x as f32 / scale - IslandUiModel::SHADOW_PAD_X as f32;
                            let ly =
                                wheel_pt.y as f32 / scale - IslandUiModel::SHADOW_PAD_TOP as f32;
                            let px = to_island_local_x(rt, lx);
                            let factor = (1.18_f32).powf(delta as f32 / 120.0);
                            let mut next_z = (rt.ui.preview_zoom * factor).clamp(
                                IslandUiModel::PREVIEW_ZOOM_MIN,
                                IslandUiModel::PREVIEW_ZOOM_MAX,
                            );
                            if (next_z - 1.0).abs() < 0.03 {
                                next_z = 1.0;
                            }
                            if let Some(((img_l, img_t, img_w, img_h), (eff_w, eff_h))) =
                                preview_image_viewport_and_eff_dims(rt)
                            {
                                let rel_x =
                                    (px - (img_l + img_w * 0.5)).clamp(-img_w * 0.5, img_w * 0.5);
                                let rel_y =
                                    (ly - (img_t + img_h * 0.5)).clamp(-img_h * 0.5, img_h * 0.5);
                                rt.ui.zoom_preview_around(
                                    rel_x, rel_y, next_z, img_w, img_h, eff_w, eff_h,
                                );
                            } else {
                                rt.ui.preview_zoom = next_z;
                            }
                            ensure_anim_timer(rt);
                            render_and_present(rt);
                        } else {
                            // High-resolution Precision Touchpad wheel accumulation (120 = 1 notch).
                            rt.ui.wheel_accum += delta as i32;
                            let notches = rt.ui.wheel_accum / 60;
                            if notches != 0 {
                                rt.ui.wheel_accum -= notches * 60;
                                let dir = if notches > 0 { -1isize } else { 1isize };
                                let count = notches.unsigned_abs() as isize;
                                if rt.ui.is_notifications_view() {
                                    rt.ui.scroll_notifs_by(dir * count);
                                } else if rt.ui.is_shelf_view() {
                                    rt.ui.scroll_shelf_by(dir * count);
                                } else if rt.ui.is_files_view() {
                                    rt.ui.scroll_file_search_by(dir * count);
                                } else {
                                    if dir > 0 {
                                        load_more(rt, 1);
                                    }
                                    rt.ui.scroll_by(dir * count);
                                }
                                ensure_anim_timer(rt);
                                render_and_present(rt);
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_SYSKEYDOWN => {
            let vk = wparam.0 as u16;
            let mut handled = false;
            let mut pending_popup: Option<PendingPopupMenu> = None;
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    if rt.ui.visibility == IslandVisibility::Expanded
                        && is_key_down(VK_MENU.0)
                        && (b'1' as u16..=b'9' as u16).contains(&vk)
                    {
                        let offset = (vk - b'1' as u16) as usize;
                        if unified::active(rt) {
                            handled = true;
                            let idx = rt.search_page.as_ref().unwrap().offset + offset;
                            pending_popup = unified::click(rt, HoverTarget::UnifiedRow(idx));
                            return;
                        }
                        if rt.ui.is_notifications_view() {
                            let target = rt.ui.notif_scroll_offset + offset;
                            if let Some(notif) = rt.ui.notifications.get(target).cloned() {
                                rt.ui.notif_selected_index = target;
                                if notif.is_group_header() {
                                    toggle_notif_group_at(rt, target, &notif);
                                } else {
                                    pending_popup = trigger_notification_primary_action(
                                        rt,
                                        &notif,
                                        is_key_down(VK_SHIFT.0),
                                        false,
                                    );
                                }
                                handled = true;
                            }
                        } else if rt.ui.is_shelf_view() {
                            let target = rt.ui.shelf_scroll_offset + offset;
                            if let Some(item) = rt.ui.shelf_items.get(target).cloned() {
                                rt.ui.shelf_selected_index = target;
                                copy_shelf_paths_to_clipboard(rt, &[item.path]);
                                handled = true;
                            }
                        } else {
                            let target = rt.ui.scroll_offset + offset;
                            if target < rt.ui.items.len() {
                                rt.ui.selected_index = target;
                                copy_selected_item(rt, is_key_down(VK_SHIFT.0));
                                handled = true;
                            }
                        }
                    }
                }
            });
            if let Some(action) = pending_popup {
                run_pending_popup_menu(action);
            }
            if handled {
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let mut pending_popup: Option<PendingPopupMenu> = None;
            APP.with(|slot| {
                if let Some(ref mut rt) = *slot.borrow_mut() {
                    if rt.ui.visibility != IslandVisibility::Expanded {
                        return;
                    }
                    let ctrl = is_key_down(VK_CONTROL.0);
                    let shift = is_key_down(VK_SHIFT.0);
                    if unified::key(rt, vk, ctrl, shift, &mut pending_popup) { return; }
                    if ctrl {
                        if shift && vk == VK_N.0 {
                            pending_popup = Some(PendingPopupMenu::QuickNote);
                            return;
                        }
                        if shift && vk == VK_F.0 && rt.ui.active_view == IslandView::Clipboard {
                            pending_popup = Some(PendingPopupMenu::SearchAll);
                            return;
                        }
                        if vk == VK_OEM_COMMA.0 {
                            collapse_to_pill(rt);
                            open_settings_from_runtime(rt);
                            return;
                        }
                        if vk == VK_F.0 || (vk == VK_A.0 && !rt.ui.search_query.is_empty()) {
                            rt.ui.search_select_all();
                            rt.ui.caret_visible = true;
                            render_and_present(rt);
                            return;
                        }
                        if vk == VK_J.0 || vk == VK_N.0 || vk == VK_K.0 {
                            let step = if vk == VK_K.0 { -1 } else { 1 };
                            if rt.ui.is_shelf_view() {
                                rt.ui.move_shelf_selection(step);
                            } else if rt.ui.is_notifications_view() {
                                rt.ui.move_notif_selection(step);
                            } else {
                                load_more(rt, step);
                                rt.ui.move_selection(step);
                                refresh_preview_data(rt);
                            }
                            ensure_anim_timer(rt);
                            render_and_present(rt);
                            return;
                        }
                        if vk == VK_V.0 {
                            if let Some(pasted) = read_clipboard_plain_text(hwnd) {
                                if rt.ui.search_insert_str(&pasted) {
                                    rt.ui.caret_visible = true;
                                    restart_results(rt);
                                    render_and_present(rt);
                                }
                            }
                            return;
                        }
                        if matches!(
                            rt.ui.active_view,
                            IslandView::Clipboard | IslandView::Calendar
                        ) {
                            if vk == VK_RETURN.0 && !rt.ui.items.is_empty() {
                                let idx = rt.ui.selected_index.min(rt.ui.items.len() - 1);
                                let anchor = compute_item_menu_anchor(rt, idx);
                                pending_popup =
                                    Some(PendingPopupMenu::ClipboardContext { idx, anchor });
                                return;
                            }
                            if vk == VK_Z.0 && rt.engine.can_undo_delete() {
                                trigger_undo_delete(rt);
                                return;
                            }
                            if vk == VK_P.0 {
                                if let Some(item) = rt.ui.selected_item().cloned() {
                                    let _ = rt.engine.set_pinned(&item.id, !item.pinned);
                                    refresh_list(rt);
                                    render_and_present(rt);
                                }
                                return;
                            }
                            if vk == VK_D.0 {
                                if let Some(item) = rt.ui.selected_item().cloned() {
                                    let _ = rt.engine.set_favorite(&item.id, !item.favorite);
                                    refresh_list(rt);
                                    render_and_present(rt);
                                }
                                return;
                            }
                            if vk == VK_O.0 {
                                if let Some(item) = rt.ui.selected_item().cloned() {
                                    if item.item_type == ItemType::Link {
                                        let url = item.link_url.unwrap_or(item.preview);
                                        if open_url_in_browser(&url) {
                                            collapse_to_pill(rt);
                                            trigger_pill_toast(rt, "已打开链接");
                                        }
                                    }
                                }
                                return;
                            }
                        }
                    }

                    // Full search-box cursor editing whenever search text is active
                    if !rt.ui.search_query.is_empty() {
                        if vk == VK_LEFT.0 {
                            rt.ui.search_move_cursor(-1);
                            rt.ui.caret_visible = true;
                            render_and_present(rt);
                            return;
                        } else if vk == VK_RIGHT.0 {
                            rt.ui.search_move_cursor(1);
                            rt.ui.caret_visible = true;
                            render_and_present(rt);
                            return;
                        } else if vk == VK_HOME.0 {
                            rt.ui.search_home();
                            rt.ui.caret_visible = true;
                            render_and_present(rt);
                            return;
                        } else if vk == VK_END.0 {
                            rt.ui.search_end();
                            rt.ui.caret_visible = true;
                            render_and_present(rt);
                            return;
                        } else if vk == VK_BACK.0 {
                            if rt.ui.search_backspace() {
                                rt.ui.caret_visible = true;
                                restart_results(rt);
                                render_and_present(rt);
                            }
                            return;
                        } else if vk == VK_DELETE.0 {
                            if rt.ui.search_delete_forward() {
                                rt.ui.caret_visible = true;
                                restart_results(rt);
                                render_and_present(rt);
                            }
                            return;
                        }
                    }

                    if rt.ui.is_shelf_view() {
                        if ctrl && vk == VK_C.0 {
                            let row = rt.ui.shelf_marked.is_empty().then_some(rt.ui.shelf_selected_index);
                            let paths = rt.ui.shelf_action_paths(row);
                            copy_shelf_paths_to_clipboard(rt, &paths);
                        } else if ctrl && vk == VK_Z.0 {
                            undo_shelf_removal(rt);
                        } else if vk == VK_ESCAPE.0 {
                            if !rt.ui.shelf_marked.is_empty() {
                                rt.ui.reset_shelf_marks();
                                render_and_present(rt);
                            } else if !rt.ui.search_query.is_empty() {
                                rt.ui.search_clear();
                                rt.ui.caret_visible = true;
                                restart_results(rt);
                                render_and_present(rt);
                            } else {
                                rt.ui.active_view = IslandView::Clipboard;
                                rt.ui.anim.sel_y_initialized = false;
                                rt.ui.anim.sel_x_initialized = false;
                                rt.ui.anim.clear_refill();
                                rt.ui.anim.scroll_visual_initialized = false;
                                refresh_list(rt);
                                render_and_present(rt);
                            }
                        } else if vk == VK_DOWN.0 || vk == VK_RIGHT.0 {
                            rt.ui.move_shelf_selection(1);
                            ensure_anim_timer(rt);
                            render_and_present(rt);
                        } else if vk == VK_UP.0 || vk == VK_LEFT.0 {
                            rt.ui.move_shelf_selection(-1);
                            ensure_anim_timer(rt);
                            render_and_present(rt);
                        } else if vk == VK_RETURN.0 {
                            if let Some(item) = rt.ui.selected_shelf_item() {
                                pending_popup = Some(PendingPopupMenu::FileSearchOpen {
                                    path: item.path.clone(),
                                    reveal: shift,
                                });
                            }
                        } else if vk == VK_DELETE.0 && rt.ui.search_query.is_empty() {
                            if let Some(item) = rt.ui.selected_shelf_item().cloned() {
                                let pos = rt.ui.shelf_selected_index;
                                let prev_scroll = rt.ui.shelf_scroll_offset;
                                let paths = if rt.ui.shelf_marked.is_empty() {
                                    vec![item.path]
                                } else {
                                    rt.ui.shelf_scope().map(|it| it.path.clone()).collect()
                                };
                                remove_shelf_paths(rt, &paths);
                                if rt.ui.shelf_scroll_offset == prev_scroll
                                    && pos < rt.ui.shelf_items.len()
                                {
                                    rt.ui.anim.trigger_refill(pos);
                                    ensure_anim_timer(rt);
                                }
                                render_and_present(rt);
                            }
                        }
                        return;
                    }

                    if rt.ui.is_files_view() {
                        if vk == VK_ESCAPE.0 {
                            if rt.ui.preview_open {
                                set_preview_open(rt, false);
                            } else if !rt.ui.search_query.is_empty() {
                                let query = rt.ui.search_query.clone();
                                remember_file_search_query(rt, &query);
                                rt.ui.search_clear();
                                rt.ui.caret_visible = true;
                                restart_results(rt);
                                render_and_present(rt);
                            } else {
                                rt.ui.active_view = IslandView::Clipboard;
                                rt.ui.anim.sel_y_initialized = false;
                                rt.ui.anim.sel_x_initialized = false;
                                rt.ui.anim.clear_refill();
                                rt.ui.anim.scroll_visual_initialized = false;
                                refresh_list(rt);
                                render_and_present(rt);
                            }
                        } else if vk == VK_DOWN.0 || vk == VK_RIGHT.0 {
                            rt.ui.move_file_search_selection(1);
                            if rt.ui.preview_open {
                                refresh_preview_data(rt);
                            }
                            ensure_anim_timer(rt);
                            render_and_present(rt);
                        } else if vk == VK_UP.0 || vk == VK_LEFT.0 {
                            rt.ui.move_file_search_selection(-1);
                            if rt.ui.preview_open {
                                refresh_preview_data(rt);
                            }
                            ensure_anim_timer(rt);
                            render_and_present(rt);
                        } else if vk == VK_RETURN.0 {
                            if !rt.ui.search_query.trim().is_empty() {
                                let query = rt.ui.search_query.clone();
                                remember_file_search_query(rt, &query);
                            }
                            if let Some(hit) = rt
                                .ui
                                .file_search_hits
                                .get(rt.ui.file_search_selected_index)
                                .cloned()
                            {
                                let path = PathBuf::from(&hit.path);
                                pending_popup = Some(PendingPopupMenu::FileSearchOpen {
                                    path,
                                    reveal: shift,
                                });
                            } else if !rt.ui.file_search_status.running {
                                // Enter opens a selected result; it must never start the elevated
                                // service installer. Authorization is only requested by an
                                // explicit click on the "开启" button.
                                rt.ui.toast_message =
                                    Some("文件搜索服务未启动，请点击「开启」授权".to_string());
                                render_and_present(rt);
                            }
                        }
                        return;
                    }

                    if rt.ui.is_notifications_view() {
                        if vk == VK_TAB.0 {
                            rt.ui.notif_filter = match rt.ui.notif_filter {
                                NotifFilter::All => NotifFilter::Unread,
                                NotifFilter::Unread => NotifFilter::All,
                            };
                            restart_results(rt);
                            render_and_present(rt);
                        } else if vk == VK_ESCAPE.0 {
                            if !rt.ui.search_query.is_empty() {
                                rt.ui.search_clear();
                                rt.ui.caret_visible = true;
                                restart_results(rt);
                                render_and_present(rt);
                            } else if !rt.ui.expanded_notif_groups.is_empty() {
                                rt.ui.expanded_notif_groups.clear();
                                refresh_notifications_view(rt);
                                render_and_present(rt);
                            } else {
                                rt.ui.active_view = IslandView::Clipboard;
                                rt.ui.anim.sel_y_initialized = false;
                                rt.ui.anim.sel_x_initialized = false;
                                rt.ui.anim.clear_refill();
                                rt.ui.anim.scroll_visual_initialized = false;
                                refresh_list(rt);
                                render_and_present(rt);
                            }
                        } else if vk == VK_DOWN.0 || vk == VK_RIGHT.0 {
                            rt.ui.move_notif_selection(1);
                            ensure_anim_timer(rt);
                            render_and_present(rt);
                        } else if vk == VK_UP.0 || vk == VK_LEFT.0 {
                            rt.ui.move_notif_selection(-1);
                            ensure_anim_timer(rt);
                            render_and_present(rt);
                        } else if vk == VK_RETURN.0 {
                            if let Some(notif) = rt.ui.selected_notification().cloned() {
                                if notif.is_group_header() {
                                    let idx = rt.ui.notif_selected_index;
                                    toggle_notif_group_at(rt, idx, &notif);
                                } else {
                                    pending_popup = trigger_notification_primary_action(
                                        rt, &notif, shift, false,
                                    );
                                }
                            }
                        } else if vk == VK_DELETE.0 && rt.ui.search_query.is_empty() {
                            if let Some(notif) = rt.ui.selected_notification().cloned() {
                                let pos = rt.ui.notif_selected_index;
                                let prev_scroll = rt.ui.notif_scroll_offset;
                                if notif.is_group_header() {
                                    rt.ui.expanded_notif_groups.remove(&notif.dedup_key());
                                }
                                rt.notif_feed.dismiss_ids(&notif.effective_ids());
                                refresh_notifications_view(rt);
                                if rt.ui.notif_scroll_offset == prev_scroll
                                    && pos < rt.ui.notifications.len()
                                {
                                    rt.ui.anim.trigger_refill(pos);
                                    ensure_anim_timer(rt);
                                }
                                render_and_present(rt);
                            }
                        }
                        return;
                    }

                    if vk == VK_TAB.0 {
                        if rt.ui.is_calendar_view() {
                            let cur = DayPart::ALL
                                .iter()
                                .position(|p| *p == rt.ui.cal_day_part)
                                .unwrap_or(0) as isize;
                            let next = (cur + if shift { -1 } else { 1 })
                                .rem_euclid(DayPart::ALL.len() as isize)
                                as usize;
                            rt.ui.cal_day_part = DayPart::ALL[next];
                            rt.ui.cal_selected_hour = None;
                        } else {
                            rt.ui.cycle_filter(if shift { -1 } else { 1 });
                        }
                        restart_results(rt);
                        render_and_present(rt);
                    } else if vk == VK_ESCAPE.0 {
                        if rt.ui.preview_open {
                            set_preview_open(rt, false);
                        } else if !rt.ui.search_query.is_empty() {
                            rt.ui.search_clear();
                            rt.ui.caret_visible = true;
                            restart_results(rt);
                            render_and_present(rt);
                        } else if rt.ui.is_calendar_view()
                            && (rt.ui.cal_selected_hour.is_some()
                                || rt.ui.cal_day_part != DayPart::All)
                        {
                            rt.ui.cal_selected_hour = None;
                            rt.ui.cal_day_part = DayPart::All;
                            restart_results(rt);
                            render_and_present(rt);
                        } else if rt.ui.is_calendar_view() && rt.ui.cal_show_month_grid {
                            rt.ui.cal_show_month_grid = false;
                            render_and_present(rt);
                        } else if rt.ui.batch_mode {
                            rt.ui.clear_batch();
                            render_and_present(rt);
                        } else {
                            collapse_to_pill(rt);
                        }
                    } else if rt.ui.is_calendar_view() && (vk == VK_LEFT.0 || vk == VK_RIGHT.0) {
                        rt.ui.shift_calendar_day(if vk == VK_LEFT.0 { -1 } else { 1 });
                        restart_results(rt);
                        render_and_present(rt);
                    } else if vk == VK_DOWN.0 || vk == VK_RIGHT.0 {
                        load_more(rt, 1);
                        rt.ui.move_selection(1);
                        refresh_preview_data(rt);
                        ensure_anim_timer(rt);
                        render_and_present(rt);
                    } else if vk == VK_UP.0 || vk == VK_LEFT.0 {
                        load_more(rt, -1);
                        rt.ui.move_selection(-1);
                        refresh_preview_data(rt);
                        ensure_anim_timer(rt);
                        render_and_present(rt);
                    } else if vk == VK_RETURN.0 {
                        copy_selected_item(rt, shift);
                    } else if vk == VK_DELETE.0 && rt.ui.search_query.is_empty() {
                        if let Some(item) = rt.ui.selected_item().cloned() {
                            delete_item_with_undo(rt, &item.id);
                        }
                    } else if vk == VK_SPACE.0 && rt.ui.search_query.is_empty() {
                        set_preview_open(rt, !rt.ui.preview_open);
                    } else if vk == VK_R.0
                        && rt.ui.preview_open
                        && rt.ui.search_query.is_empty()
                        && rt
                            .ui
                            .preview_item()
                            .map(|i| i.item_type == ItemType::Image)
                            .unwrap_or(false)
                    {
                        rt.ui.preview_rotation = (rt.ui.preview_rotation + 90) % 360;
                        rt.ui.preview_pan_x = 0.0;
                        rt.ui.preview_pan_y = 0.0;
                        ensure_anim_timer(rt);
                        render_and_present(rt);
                    }
                }
            });
            if let Some(action) = pending_popup {
                run_pending_popup_menu(action);
            }
            LRESULT(0)
        }
        WM_IME_STARTCOMPOSITION => {
            APP.with(|slot| {
                if let Some(ref rt) = *slot.borrow() {
                    let himc = ImmGetContext(hwnd);
                    if !himc.is_invalid() {
                        let scale = rt.panel_scale;
                        let start = if rt.ui.is_horizontal() { 314.0 } else { 12.0 };
                        let padding = if rt.ui.active_view == IslandView::Clipboard { 44.0 } else { 30.0 };
                        let x = ((rt.last_panel_ox + start + padding)
                            * scale)
                            .round() as i32;
                        let top = if rt.ui.is_horizontal() { 0.0 } else {
                            rt.ui.toolbar_top_y(rt.engine.is_paused(), rt.engine.runtime_state().fullscreen_detected)
                        };
                        let y = ((IslandUiModel::SHADOW_PAD_TOP as f32 + top + 32.0)
                            * scale)
                            .round() as i32;
                        let form = COMPOSITIONFORM {
                            dwStyle: CFS_POINT,
                            ptCurrentPos: POINT { x, y },
                            rcArea: RECT::default(),
                        };
                        let _ = ImmSetCompositionWindow(himc, &form);
                        let _ = ImmReleaseContext(hwnd, himc);
                    }
                }
            });
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                if !ch.is_control() {
                    APP.with(|slot| {
                        if let Some(ref mut rt) = *slot.borrow_mut() {
                            if rt.ui.visibility == IslandVisibility::Expanded {
                                let rotating_img = (ch == 'r' || ch == 'R')
                                    && rt.ui.preview_open
                                    && rt.ui.search_query.is_empty()
                                    && rt
                                        .ui
                                        .preview_item()
                                        .map(|i| i.item_type == ItemType::Image)
                                        .unwrap_or(false);
                                if (ch == ' ' && rt.ui.search_query.is_empty()) || rotating_img {
                                    return;
                                }
                                let mut buf = [0u8; 4];
                                let s = ch.encode_utf8(&mut buf);
                                if rt.ui.search_insert_str(s) {
                                    rt.ui.caret_visible = true;
                                    restart_results(rt);
                                    render_and_present(rt);
                                }
                            }
                        }
                    });
                }
            }
            LRESULT(0)
        }
        WM_DPICHANGED | windows::Win32::UI::WindowsAndMessaging::WM_DISPLAYCHANGE => {
            APP.with(|slot| {
                // Moving the layered window to another monitor can synchronously notify us.
                let Ok(mut current) = slot.try_borrow_mut() else { return };
                if let Some(ref mut rt) = *current {
                    rt.monitor_scale = None;
                    if msg != WM_DPICHANGED {
                        let r = rt.active_monitor;
                        rt.active_monitor = monitor_for_point(POINT {
                            x: r.left + (r.right - r.left) / 2,
                            y: r.top + (r.bottom - r.top) / 2,
                        }).0;
                    }
                    render_and_present(rt);
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => {
            uninstall_shell_hook(hwnd);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => {
            let shell_msg = APP.with(|slot| {
                slot.try_borrow()
                    .ok()
                    .and_then(|g| g.as_ref().and_then(|rt| rt.shell_hook_msg))
            });
            if shell_msg == Some(msg) {
                handle_shell_hook_event(wparam, lparam);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }
}

/// Converts `to_panel_coords` logical X (`client_x / scale - SHADOW_PAD_X`) into true
/// island-local X (`client_x / scale - last_panel_ox`), remaining pixel-accurate even while the
/// fixed-envelope HWND canvas holds expanded dimensions during expand/collapse/pill transitions.
#[inline]
fn to_island_local_x(rt: &AppRuntime, lx: f32) -> f32 {
    lx + IslandUiModel::SHADOW_PAD_X as f32 - rt.last_panel_ox
}

#[derive(Clone, Copy)]
struct CalendarGridGeom {
    left: f32,
    top: f32,
    prev_month: (f32, f32, f32, f32),
    next_month: (f32, f32, f32, f32),
    wk_top: f32,
    cells_top: f32,
    cell_w: f32,
    cell_h: f32,
}

struct CalendarIslandGeom {
    date_bar_top: f32,
    prev_day: (f32, f32, f32, f32),
    date_text: (f32, f32, f32, f32),
    next_day: (f32, f32, f32, f32),
    today_btn: (f32, f32, f32, f32),
    toggle_grid_btn: Option<(f32, f32, f32, f32)>,
    tag_add_btn: (f32, f32, f32, f32),
    nightly_btn: (f32, f32, f32, f32),
    day_parts: [(f32, f32, f32, f32); 4],
    hour_bar_area: (f32, f32, f32, f32),
    month_grid: Option<CalendarGridGeom>,
    list_left: f32,
    list_right: f32,
    list_top: f32,
    list_bottom: f32,
    row_h: f32,
}

#[inline]
fn hit_box(x: f32, y: f32, b: (f32, f32, f32, f32)) -> bool {
    x >= b.0 && x <= b.2 && y >= b.1 && y <= b.3
}

fn calendar_island_geom(ui: &IslandUiModel, paused: bool, fs: bool) -> CalendarIslandGeom {
    let (ew, eh) = ui.expanded_size();
    let horiz = ui.is_horizontal();
    let tb = ui.toolbar_top_y(paused, fs);

    let prev_day = (12.0, tb + 5.0, 34.0, tb + 31.0);
    let date_r = if horiz { 166.0 } else { 142.0 };
    let date_text = (34.0, tb + 5.0, date_r, tb + 31.0);
    let next_day = (date_r, tb + 5.0, date_r + 22.0, tb + 31.0);
    let today_btn = (date_r + 28.0, tb + 6.0, date_r + 64.0, tb + 30.0);
    let toggle_grid_btn = if horiz {
        None
    } else {
        Some((date_r + 70.0, tb + 6.0, date_r + 114.0, tb + 30.0))
    };
    let nightly_btn = (ew - 58.0, tb + 6.0, ew - 12.0, tb + 30.0);
    let tag_add_btn = (ew - 114.0, tb + 6.0, ew - 62.0, tb + 30.0);

    let dp_x0 = if horiz {
        IslandUiModel::CAL_HORIZ_SIDEBAR_W + 6.0
    } else {
        12.0
    };
    let dp_y0 = if horiz { tb + 39.0 } else { tb + 38.0 };
    let mut day_parts = [(0.0, 0.0, 0.0, 0.0); 4];
    for (i, slot) in day_parts.iter_mut().enumerate() {
        let l = dp_x0 + i as f32 * 42.0;
        *slot = (l, dp_y0, l + 38.0, dp_y0 + 20.0);
    }

    let hour_bar_area = if horiz {
        (dp_x0 + 174.0, tb + 39.0, ew - 12.0, tb + 59.0)
    } else {
        (12.0, tb + 62.0, ew - 12.0, tb + 80.0)
    };

    let list_bottom = eh - IslandUiModel::FOOTER_HEIGHT;
    let month_grid = if horiz || ui.cal_show_month_grid {
        let (gl, gt, gr, gb) = if horiz {
            (
                10.0,
                tb + IslandUiModel::CAL_DATE_BAR_H + 2.0,
                IslandUiModel::CAL_HORIZ_SIDEBAR_W - 6.0,
                list_bottom - 4.0,
            )
        } else {
            (
                12.0,
                tb + IslandUiModel::CAL_DATE_BAR_H + IslandUiModel::CAL_HOUR_BAR_H + 2.0,
                ew - 12.0,
                tb + IslandUiModel::CAL_DATE_BAR_H
                    + IslandUiModel::CAL_HOUR_BAR_H
                    + IslandUiModel::CAL_MONTH_GRID_H
                    - 4.0,
            )
        };
        let prev_month = (gr - 46.0, gt + 1.0, gr - 25.0, gt + 21.0);
        let next_month = (gr - 23.0, gt + 1.0, gr - 2.0, gt + 21.0);
        let wk_top = gt + 22.0;
        let cells_top = wk_top + 16.0;
        let cell_w = ((gr - gl) / 7.0).max(16.0);
        let cell_h = ((gb - cells_top) / 6.0).max(16.0);
        Some(CalendarGridGeom {
            left: gl,
            top: gt,
            prev_month,
            next_month,
            wk_top,
            cells_top,
            cell_w,
            cell_h,
        })
    } else {
        None
    };

    CalendarIslandGeom {
        date_bar_top: tb,
        prev_day,
        date_text,
        next_day,
        today_btn,
        toggle_grid_btn,
        tag_add_btn,
        nightly_btn,
        day_parts,
        hour_bar_area,
        month_grid,
        list_left: if horiz {
            IslandUiModel::CAL_HORIZ_SIDEBAR_W + 4.0
        } else {
            8.0
        },
        list_right: ew - 8.0,
        list_top: ui.list_top_y(paused, fs),
        list_bottom,
        row_h: ui.active_row_height(),
    }
}

fn hit_test_calendar(rt: &AppRuntime, x: f32, y: f32) -> HoverTarget {
    let paused = rt.engine.is_paused();
    let fs = rt.engine.runtime_state().fullscreen_detected;
    let g = calendar_island_geom(&rt.ui, paused, fs);
    if hit_box(x, y, g.prev_day) {
        return HoverTarget::CalPrevDay;
    }
    if hit_box(x, y, g.next_day) {
        return HoverTarget::CalNextDay;
    }
    if hit_box(x, y, g.today_btn) {
        return HoverTarget::CalToday;
    }
    if let Some(tg) = g.toggle_grid_btn {
        if hit_box(x, y, tg) {
            return HoverTarget::CalToggleGrid;
        }
    }
    if hit_box(x, y, g.tag_add_btn) {
        return HoverTarget::CalTagAdd;
    }
    if hit_box(x, y, g.nightly_btn) {
        return HoverTarget::CalNightlyDigest;
    }
    for (i, dp) in g.day_parts.iter().enumerate() {
        if hit_box(x, y, *dp) {
            return HoverTarget::CalDayPart(i);
        }
    }
    if hit_box(x, y, g.hour_bar_area) {
        let span = (g.hour_bar_area.2 - g.hour_bar_area.0).max(24.0);
        let h = (((x - g.hour_bar_area.0) / span) * 24.0).floor().clamp(0.0, 23.0) as u8;
        return HoverTarget::CalHourBar(h);
    }
    if let Some(mg) = g.month_grid {
        if hit_box(x, y, mg.prev_month) {
            return HoverTarget::CalGridPrevMonth;
        }
        if hit_box(x, y, mg.next_month) {
            return HoverTarget::CalGridNextMonth;
        }
        if x >= mg.left
            && x < mg.left + mg.cell_w * 7.0
            && y >= mg.cells_top
            && y < mg.cells_top + mg.cell_h * 6.0
        {
            let col = (((x - mg.left) / mg.cell_w).floor() as usize).min(6);
            let row = (((y - mg.cells_top) / mg.cell_h).floor() as usize).min(5);
            return HoverTarget::CalGridCell(row * 7 + col);
        }
    }
    if x >= g.list_left && x <= g.list_right && y >= g.list_top && y < g.list_bottom {
        let row = ((y - g.list_top) / g.row_h).floor() as usize;
        let idx = rt.ui.scroll_offset + row;
        if idx < rt.ui.items.len() {
            if !rt.ui.batch_mode {
                let r = g.list_right;
                if x >= r - 32.0 && x <= r - 6.0 {
                    return HoverTarget::RowAction(idx, RowAction::Delete);
                }
                if x >= r - 60.0 && x <= r - 34.0 {
                    return HoverTarget::RowAction(idx, RowAction::Favorite);
                }
                if x >= r - 88.0 && x <= r - 62.0 {
                    return HoverTarget::RowAction(idx, RowAction::Pin);
                }
                if x >= r - 116.0 && x <= r - 90.0 {
                    return HoverTarget::RowAction(idx, RowAction::Preview);
                }
            }
            return HoverTarget::Row(idx);
        }
    }
    HoverTarget::None
}

#[derive(Clone, Copy)]
struct FileEmptyCardLayout {
    zone_left: f32,
    zone_top: f32,
    zone_w: f32,
    zone_h: f32,
    content_top: f32,
    icon_size: f32,
    title_h: f32,
    show_desc: bool,
    desc_h: f32,
    gap_icon_title: f32,
    gap_title_desc: f32,
    cta_rect: Option<D2D_RECT_F>,
}

/// Shared geometry for the file-search empty-state card, mirroring the shelf empty state.
fn file_search_empty_card_layout(
    ox: f32,
    ew: f32,
    list_top: f32,
    list_bottom: f32,
    needs_cta: bool,
) -> FileEmptyCardLayout {
    let center_x = ox + ew * 0.5;
    let center_y = (list_top + list_bottom) * 0.5;
    let avail_h = (list_bottom - list_top).max(80.0);
    let zone_w = ((ew - 96.0).clamp(240.0, 560.0)).min((ew - 32.0).max(220.0));
    let max_zone_h = if needs_cta { 196.0 } else { 176.0 };
    let zone_h = (avail_h - 16.0).clamp(92.0, max_zone_h);
    let compact = if needs_cta { zone_h < 184.0 } else { zone_h < 150.0 };
    let icon_size = if compact { 40.0 } else { 48.0 };
    let title_h = if compact { 21.0 } else { 24.0 };
    let show_cta = needs_cta && zone_h >= 116.0;
    let show_desc = if needs_cta { zone_h >= 148.0 } else { zone_h >= 128.0 };
    let desc_h = if show_desc { if compact { 34.0 } else { 38.0 } } else { 0.0 };
    let gap_icon_title = if compact { 8.0 } else { 12.0 };
    let gap_title_desc = if show_desc { if compact { 2.0 } else { 4.0 } } else { 0.0 };
    let btn_h = if show_cta { 30.0 } else { 0.0 };
    let gap_before_cta = if show_cta {
        if show_desc {
            if compact { 6.0 } else { 8.0 }
        } else if compact {
            8.0
        } else {
            6.0
        }
    } else {
        0.0
    };
    let content_h =
        icon_size + gap_icon_title + title_h + gap_title_desc + desc_h + gap_before_cta + btn_h;
    let zone_top = center_y - zone_h * 0.5;
    let content_top = zone_top + ((zone_h - content_h) * 0.5).max(6.0);
    let cta_rect = if show_cta {
        let btn_w = (zone_w - 48.0).clamp(196.0, 232.0);
        let btn_top =
            content_top + icon_size + gap_icon_title + title_h + gap_title_desc + desc_h + gap_before_cta;
        Some(D2D_RECT_F {
            left: center_x - btn_w * 0.5,
            top: btn_top,
            right: center_x + btn_w * 0.5,
            bottom: btn_top + btn_h,
        })
    } else {
        None
    };
    FileEmptyCardLayout {
        zone_left: center_x - zone_w * 0.5,
        zone_top,
        zone_w,
        zone_h,
        content_top,
        icon_size,
        title_h,
        show_desc,
        desc_h,
        gap_icon_title,
        gap_title_desc,
        cta_rect,
    }
}

fn hit_test_hover(rt: &AppRuntime, x: f32, y: f32) -> HoverTarget {
    if rt.ui.visibility != IslandVisibility::Expanded || rt.ui.anim.expand_t < 0.85 {
        return HoverTarget::None;
    }

    let (ew, eh) = rt.ui.expanded_size();
    let horiz = rt.ui.is_horizontal();
    let paused = rt.engine.is_paused();
    let fs = rt.engine.runtime_state().fullscreen_detected;
    let has_banner = rt.ui.has_status_banner(paused, fs);

    if let Some(hit) = unified::hit(rt, x, y) { return hit; }
    // Recent-search dropdown overlays the result area, so it must win hit testing before the
    // banner/list rows beneath it.
    if let Some((_, rows)) = file_search_history_rows(&rt.ui, &rt.file_search_history, paused, fs) {
        for (idx, row) in rows.iter().enumerate() {
            if d2d_rect_contains(row, x, y) {
                return HoverTarget::FileSearchHistory(idx);
            }
        }
    }

    // 1. Primary Navigation Bar (Row 1: [ Clipboard | Calendar | Shelf | Notifications ] + global Settings / Collapse;
    //    in Horizontal mode the middle also hosts the search field)
    if x >= 0.0 && x < ew && y >= 0.0 && y < IslandUiModel::HEADER_HEIGHT {
        if x >= ew - 38.0 && x <= ew - 10.0 {
            return HoverTarget::HeaderCollapse;
        }
        if x >= ew - 70.0 && x <= ew - 42.0 {
            return HoverTarget::HeaderSettings;
        }
        if y >= 6.0 && y <= 38.0 {
            if x >= 12.0 && x < 76.0 {
                return HoverTarget::HeaderClipboard;
            }
            if x >= 76.0 && x < 130.0 {
                return HoverTarget::HeaderCalendar;
            }
            if x >= 130.0 && x < 192.0 {
                return HoverTarget::HeaderShelf;
            }
            if x >= 192.0 && x < 246.0 {
                return HoverTarget::HeaderFiles;
            }
            if x >= 246.0 && x <= 306.0 {
                return HoverTarget::HeaderNotifications;
            }
        }
        if horiz && rt.ui.active_view == IslandView::Clipboard && (314.0..358.0).contains(&x) {
            return HoverTarget::SearchAll;
        }
        if horiz
            && !rt.ui.search_query.is_empty()
            && x >= 608.0
            && x <= 632.0
        {
            return HoverTarget::SearchClear;
        }
        return HoverTarget::None;
    }

    // 2. Status Banner
    if has_banner
        && x >= 0.0
        && x < ew
        && y >= IslandUiModel::HEADER_HEIGHT
        && y < IslandUiModel::HEADER_HEIGHT + IslandUiModel::BANNER_HEIGHT
    {
        if rt.ui.undo_banner_active && x >= ew - 104.0 {
            return HoverTarget::BannerUndo;
        }
        return HoverTarget::None;
    }

    if rt.ui.is_calendar_view() {
        return hit_test_calendar(rt, x, y);
    }

    // 3. View-specific Toolbar (Vertical Row 2: Search + contextual actions)
    if !horiz {
        let tb_top = rt.ui.toolbar_top_y(paused, fs);
        if x >= 0.0 && x < ew && y >= tb_top && y < tb_top + IslandUiModel::TOOLBAR_HEIGHT {
            if rt.ui.active_view == IslandView::Clipboard && (12.0..56.0).contains(&x) {
                return HoverTarget::SearchAll;
            }
            if rt.ui.is_notifications_view() {
                if x >= ew - 54.0 && x <= ew - 10.0 {
                    return HoverTarget::NotifClearAll;
                }
                if x >= ew - 128.0 && x <= ew - 60.0 {
                    return HoverTarget::NotifMarkAllRead;
                }
                if !rt.ui.search_query.is_empty() && x >= ew - 160.0 && x <= ew - 136.0 {
                    return HoverTarget::SearchClear;
                }
                return HoverTarget::None;
            }
            if rt.ui.is_shelf_view() {
                if !rt.ui.search_query.is_empty() && (ew - 186.0..ew - 160.0).contains(&x) {
                    return HoverTarget::SearchClear;
                }
                if rt.ui.shelf_items.is_empty() {
                    return HoverTarget::None;
                }
                if x >= ew - 54.0 && x <= ew - 10.0 {
                    return HoverTarget::ShelfClearAll;
                }
                if x >= ew - 154.0 && x <= ew - 60.0 {
                    return HoverTarget::ShelfDragAll;
                }
                return HoverTarget::None;
            }
            if rt.ui.is_files_view() {
                if x >= ew - 66.0 && x <= ew - 10.0 {
                    return if rt.ui.file_search_status.running {
                        HoverTarget::FilesRebuildBtn
                    } else {
                        HoverTarget::FilesEnableBtn
                    };
                }
                if !rt.ui.search_query.is_empty() && x >= ew - 98.0 && x <= ew - 74.0 {
                    return HoverTarget::SearchClear;
                }
                return HoverTarget::None;
            }
            if unified::active(rt) {
                return if !rt.ui.search_query.is_empty() && (ew-38.0..ew-12.0).contains(&x) {
                    HoverTarget::SearchClear
                } else { HoverTarget::None };
            }
            // Clipboard view toolbar: Search + Pause + Batch + Clear + Sort
            if x >= ew - 72.0 && x <= ew - 10.0 {
                return HoverTarget::SortBtn;
            }
            if x >= ew - 104.0 && x <= ew - 76.0 {
                return HoverTarget::HeaderClear;
            }
            if x >= ew - 136.0 && x <= ew - 108.0 {
                return HoverTarget::HeaderBatch;
            }
            if x >= ew - 168.0 && x <= ew - 140.0 {
                return HoverTarget::HeaderPause;
            }
            if !rt.ui.search_query.is_empty() && x >= ew - 202.0 && x <= ew - 178.0 {
                return HoverTarget::SearchClear;
            }
            return HoverTarget::None;
        }
    }

    // 4. Filter / Sub-Bar (Vertical Row 3 for Clipboard & Notifications; Horizontal Row 2 for all views)
    let filter_top = rt.ui.filter_top_y(paused, fs);
    let has_filter_row = horiz || (!rt.ui.is_shelf_view() && !rt.ui.is_files_view());
    if has_filter_row
        && x >= 0.0
        && x < ew
        && y >= filter_top
        && y < filter_top + IslandUiModel::FILTER_HEIGHT
    {
        if horiz {
            if rt.ui.is_notifications_view() {
                if x >= 14.0 && x <= 74.0 {
                    return HoverTarget::NotifFilter(0);
                }
                if x >= 80.0 && x <= 158.0 {
                    return HoverTarget::NotifFilter(1);
                }
                if x >= ew - 134.0 && x <= ew - 64.0 {
                    return HoverTarget::NotifMarkAllRead;
                }
                if x >= ew - 58.0 && x <= ew - 12.0 {
                    return HoverTarget::NotifClearAll;
                }
                return HoverTarget::None;
            }
            if rt.ui.is_shelf_view() {
                if rt.ui.shelf_items.is_empty() {
                    return HoverTarget::None;
                }
                if x >= ew - 170.0 && x <= ew - 64.0 {
                    return HoverTarget::ShelfDragAll;
                }
                if x >= ew - 58.0 && x <= ew - 12.0 {
                    return HoverTarget::ShelfClearAll;
                }
                return HoverTarget::None;
            }
            if rt.ui.is_files_view() {
                if x >= ew - 94.0 && x <= ew - 12.0 {
                    return if rt.ui.file_search_status.running {
                        HoverTarget::FilesRebuildBtn
                    } else {
                        HoverTarget::FilesEnableBtn
                    };
                }
                return HoverTarget::None;
            }
            // Horizontal Clipboard sub-bar: 6 Filter Tabs + Pause / Batch / Clear / Sort
            if x >= ew - 74.0 && x <= ew - 12.0 {
                return HoverTarget::SortBtn;
            }
            if x >= ew - 108.0 && x <= ew - 80.0 {
                return HoverTarget::HeaderClear;
            }
            if x >= ew - 140.0 && x <= ew - 112.0 {
                return HoverTarget::HeaderBatch;
            }
            if x >= ew - 172.0 && x <= ew - 144.0 {
                return HoverTarget::HeaderPause;
            }
            if x >= 14.0 && x < 14.0 + 60.0 * FilterTab::ALL.len() as f32 {
                let idx = ((x - 14.0) / 60.0).floor() as usize;
                if idx < FilterTab::ALL.len() {
                    return HoverTarget::FilterTab(idx);
                }
            }
            return HoverTarget::None;
        }

        // Vertical Filter Strip (full width, no cramped sort button!)
        if rt.ui.is_notifications_view() {
            if x >= 12.0 && x <= 74.0 {
                return HoverTarget::NotifFilter(0);
            }
            if x >= 80.0 && x <= 158.0 {
                return HoverTarget::NotifFilter(1);
            }
            return HoverTarget::None;
        }
        let usable = ew - 24.0;
        let tab_w = usable / FilterTab::ALL.len() as f32;
        let idx = ((x - 12.0) / tab_w).floor() as isize;
        if idx >= 0 && (idx as usize) < FilterTab::ALL.len() {
            return HoverTarget::FilterTab(idx as usize);
        }
        return HoverTarget::None;
    }

    // 4. Content area: Notifications OR Shelf OR Clipboard (Horizontal 4-Card Shelf OR Vertical List Rows)
    // Preview popover hit-testing (checked before view-specific content early returns so
    // Notifications and Files preview popovers always receive hover/click events).
    let (px, py, pw, ph) = rt.ui.visual_preview_rect_logical();
    if rt.ui.preview_open && x >= px && x <= px + pw && y >= py && y <= py + ph {
        let ly = y - py;
        let lx = x - px;
        if rt.ui.is_notifications_view() || rt.ui.is_files_view() {
            if ly < IslandUiModel::HEADER_HEIGHT && lx >= pw - 38.0 {
                return HoverTarget::PreviewClose;
            }
            if ly >= ph - 44.0 {
                if lx >= pw - 96.0 {
                    return HoverTarget::PreviewCopyPrimary;
                }
                if lx >= 14.0 && lx <= 136.0 {
                    return HoverTarget::PreviewCopySecondary;
                }
            }
            return HoverTarget::PreviewBody;
        }
        if let Some(item) = rt.ui.preview_item() {
            let locked = is_sensitive_locked(rt, item);
            if item.item_type == ItemType::Image && !locked {
                // Floating close pill at top-right (26×26, 8px inset)
                if lx >= pw - 36.0 && lx <= pw - 6.0 && ly >= 6.0 && ly <= 36.0 {
                    return HoverTarget::PreviewClose;
                }
                // Sleek 38px bottom action bar
                if ly >= ph - IslandUiModel::PREVIEW_IMG_FOOTER_H {
                    if lx >= pw - 68.0 {
                        return HoverTarget::PreviewCopyPrimary;
                    }
                    if lx >= pw - 144.0 && lx < pw - 70.0 {
                        return HoverTarget::PreviewCopySecondary;
                    }
                }
                return HoverTarget::PreviewBody;
            }

            if ly < IslandUiModel::HEADER_HEIGHT && lx >= pw - 38.0 {
                return HoverTarget::PreviewClose;
            }
            let reveal_top = (ph * 0.45).clamp(140.0, 200.0);
            if locked && ly >= reveal_top && ly <= reveal_top + 44.0 {
                return HoverTarget::PreviewReveal;
            }
            if ly >= ph - 44.0 {
                if lx >= pw - 96.0 {
                    return HoverTarget::PreviewCopyPrimary;
                }
                if lx >= 14.0 && lx <= 136.0 {
                    return HoverTarget::PreviewCopySecondary;
                }
            }
        }
        return HoverTarget::PreviewBody;
    }

    let list_top = rt.ui.list_top_y(paused, fs);
    let list_bottom = eh - IslandUiModel::FOOTER_HEIGHT;
    if rt.ui.is_shelf_view() {
        if horiz {
            let cy = list_top + 10.0;
            let cy_bot = list_bottom - 12.0;
            if y >= cy && y <= cy_bot && x >= IslandUiModel::HORIZ_CARD_PAD_X {
                let stride = IslandUiModel::HORIZ_CARD_WIDTH + IslandUiModel::HORIZ_CARD_GAP;
                let rel_x = x - IslandUiModel::HORIZ_CARD_PAD_X;
                let col = (rel_x / stride).floor() as usize;
                let in_card_x = rel_x - col as f32 * stride;
                if col < IslandUiModel::HORIZ_VISIBLE_CARDS
                    && in_card_x <= IslandUiModel::HORIZ_CARD_WIDTH
                {
                    let idx = rt.ui.shelf_scroll_offset + col;
                    if idx < rt.ui.shelf_items.len() {
                        let cw = IslandUiModel::HORIZ_CARD_WIDTH;
                        if y >= cy_bot - 34.0
                            && y <= cy_bot - 6.0
                            && in_card_x >= cw - 30.0
                            && in_card_x <= cw - 6.0
                        {
                            return HoverTarget::ShelfRemove(idx);
                        }
                        return HoverTarget::ShelfRow(idx);
                    }
                }
            }
        } else if x >= 8.0 && x <= ew - 8.0 && y >= list_top && y < list_bottom {
            let row = ((y - list_top) / IslandUiModel::ROW_HEIGHT).floor() as usize;
            let idx = rt.ui.shelf_scroll_offset + row;
            if idx < rt.ui.shelf_items.len() {
                if x >= ew - 40.0 && x <= ew - 14.0 {
                    return HoverTarget::ShelfRemove(idx);
                }
                return HoverTarget::ShelfRow(idx);
            }
        }
        return HoverTarget::None;
    }
    if rt.ui.is_files_view() {
        if !rt.ui.file_search_status.running {
            let layout = file_search_empty_card_layout(0.0, ew, list_top, list_bottom, true);
            if layout.cta_rect.is_some_and(|r| {
                x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
            }) {
                return HoverTarget::FilesEnableBtn;
            }
            return HoverTarget::None;
        }
        if horiz {
            let cy = list_top + 10.0;
            let cy_bot = list_bottom - 12.0;
            if y >= cy && y <= cy_bot && x >= IslandUiModel::HORIZ_CARD_PAD_X {
                let stride = IslandUiModel::HORIZ_CARD_WIDTH + IslandUiModel::HORIZ_CARD_GAP;
                let rel_x = x - IslandUiModel::HORIZ_CARD_PAD_X;
                let col = (rel_x / stride).floor() as usize;
                let in_card_x = rel_x - col as f32 * stride;
                if col < IslandUiModel::HORIZ_VISIBLE_CARDS
                    && in_card_x <= IslandUiModel::HORIZ_CARD_WIDTH
                {
                    let idx = rt.ui.file_search_scroll_offset + col;
                    if idx < rt.ui.file_search_hits.len() {
                        return HoverTarget::FilesRow(idx);
                    }
                }
            }
        } else if x >= 8.0 && x <= ew - 8.0 && y >= list_top && y < list_bottom {
            let row = ((y - list_top) / IslandUiModel::ROW_HEIGHT).floor() as usize;
            let idx = rt.ui.file_search_scroll_offset + row;
            if idx < rt.ui.file_search_hits.len() {
                return HoverTarget::FilesRow(idx);
            }
        }
        return HoverTarget::None;
    }
    if rt.ui.is_notifications_view() {
        if horiz {
            let cy = list_top + 10.0;
            let cy_bot = list_bottom - 12.0;
            if y >= cy && y <= cy_bot && x >= IslandUiModel::HORIZ_CARD_PAD_X {
                let stride = IslandUiModel::HORIZ_CARD_WIDTH + IslandUiModel::HORIZ_CARD_GAP;
                let rel_x = x - IslandUiModel::HORIZ_CARD_PAD_X;
                let col = (rel_x / stride).floor() as usize;
                let in_card_x = rel_x - col as f32 * stride;
                if col < IslandUiModel::HORIZ_VISIBLE_CARDS
                    && in_card_x <= IslandUiModel::HORIZ_CARD_WIDTH
                {
                    let idx = rt.ui.notif_scroll_offset + col;
                    if let Some(notif) = rt.ui.notifications.get(idx) {
                        let cw = IslandUiModel::HORIZ_CARD_WIDTH;
                        if y >= cy_bot - 34.0 && y <= cy_bot - 6.0 {
                            if in_card_x >= cw - 30.0 && in_card_x <= cw - 6.0 {
                                return HoverTarget::NotifDismiss(idx);
                            }
                            if notif.otp_code.is_some() && in_card_x >= 10.0 && in_card_x <= cw - 38.0 {
                                return HoverTarget::NotifCopyOtp(idx);
                            }
                        }
                        return HoverTarget::NotifRow(idx);
                    }
                }
            }
        } else if x >= 8.0 && x <= ew - 8.0 && y >= list_top && y < list_bottom {
            let row = ((y - list_top) / IslandUiModel::ROW_HEIGHT).floor() as usize;
            let idx = rt.ui.notif_scroll_offset + row;
            if let Some(notif) = rt.ui.notifications.get(idx) {
                if x >= ew - 40.0 && x <= ew - 14.0 {
                    return HoverTarget::NotifDismiss(idx);
                }
                if notif.otp_code.is_some() && x >= ew - 124.0 && x <= ew - 46.0 {
                    return HoverTarget::NotifCopyOtp(idx);
                }
                return HoverTarget::NotifRow(idx);
            }
        }
        return HoverTarget::None;
    }

    if horiz {
        let cy = list_top + 10.0;
        let cy_bot = list_bottom - 12.0;
        if y >= cy && y <= cy_bot && x >= IslandUiModel::HORIZ_CARD_PAD_X {
            let stride = IslandUiModel::HORIZ_CARD_WIDTH + IslandUiModel::HORIZ_CARD_GAP;
            let rel_x = x - IslandUiModel::HORIZ_CARD_PAD_X;
            let col = (rel_x / stride).floor() as usize;
            let in_card_x = rel_x - col as f32 * stride;
            if col < IslandUiModel::HORIZ_VISIBLE_CARDS
                && in_card_x <= IslandUiModel::HORIZ_CARD_WIDTH
            {
                let idx = rt.ui.scroll_offset + col;
                if idx < rt.ui.items.len() {
                    if !rt.ui.batch_mode && y >= cy_bot - 34.0 && y <= cy_bot - 6.0 {
                        let cw = IslandUiModel::HORIZ_CARD_WIDTH;
                        if in_card_x >= cw - 30.0 && in_card_x <= cw - 6.0 {
                            return HoverTarget::RowAction(idx, RowAction::Delete);
                        }
                        if in_card_x >= cw - 56.0 && in_card_x <= cw - 32.0 {
                            return HoverTarget::RowAction(idx, RowAction::Favorite);
                        }
                        if in_card_x >= cw - 82.0 && in_card_x <= cw - 58.0 {
                            return HoverTarget::RowAction(idx, RowAction::Pin);
                        }
                        if in_card_x >= cw - 108.0 && in_card_x <= cw - 84.0 {
                            return HoverTarget::RowAction(idx, RowAction::Preview);
                        }
                    }
                    return HoverTarget::Row(idx);
                }
            }
        }
    } else if x >= 8.0 && x <= ew - 8.0 && y >= list_top && y < list_bottom {
        let row = ((y - list_top) / IslandUiModel::ROW_HEIGHT).floor() as usize;
        let idx = rt.ui.scroll_offset + row;
        if idx < rt.ui.items.len() {
            if !rt.ui.batch_mode {
                if x >= ew - 40.0 && x <= ew - 14.0 {
                    return HoverTarget::RowAction(idx, RowAction::Delete);
                }
                if x >= ew - 68.0 && x <= ew - 42.0 {
                    return HoverTarget::RowAction(idx, RowAction::Favorite);
                }
                if x >= ew - 96.0 && x <= ew - 70.0 {
                    return HoverTarget::RowAction(idx, RowAction::Pin);
                }
                if x >= ew - 124.0 && x <= ew - 98.0 {
                    return HoverTarget::RowAction(idx, RowAction::Preview);
                }
            }
            return HoverTarget::Row(idx);
        }
    }

    HoverTarget::None
}

fn handle_left_click(rt: &mut AppRuntime, x: f32, y: f32) -> Option<PendingPopupMenu> {
    if rt.ui.visibility == IslandVisibility::Pill {
        let (pw, ph) = rt.ui.current_island_size();
        if x >= 0.0 && x <= pw && y >= 0.0 && y <= ph {
            if rt.ui.has_active_notif_banner() {
                if let Some(notif) = rt.ui.active_banner.clone() {
                    return trigger_notification_primary_action(
                        rt,
                        &notif,
                        is_key_down(VK_SHIFT.0),
                        true,
                    );
                }
            }
            open_home(rt, true);
        }
        return None;
    }

    if let HoverTarget::FileSearchHistory(idx) = hit_test_hover(rt, x, y) {
        apply_file_search_history(rt, idx);
        return None;
    }

    let (ew, eh) = rt.ui.expanded_size();
    let horiz = rt.ui.is_horizontal();
    let paused = rt.engine.is_paused();
    let fs = rt.engine.runtime_state().fullscreen_detected;
    let has_banner = rt.ui.has_status_banner(paused, fs);

    if (eh - IslandUiModel::FOOTER_HEIGHT..eh).contains(&y) && (10.0..150.0).contains(&x) {
        if rt.ui.is_shelf_view() && rt.shelf_undo.is_some() {
            undo_shelf_removal(rt);
            return None;
        }
        if rt.shelf_feedback {
            set_preview_open(rt, false);
            rt.ui.clear_batch();
            rt.ui.active_view = IslandView::Shelf;
            rt.ui.search_clear();
            restart_results(rt);
            render_and_present(rt);
            return None;
        }
    }

    // 1. Banner clicks (Status / Batch / Undo / Paused)
    if has_banner
        && x >= 0.0
        && x < ew
        && y >= IslandUiModel::HEADER_HEIGHT
        && y < IslandUiModel::HEADER_HEIGHT + IslandUiModel::BANNER_HEIGHT
    {
        if rt.ui.batch_mode {
            if x >= ew - 54.0 {
                rt.ui.clear_batch();
            } else if x >= ew - 106.0 && !rt.ui.batch_selected.is_empty() {
                let ids = rt.ui.batch_selected.clone();
                let deleting_previewed = rt.ui.preview_open
                    && rt
                        .ui
                        .preview_item()
                        .is_some_and(|item| ids.iter().any(|id| id == &item.id));
                let _ = rt.engine.delete(&ids);
                for id in &ids {
                    rt.ui.revealed_sensitive.remove(id);
                }
                if deleting_previewed {
                    rt.ui.preview_open = false;
                    rt.ui.preview_pinned = false;
                    rt.ui.preview_override_idx = None;
                    rt.ui.preview_img_dims = None;
                    rt.ui.anim.preview_target = 0.0;
                    rt.trigger
                        .set_interaction_locks(false, !rt.ui.search_query.is_empty());
                }
                rt.ui.clear_batch();
                refresh_list(rt);
                if rt.ui.needs_visual_settle() {
                    ensure_anim_timer(rt);
                }
                if crate::platform_win::settings_window::is_storage_tab_open() {
                    sync_settings_clear_snapshot(rt, None);
                }
            } else if x >= ew - 160.0 && !rt.ui.batch_selected.is_empty() {
                let _ = rt.engine.export_selected_json(&rt.ui.batch_selected);
                trigger_pill_toast(rt, "已导出");
                rt.ui.clear_batch();
            } else if x >= ew - 224.0 && !rt.ui.batch_selected.is_empty() {
                if let Ok(joined) = rt.engine.batch_join_text(&rt.ui.batch_selected) {
                    let _ = write_plain_text(rt.hwnd, &rt.formats, &joined);
                    trigger_pill_toast(rt, "已批量复制");
                    rt.ui.clear_batch();
                }
            }
        } else if rt.ui.undo_banner_active && x >= ew - 104.0 {
            trigger_undo_delete(rt);
            return None;
        } else if paused && x >= ew - 72.0 {
            rt.engine.set_paused(false);
            if let Some(ref tray) = rt.tray {
                tray.update_status(false);
            }
        }
        render_and_present(rt);
        return None;
    }

    // 2. Primary Navigation Bar, View Toolbar, and Filter Strip (shared geometry via hit_test_hover)
    let list_top = rt.ui.list_top_y(paused, fs);
    let in_header_or_non_cal_chrome = x >= 0.0
        && x < ew
        && y >= 0.0
        && (y < IslandUiModel::HEADER_HEIGHT || (!rt.ui.is_calendar_view() && y < list_top));
    if in_header_or_non_cal_chrome {
        let switch_view = |rt: &mut AppRuntime, target: IslandView| {
            if rt.ui.active_view == target {
                return;
            }
            if rt.ui.is_files_view() && !rt.ui.search_query.trim().is_empty() {
                let query = rt.ui.search_query.clone();
                remember_file_search_query(rt, &query);
            }
            set_preview_open(rt, false);
            rt.ui.clear_batch();
            if rt.ui.is_calendar_view() || target == IslandView::Calendar {
                rt.ui.search_clear();
            }
            rt.ui.active_view = target;
            rt.ui.anim.sel_y_initialized = false;
            rt.ui.anim.sel_x_initialized = false;
            rt.ui.anim.clear_refill();
            restart_results(rt);
            render_and_present(rt);
        };
        match hit_test_hover(rt, x, y) {
            HoverTarget::HeaderClipboard if unified::active(rt) => return Some(PendingPopupMenu::SearchAll),
            HoverTarget::HeaderClipboard => switch_view(rt, IslandView::Clipboard),
            HoverTarget::SearchAll => return Some(PendingPopupMenu::SearchAll),
            HoverTarget::HeaderCalendar => switch_view(rt, IslandView::Calendar),
            HoverTarget::HeaderShelf => switch_view(rt, IslandView::Shelf),
            HoverTarget::HeaderFiles => switch_view(rt, IslandView::Files),
            HoverTarget::HeaderNotifications => switch_view(rt, IslandView::Notifications),
            HoverTarget::FilesEnableBtn => return Some(PendingPopupMenu::FileSearchEnable),
            HoverTarget::FilesRebuildBtn => {
                let client = ensure_file_search_client(rt);
                client.request_rebuild();
                rt.ui.toast_message = Some("正在后台重建全盘文件索引…".to_string());
                render_and_present(rt);
            }
            HoverTarget::HeaderSettings => {
                collapse_to_pill(rt);
                open_settings_from_runtime(rt);
            }
            HoverTarget::HeaderCollapse => collapse_to_pill(rt),
            HoverTarget::HeaderPause => {
                let next = !rt.engine.is_paused();
                rt.engine.set_paused(next);
                if let Some(ref tray) = rt.tray {
                    tray.update_status(next);
                }
                render_and_present(rt);
            }
            HoverTarget::HeaderBatch => {
                if rt.ui.active_view != IslandView::Clipboard {
                    rt.ui.active_view = IslandView::Clipboard;
                    refresh_list(rt);
                }
                rt.ui.batch_mode = !rt.ui.batch_mode;
                if !rt.ui.batch_mode {
                    rt.ui.batch_selected.clear();
                }
                render_and_present(rt);
            }
            HoverTarget::HeaderClear => {
                return Some(PendingPopupMenu::ClipboardClear);
            }
            HoverTarget::SortBtn => {
                rt.ui.cycle_sort();
                restart_results(rt);
                render_and_present(rt);
            }
            HoverTarget::FilterTab(idx) => {
                if let Some(&tab) = FilterTab::ALL.get(idx) {
                    rt.ui.active_filter = tab;
                    restart_results(rt);
                    render_and_present(rt);
                }
            }
            HoverTarget::NotifFilter(idx) => {
                rt.ui.notif_filter = if idx == 1 {
                    NotifFilter::Unread
                } else {
                    NotifFilter::All
                };
                restart_results(rt);
                render_and_present(rt);
            }
            HoverTarget::NotifMarkAllRead => {
                rt.notif_feed.mark_all_read();
                refresh_notifications_view(rt);
                render_and_present(rt);
            }
            HoverTarget::NotifClearAll => {
                rt.notif_feed.clear_all();
                rt.ui.expanded_notif_groups.clear();
                rt.ui.anim.clear_refill();
                refresh_notifications_view(rt);
                render_and_present(rt);
            }
            HoverTarget::ShelfClearAll => {
                let paths: Vec<_> = rt.ui.shelf_scope().map(|it| it.path.clone()).collect();
                remove_shelf_paths(rt, &paths);
                render_and_present(rt);
            }
            HoverTarget::SearchClear => {
                if rt.ui.is_files_view() && !rt.ui.search_query.trim().is_empty() {
                    let query = rt.ui.search_query.clone();
                    remember_file_search_query(rt, &query);
                }
                rt.ui.search_clear();
                rt.ui.caret_visible = true;
                restart_results(rt);
                render_and_present(rt);
            }
            _ => unsafe {
                let _ = SetForegroundWindow(rt.hwnd);
            },
        }
        return None;
    }

    // 2.5 Calendar Timeline View clicks (Date strip, DayPart pills, 24h histogram, Month Grid, Timeline rows)
    let list_bottom = eh - IslandUiModel::FOOTER_HEIGHT;
    if rt.ui.is_calendar_view()
        && x >= 0.0
        && x < ew
        && y >= IslandUiModel::HEADER_HEIGHT
        && y < list_bottom
    {
        match hit_test_calendar(rt, x, y) {
            HoverTarget::CalPrevDay => {
                rt.ui.shift_calendar_day(-1);
                restart_results(rt);
                render_and_present(rt);
            }
            HoverTarget::CalNextDay => {
                rt.ui.shift_calendar_day(1);
                restart_results(rt);
                render_and_present(rt);
            }
            HoverTarget::CalToday => {
                let (ty, tm, td) = today_local_ymd();
                rt.ui.set_calendar_date(ty, tm, td);
                restart_results(rt);
                render_and_present(rt);
            }
            HoverTarget::CalToggleGrid => {
                rt.ui.cal_show_month_grid = !rt.ui.cal_show_month_grid;
                rt.ui.clamp_selection();
                render_and_present(rt);
            }
            HoverTarget::CalTagAdd => {
                return Some(PendingPopupMenu::CalendarTagMenu {
                    day_key: rt.ui.cal_day_key(),
                    anchor: None,
                });
            }
            HoverTarget::CalNightlyDigest => {
                let (y, m, d) = (rt.ui.cal_year, rt.ui.cal_month, rt.ui.cal_day);
                trigger_nightly_digest_notification(rt, y, m, d, true);
            }
            HoverTarget::CalDayPart(idx) => {
                if let Some(&part) = DayPart::ALL.get(idx) {
                    rt.ui.cal_day_part = part;
                    rt.ui.cal_selected_hour = None;
                    restart_results(rt);
                    render_and_present(rt);
                }
            }
            HoverTarget::CalHourBar(hour) => {
                rt.ui.cal_selected_hour = if rt.ui.cal_selected_hour == Some(hour) {
                    None
                } else {
                    Some(hour)
                };
                restart_results(rt);
                render_and_present(rt);
            }
            HoverTarget::CalGridPrevMonth => {
                rt.ui.shift_calendar_grid_month(-1);
                refresh_calendar_data(rt);
                render_and_present(rt);
            }
            HoverTarget::CalGridNextMonth => {
                rt.ui.shift_calendar_grid_month(1);
                refresh_calendar_data(rt);
                render_and_present(rt);
            }
            HoverTarget::CalGridCell(idx) => {
                let cells = build_month_grid(
                    rt.ui.cal_grid_year,
                    rt.ui.cal_grid_month,
                    today_local_ymd(),
                );
                if let Some(cell) = cells.get(idx) {
                    rt.ui.set_calendar_date(cell.year, cell.month, cell.day);
                    restart_results(rt);
                    render_and_present(rt);
                }
            }
            HoverTarget::RowAction(idx, act) => {
                if let Some(item) = rt.ui.items.get(idx).cloned() {
                    match act {
                        RowAction::Delete => delete_item_with_undo(rt, &item.id),
                        RowAction::Favorite => {
                            let _ = rt.engine.set_favorite(&item.id, !item.favorite);
                            refresh_list(rt);
                            render_and_present(rt);
                        }
                        RowAction::Pin => {
                            let _ = rt.engine.set_pinned(&item.id, !item.pinned);
                            refresh_list(rt);
                            render_and_present(rt);
                        }
                        RowAction::Preview => open_or_toggle_image_preview(rt, idx),
                    }
                }
            }
            HoverTarget::Row(idx) => {
                if let Some(item) = rt.ui.items.get(idx).cloned() {
                    if (!rt.ui.is_horizontal() || item.item_type == ItemType::Image)
                        && !is_key_down(VK_SHIFT.0)
                    {
                        open_or_toggle_image_preview(rt, idx);
                    } else {
                        rt.ui.selected_index = idx;
                        ensure_anim_timer(rt);
                        copy_selected_item(rt, is_key_down(VK_SHIFT.0));
                    }
                }
            }
            _ => unsafe {
                let _ = SetForegroundWindow(rt.hwnd);
            },
        }
        return None;
    }

    // Preview Popover (checked before view-specific content early returns so Notifications and
    // Files preview popovers always handle Close / Reveal / Open clicks).
    let (px, py, pw, ph) = rt.ui.visual_preview_rect_logical();
    if rt.ui.preview_open && x >= px && x <= px + pw && y >= py && y <= py + ph {
        let target = hit_test_hover(rt, x, y);
        if target == HoverTarget::PreviewClose {
            set_preview_open(rt, false);
            return None;
        }

        if rt.ui.is_notifications_view() {
            if let Some(notif) = rt.ui.selected_notification().cloned() {
                match target {
                    HoverTarget::PreviewCopyPrimary => {
                        return trigger_notification_primary_action(rt, &notif, false, false);
                    }
                    HoverTarget::PreviewCopySecondary => {
                        copy_notification_item(rt, &notif, notif.otp_code.is_some());
                    }
                    _ => {}
                }
            }
            return None;
        }

        if rt.ui.is_files_view() {
            if !rt.ui.search_query.trim().is_empty() {
                let query = rt.ui.search_query.clone();
                remember_file_search_query(rt, &query);
            }
            if let Some(hit) = rt.ui.selected_file_hit().cloned() {
                let path = PathBuf::from(&hit.path);
                match target {
                    HoverTarget::PreviewCopyPrimary => {
                        return Some(PendingPopupMenu::FileSearchOpen {
                            path,
                            reveal: false,
                        });
                    }
                    HoverTarget::PreviewCopySecondary => {
                        return Some(PendingPopupMenu::FileSearchOpen { path, reveal: true });
                    }
                    _ => {}
                }
            }
            return None;
        }

        if let Some(item) = rt.ui.preview_item().cloned() {
            match target {
                HoverTarget::PreviewReveal if is_sensitive_locked(rt, &item) => {
                    rt.ui.revealed_sensitive.insert(item.id);
                    refresh_preview_data(rt);
                    render_and_present(rt);
                }
                HoverTarget::PreviewCopyPrimary => {
                    copy_with_policy(rt, item, false, false);
                }
                HoverTarget::PreviewCopySecondary => match item.item_type {
                    ItemType::Image => {
                        if let Some(ocr) = extract_ocr_text(&item.metadata_json) {
                            if write_plain_text(rt.hwnd, &rt.formats, &ocr) {
                                collapse_to_pill(rt);
                                trigger_pill_toast(rt, "已复制文字");
                            }
                        } else if rt.engine.save_image_to_exports(&item.id).is_ok() {
                            trigger_pill_toast(rt, "已保存 PNG");
                        }
                    }
                    ItemType::Link => {
                        let url = item.link_url.clone().unwrap_or(item.preview.clone());
                        if open_url_in_browser(&url) {
                            collapse_to_pill(rt);
                            trigger_pill_toast(rt, "已打开");
                        }
                    }
                    _ => copy_with_policy(rt, item, true, false),
                },
                HoverTarget::PreviewBody
                    if item.item_type == ItemType::Image
                        && y >= py + ph - IslandUiModel::PREVIEW_IMG_FOOTER_H
                        && ((rt.ui.preview_zoom - 1.0).abs() > 0.02
                            || rt.ui.preview_pan_x.abs() > 0.5
                            || rt.ui.preview_pan_y.abs() > 0.5) =>
                {
                    // Clicking the bottom-left zoom percentage pill resets smoothly back to 100%
                    rt.ui.reset_zoom_and_pan();
                    ensure_anim_timer(rt);
                    render_and_present(rt);
                }
                _ => {}
            }
        }
        return None;
    }

    // 3. Content area: Shelf OR Files OR Notifications OR Clipboard (Horizontal cards OR Vertical list rows)
    if rt.ui.is_shelf_view() {
        match hit_test_hover(rt, x, y) {
            HoverTarget::ShelfRemove(idx) => {
                if let Some(item) = rt.ui.shelf_items.get(idx).cloned() {
                    let prev_scroll = rt.ui.shelf_scroll_offset;
                    remove_shelf_paths(rt, &[item.path]);
                    if rt.ui.shelf_scroll_offset == prev_scroll && idx < rt.ui.shelf_items.len() {
                        rt.ui.anim.trigger_refill(idx);
                        ensure_anim_timer(rt);
                    }
                    render_and_present(rt);
                }
            }
            HoverTarget::ShelfRow(idx) => {
                let paths = rt.ui.shelf_action_paths(Some(idx));
                copy_shelf_paths_to_clipboard(rt, &paths);
            }
            _ => {}
        }
        return None;
    }
    if rt.ui.is_files_view() {
        match hit_test_hover(rt, x, y) {
            HoverTarget::FilesEnableBtn => return Some(PendingPopupMenu::FileSearchEnable),
            HoverTarget::FilesRow(idx) => {
                if let Some(hit) = rt.ui.file_search_hits.get(idx).cloned() {
                    let same = rt.ui.preview_open && rt.ui.file_search_selected_index == idx;
                    rt.ui.file_search_selected_index = idx;
                    let query = rt.ui.search_query.clone();
                    remember_file_search_query(rt, &query);
                    let shift = is_key_down(VK_SHIFT.0);
                    if !shift && !rt.ui.is_horizontal() {
                        set_preview_open(rt, !same);
                    } else {
                        return Some(PendingPopupMenu::FileSearchOpen {
                            path: PathBuf::from(&hit.path),
                            reveal: shift,
                        });
                    }
                }
            }
            _ => {}
        }
        return None;
    }
    if rt.ui.is_notifications_view() {
        if horiz {
            let cy = list_top + 10.0;
            let cy_bot = list_bottom - 12.0;
            if y >= cy && y <= cy_bot && x >= IslandUiModel::HORIZ_CARD_PAD_X {
                let stride = IslandUiModel::HORIZ_CARD_WIDTH + IslandUiModel::HORIZ_CARD_GAP;
                let rel_x = x - IslandUiModel::HORIZ_CARD_PAD_X;
                let col = (rel_x / stride).floor() as usize;
                let in_card_x = rel_x - col as f32 * stride;
                if col < IslandUiModel::HORIZ_VISIBLE_CARDS
                    && in_card_x <= IslandUiModel::HORIZ_CARD_WIDTH
                {
                    let idx = rt.ui.notif_scroll_offset + col;
                    if let Some(notif) = rt.ui.notifications.get(idx).cloned() {
                        let cw = IslandUiModel::HORIZ_CARD_WIDTH;
                        if y >= cy_bot - 34.0 && y <= cy_bot - 6.0 {
                            if in_card_x >= cw - 30.0 && in_card_x <= cw - 6.0 {
                                let prev_scroll = rt.ui.notif_scroll_offset;
                                if notif.is_group_header() {
                                    rt.ui.expanded_notif_groups.remove(&notif.dedup_key());
                                }
                                rt.notif_feed.dismiss_ids(&notif.effective_ids());
                                refresh_notifications_view(rt);
                                if rt.ui.notif_scroll_offset == prev_scroll
                                    && idx < rt.ui.notifications.len()
                                {
                                    rt.ui.anim.trigger_refill(idx);
                                    ensure_anim_timer(rt);
                                }
                                render_and_present(rt);
                                return None;
                            }
                            if notif.otp_code.is_some() && in_card_x >= 10.0 && in_card_x <= cw - 38.0 {
                                copy_notification_item(rt, &notif, true);
                                return None;
                            }
                        }
                        rt.ui.notif_selected_index = idx;
                        if notif.is_group_header() {
                            toggle_notif_group_at(rt, idx, &notif);
                        } else {
                            return trigger_notification_primary_action(
                                rt,
                                &notif,
                                is_key_down(VK_SHIFT.0),
                                false,
                            );
                        }
                    }
                }
            }
        } else if x >= 8.0 && x <= ew - 8.0 && y >= list_top && y < list_bottom {
            let row = ((y - list_top) / IslandUiModel::ROW_HEIGHT).floor() as usize;
            let idx = rt.ui.notif_scroll_offset + row;
            if let Some(notif) = rt.ui.notifications.get(idx).cloned() {
                if x >= ew - 40.0 && x <= ew - 14.0 {
                    let prev_scroll = rt.ui.notif_scroll_offset;
                    if notif.is_group_header() {
                        rt.ui.expanded_notif_groups.remove(&notif.dedup_key());
                    }
                    rt.notif_feed.dismiss_ids(&notif.effective_ids());
                    refresh_notifications_view(rt);
                    if rt.ui.notif_scroll_offset == prev_scroll && idx < rt.ui.notifications.len() {
                        rt.ui.anim.trigger_refill(idx);
                        ensure_anim_timer(rt);
                    }
                    render_and_present(rt);
                } else if notif.otp_code.is_some() && x >= ew - 124.0 && x <= ew - 46.0 {
                    copy_notification_item(rt, &notif, true);
                } else if !is_key_down(VK_SHIFT.0) {
                    let same = rt.ui.preview_open && rt.ui.notif_selected_index == idx;
                    rt.ui.notif_selected_index = idx;
                    set_preview_open(rt, !same);
                } else if notif.is_group_header() {
                    rt.ui.notif_selected_index = idx;
                    toggle_notif_group_at(rt, idx, &notif);
                } else {
                    rt.ui.notif_selected_index = idx;
                    return trigger_notification_primary_action(
                        rt,
                        &notif,
                        true,
                        false,
                    );
                }
            }
        }
        return None;
    }

    if horiz {
        let cy = list_top + 10.0;
        let cy_bot = list_bottom - 12.0;
        if y >= cy && y <= cy_bot && x >= IslandUiModel::HORIZ_CARD_PAD_X {
            let stride = IslandUiModel::HORIZ_CARD_WIDTH + IslandUiModel::HORIZ_CARD_GAP;
            let rel_x = x - IslandUiModel::HORIZ_CARD_PAD_X;
            let col = (rel_x / stride).floor() as usize;
            let in_card_x = rel_x - col as f32 * stride;
            if col < IslandUiModel::HORIZ_VISIBLE_CARDS
                && in_card_x <= IslandUiModel::HORIZ_CARD_WIDTH
            {
                let idx = rt.ui.scroll_offset + col;
                if let Some(item) = rt.ui.items.get(idx).cloned() {
                    if rt.ui.batch_mode || is_key_down(VK_CONTROL.0) {
                        rt.ui.selected_index = idx;
                        rt.ui.batch_mode = true;
                        rt.ui.toggle_batch_item(&item.id);
                        ensure_anim_timer(rt);
                        render_and_present(rt);
                        return None;
                    }

                    if y >= cy_bot - 34.0 && y <= cy_bot - 6.0 {
                        let cw = IslandUiModel::HORIZ_CARD_WIDTH;
                        if in_card_x >= cw - 30.0 && in_card_x <= cw - 6.0 {
                            delete_item_with_undo(rt, &item.id);
                            return None;
                        } else if in_card_x >= cw - 56.0 && in_card_x <= cw - 32.0 {
                            let _ = rt.engine.set_favorite(&item.id, !item.favorite);
                            refresh_list(rt);
                            render_and_present(rt);
                            return None;
                        } else if in_card_x >= cw - 82.0 && in_card_x <= cw - 58.0 {
                            let _ = rt.engine.set_pinned(&item.id, !item.pinned);
                            refresh_list(rt);
                            render_and_present(rt);
                            return None;
                        } else if in_card_x >= cw - 108.0 && in_card_x <= cw - 84.0 {
                            open_or_toggle_image_preview(rt, idx);
                            return None;
                        }
                    }

                    if item.item_type == ItemType::Image && !is_key_down(VK_SHIFT.0) {
                        open_or_toggle_image_preview(rt, idx);
                    } else {
                        rt.ui.selected_index = idx;
                        ensure_anim_timer(rt);
                        copy_selected_item(rt, is_key_down(VK_SHIFT.0));
                    }
                }
            }
            return None;
        }
    } else if x >= 8.0 && x <= ew - 8.0 && y >= list_top && y < list_bottom {
        let row = ((y - list_top) / IslandUiModel::ROW_HEIGHT).floor() as usize;
        let idx = rt.ui.scroll_offset + row;
        if let Some(item) = rt.ui.items.get(idx).cloned() {
            if rt.ui.batch_mode || is_key_down(VK_CONTROL.0) {
                rt.ui.selected_index = idx;
                rt.ui.batch_mode = true;
                rt.ui.toggle_batch_item(&item.id);
                ensure_anim_timer(rt);
                render_and_present(rt);
                return None;
            }

            if x >= ew - 40.0 {
                delete_item_with_undo(rt, &item.id);
            } else if x >= ew - 68.0 {
                let _ = rt.engine.set_favorite(&item.id, !item.favorite);
                refresh_list(rt);
                render_and_present(rt);
            } else if x >= ew - 96.0 {
                let _ = rt.engine.set_pinned(&item.id, !item.pinned);
                refresh_list(rt);
                render_and_present(rt);
            } else if x >= ew - 124.0 {
                open_or_toggle_image_preview(rt, idx);
            } else if item.item_type == ItemType::Image && !is_key_down(VK_SHIFT.0) {
                open_or_toggle_image_preview(rt, idx);
            } else {
                rt.ui.selected_index = idx;
                ensure_anim_timer(rt);
                copy_selected_item(rt, is_key_down(VK_SHIFT.0));
            }
        }
        return None;
    }

    None
}

fn scale_alpha(rgba: [f32; 4], mult: f32) -> [f32; 4] {
    [rgba[0], rgba[1], rgba[2], (rgba[3] * mult).clamp(0.0, 1.0)]
}

unsafe fn make_brush(rt: &ID2D1RenderTarget, rgba: [f32; 4]) -> Option<ID2D1SolidColorBrush> {
    d2d_kit::cached_brush(rt, rgba)
}

unsafe fn draw_icon_hover_pill(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    size: f32,
    brush: &ID2D1SolidColorBrush,
) {
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: x,
            top: y,
            right: x + size,
            bottom: y + size,
        },
        radiusX: UiRadius::CONTROL,
        radiusY: UiRadius::CONTROL,
    };
    rt.FillRoundedRectangle(&rr, brush);
}

fn ensure_shelf_icon<'a>(
    cache: &'a mut HashMap<PathBuf, ID2D1Bitmap>,
    rt: &ID2D1RenderTarget,
    hwnd: HWND,
    path: &PathBuf,
) -> Option<&'a ID2D1Bitmap> {
    if !cache.contains_key(path) {
        if let Some(rgba) = shell_icons::get_or_request(path, hwnd, true) {
            if let Some(bmp) = unsafe { shell_icons::create_d2d_bitmap(rt, &rgba) } {
                if cache.len() >= 128 {
                    cache.clear();
                }
                cache.insert(path.clone(), bmp);
            }
        }
    }
    cache.get(path)
}

/// Renders the entire per-pixel alpha layered Dynamic Island + optional Preview Popover
/// and commits atomically via `UpdateLayeredWindow`.
fn render_and_present(app: &mut AppRuntime) {
    let hidden_icon_mode = !app.engine.config().trigger.show_icon;
    let show_edge_bar = hidden_icon_mode && should_show_collapsed_surface(app);
    let notif_banner_e = app.ui.anim.eased_notif_banner();
    if app.ui.visibility == IslandVisibility::Pill
        && !should_show_collapsed_surface(app)
        && app.ui.anim.expand_t <= 0.005
        && notif_banner_e <= 0.005
    {
        return;
    }
    let scale = sync_monitor_work_area(app);
    app.panel_scale = scale;
    if show_edge_bar {
        let trig = &app.engine.config().trigger;
        let bw = (trig.edge_bar_width_px as f32).clamp(24.0, 480.0);
        let bh = (trig.edge_bar_height_px as f32).clamp(2.0, 16.0);
        app.ui.edge_bar_envelope_w = bw + 40.0;
        app.ui.edge_bar_envelope_h = bh + 14.0;
    } else {
        app.ui.edge_bar_envelope_w = 0.0;
        app.ui.edge_bar_envelope_h = 0.0;
    }
    let (lw, lh) = app.ui.layered_window_logical_size();
    let pw_px = (lw as f32 * scale).round() as i32;
    let ph_px = (lh as f32 * scale).round() as i32;

    let (iw, ih) = app.ui.current_island_size();
    let (env_w, _) = app.ui.envelope_island_size();
    let mr = app.active_monitor;
    let mon_w = mr.right - mr.left;
    let panel_x_px = ((env_w + IslandUiModel::SHADOW_PAD_X as f32 * 2.0) * scale).round() as i32;
    let anchor = app.engine.config().trigger.anchor(mon_w);
    let pad = (IslandUiModel::SHADOW_PAD_X as f32 * scale).round() as i32;
    let panel_left = (anchor - panel_x_px / 2).clamp(-pad, (mon_w - panel_x_px + pad).max(-pad));
    let (prev_panel_w, _) = app.ui.visual_preview_panel_size();
    let extra = ((prev_panel_w + IslandUiModel::PREVIEW_GAP as f32) * scale).round() as i32;
    app.ui.preview_left = anchor > mon_w / 2 && panel_left + panel_x_px + extra > mon_w + pad;
    let inset = app.ui.panel_inset();
    let window_left = panel_left - (inset * scale).round() as i32;
    let dst_x = mr.left + window_left.clamp(-pad, (mon_w - pw_px + pad).max(-pad));
    // Keep HWND Y rock-steady at monitor top; never shift window by integer pixels on hover/cue.
    let dst_y = mr.top;

    let expand_e = app.ui.anim.eased_expand();
    let prev_e = app.ui.anim.eased_preview();
    let hidden_fade = if hidden_icon_mode {
        app.ui.anim.hidden_panel_alpha()
    } else {
        1.0
    };
    // Lock the morphing island's horizontal center to `anchor` with sub-pixel precision inside
    // the fixed-envelope HWND so expand/collapse never triggers DWM surface resize or 1px shimmer.
    let panel_anchor_x = if inset > 0.5 {
        IslandUiModel::SHADOW_PAD_X as f32 + inset + env_w * 0.5
    } else {
        (mr.left + anchor - dst_x) as f32 / scale
    };
    let max_ox = (lw as f32 - iw - IslandUiModel::SHADOW_PAD_X as f32 + 2.0)
        .max(IslandUiModel::SHADOW_PAD_X as f32 - 2.0);
    let ox = (panel_anchor_x - iw * 0.5).clamp(IslandUiModel::SHADOW_PAD_X as f32 - 2.0, max_ox);
    // In hidden-icon mode, smoothly emerge vertically from the top edge bar instead of popping below it.
    let oy = if hidden_icon_mode && hidden_fade < 0.999 {
        let emerge_top = (2.0 + app.engine.config().trigger.edge_bar_height_px as f32 * 0.5)
            .clamp(3.0, IslandUiModel::SHADOW_PAD_TOP as f32);
        lerp(emerge_top, IslandUiModel::SHADOW_PAD_TOP as f32, hidden_fade)
    } else {
        IslandUiModel::SHADOW_PAD_TOP as f32
    };
    let corner_r = app.ui.island_radius();
    let horiz = app.ui.is_horizontal();
    let (prev_rel_x, prev_rel_y, prev_w, prev_h) = app.ui.visual_preview_rect_logical();
    let prev_draw_x = ox
        + prev_rel_x
        + if horiz {
            0.0
        } else {
            lerp(if app.ui.preview_left { 14.0 } else { -14.0 }, 0.0, prev_e)
        };
    let prev_draw_y = oy + prev_rel_y + if horiz { lerp(-12.0, 0.0, prev_e) } else { 0.0 };

    app.last_panel_ox = ox;
    let mut sr_left = dst_x + (ox * scale).floor() as i32;
    let mut sr_top = dst_y + (oy * scale).floor() as i32;
    let mut sr_right = dst_x + ((ox + iw) * scale).ceil() as i32;
    let mut sr_bottom = dst_y + ((oy + ih) * scale).ceil() as i32;
    if prev_e > 0.01 && expand_e > 0.5 && app.ui.preview_item().is_some() {
        sr_left = sr_left.min(dst_x + (prev_draw_x * scale).floor() as i32);
        sr_top = sr_top.min(dst_y + (prev_draw_y * scale).floor() as i32);
        sr_right = sr_right.max(dst_x + ((prev_draw_x + prev_w) * scale).ceil() as i32);
        sr_bottom = sr_bottom.max(dst_y + ((prev_draw_y + prev_h) * scale).ceil() as i32);
    }
    app.last_panel_screen_rect = RECT {
        left: sr_left,
        top: sr_top,
        right: sr_right,
        bottom: sr_bottom,
    };

    let searching = unified::active(app);
    let Some(ref mut d2d) = app.d2d else {
        return;
    };
    if d2d.surface.ensure_size(pw_px, ph_px, scale).is_err() {
        return;
    }

    // 9-slice D2D shadow specs using canonical radius/sigma tiers (100% cache hit during morphs,
    // zero per-frame CPU Gaussian rasterization or full-canvas DIB memset).
    let translucent_bg = app.ui.bg_opacity_percent < 100;
    let shadow_specs = if !app.ui.low_power {
        let (canon_r, canon_dy, canon_sigma) = if expand_e > 0.002 {
            (UiRadius::PANEL, 9.0, 12.0)
        } else {
            (16.0, 3.5, 5.5)
        };
        let base_alpha = if app.ui.dark_mode {
            lerp(0.32, 0.38, expand_e)
        } else {
            lerp(0.18, 0.24, expand_e)
        };
        let shadow_alpha = base_alpha * hidden_fade;
        let primary = if shadow_alpha > 0.002 {
            Some(ShadowSpec {
                x: ox,
                y: oy,
                w: iw,
                h: ih,
                radius: canon_r,
                offset_y: canon_dy,
                sigma: canon_sigma,
                max_alpha: shadow_alpha * 0.78,
                contact: false,
                cutout_interior: translucent_bg,
            })
        } else {
            None
        };
        let preview = if prev_e > 0.01 && expand_e > 0.5 && app.ui.preview_item().is_some() {
            Some(ShadowSpec {
                x: prev_draw_x,
                y: prev_draw_y,
                w: prev_w,
                h: prev_h,
                radius: UiRadius::PANEL,
                offset_y: 9.0,
                sigma: 12.0,
                max_alpha: shadow_alpha * prev_e,
                contact: true,
                cutout_interior: translucent_bg,
            })
        } else {
            None
        };
        [primary, preview]
    } else {
        [None, None]
    };

    let rt: ID2D1RenderTarget = d2d.surface.rt.clone().into();
    d2d.typo.apply_render_target_tuning(&rt, app.ui.dark_mode);
    let d2d_factory = d2d.d2d_factory.clone();
    let dwrite_factory = d2d.dwrite_factory.clone();
    let panel_layer = d2d.panel_layer.clone();
    let preview_layer = d2d.preview_layer.clone();
    let img_layer = d2d.img_layer.clone();

    unsafe {
        rt.BeginDraw();
        rt.Clear(Some(&D2D1_COLOR_F::default()));
        d2d.surface.draw_d2d_shadows(&d2d_factory, shadow_specs);
    }

    let pal = app.ui.palette();
    let Some(brushes) = (unsafe {
        d2d.cached_brushes(app.ui.dark_mode, app.ui.bg_opacity_percent, pal)
    }) else {
        unsafe {
            let _ = rt.EndDraw(None, None);
        }
        return;
    };
    let stroke = d2d.round_stroke.as_ref();
    let paused = app.engine.is_paused();
    let fs = app.engine.runtime_state().fullscreen_detected;
    let now_ms = chrono::Utc::now().timestamp_millis();

    let PaletteBrushes {
        bg: b_bg,
        border: b_border,
        ink1: b_ink1,
        ink2: b_ink2,
        ink3: b_ink3,
        hair: b_hair,
        hover: b_hover,
        sel: b_sel,
        btn_hov: b_btn_hov,
        accent: b_accent,
        accent_soft: b_accent_soft,
        ok: b_ok,
        warn: b_warn,
        danger: b_danger,
        white: b_white,
        scrim_dark: b_scrim_dark,
        scroll_thumb: b_scroll_thumb,
        card_bg: b_cached_card_bg,
        card_border: b_cached_card_border,
        ..
    } = brushes;

    unsafe {
        // Hidden-mode sleek luminous top-edge indicator bar (dissolves cleanly before the
        // emerging island panel appears — zero overlap between bar and expanding surface).
        let bar_fade = app.ui.anim.edge_bar_alpha();
        if show_edge_bar && bar_fade > 0.005 {
            let cue_e = app.ui.anim.eased_cue();
            let pulse_e = app.ui.anim.eased_toast();
            let energy = cue_e.max(pulse_e * 0.72);
            let trig = &app.engine.config().trigger;
            let base_w = (trig.edge_bar_width_px as f32).clamp(24.0, 480.0);
            let base_h = (trig.edge_bar_height_px as f32).clamp(2.0, 16.0);
            let bar_col = trig.edge_bar_rgba(1.0);
            let grow_w = (base_w * 0.20).clamp(10.0, 24.0);
            let max_bar_w = (lw as f32 - 16.0).max(base_w);
            let bar_w = lerp(base_w, (base_w + grow_w).min(max_bar_w), energy);
            let grow_h = (base_h * 0.28).clamp(1.0, 2.5);
            let bar_h = lerp(base_h, base_h + grow_h, energy);
            // Keep top anchor fixed at 2.0px so hovering never triggers vertical sub-pixel shimmer
            let bar_top = 2.0;
            let cx = ox + iw * 0.5;
            let bl = cx - bar_w * 0.5;
            let br = cx + bar_w * 0.5;
            let bb = bar_top + bar_h;
            let br_rad = UiRadius::pill(bar_h);

            // Layer 1: Single smooth ambient glow halo tinted to the configured bar color
            let outer_a = lerp(0.12, 0.28, energy) * bar_fade;
            if outer_a > 0.004 {
                if let Some(b_aura) = make_brush(&rt, scale_alpha(bar_col, outer_a)) {
                    let pad_x = lerp(2.5, 6.0, energy);
                    let pad_y = lerp(1.0, 2.4, energy);
                    let aura_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: (bl - pad_x).max(1.0),
                            top: (bar_top - pad_y).max(0.0),
                            right: (br + pad_x).min(lw as f32 - 1.0),
                            bottom: bb + pad_y,
                        },
                        radiusX: br_rad + pad_y,
                        radiusY: br_rad + pad_y,
                    };
                    rt.FillRoundedRectangle(&aura_rr, &b_aura);
                }
            }

            // Layer 2: Crisp colored indicator capsule
            let idle_alpha = if trig.enabled { 0.78 } else { 0.44 };
            let bar_alpha = lerp(idle_alpha, 0.98, energy) * bar_fade;
            if let Some(b_bar) = make_brush(&rt, scale_alpha(bar_col, bar_alpha)) {
                let bar_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: bl,
                        top: bar_top,
                        right: br,
                        bottom: bb,
                    },
                    radiusX: br_rad,
                    radiusY: br_rad,
                };
                rt.FillRoundedRectangle(&bar_rr, &b_bar);
            }

            // Layer 3: Subtle continuous center-out sheen proportional to dwell_progress (starts at 0)
            let sweep = if cue_e > 0.005 {
                app.ui.anim.dwell_progress.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let sheen_alpha = 0.42 * cue_e * sweep * bar_fade;
            if sheen_alpha > 0.01 {
                let core_w = (bar_w - 4.0).max(4.0) * sweep;
                let core_h = (bar_h * 0.52).clamp(1.2, 6.0);
                let core_top = bar_top + (bar_h - core_h) * 0.5;
                let sheen_col = [
                    lerp(bar_col[0], 1.0, 0.80),
                    lerp(bar_col[1], 1.0, 0.80),
                    lerp(bar_col[2], 1.0, 0.80),
                    sheen_alpha,
                ];
                if let Some(b_core) = make_brush(&rt, sheen_col) {
                    let core_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: cx - core_w * 0.5,
                            top: core_top,
                            right: cx + core_w * 0.5,
                            bottom: core_top + core_h,
                        },
                        radiusX: UiRadius::pill(core_h),
                        radiusY: UiRadius::pill(core_h),
                    };
                    rt.FillRoundedRectangle(&core_rr, &b_core);
                }
            }
        }

        // Anti-aliased Single Rounded Island Surface sitting on the 9-slice D2D Gaussian shadow
        let panel_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: ox,
                top: oy,
                right: ox + iw,
                bottom: oy + ih,
            },
            radiusX: corner_r,
            radiusY: corner_r,
        };
        if hidden_fade > 0.005 {
            if hidden_fade < 0.99 {
                if let Some(b_fade_bg) = make_brush(&rt, scale_alpha(pal.island_bg, hidden_fade)) {
                    rt.FillRoundedRectangle(&panel_rr, &b_fade_bg);
                }
            } else {
                rt.FillRoundedRectangle(&panel_rr, &b_bg);
            }
        }

        // Clip interior content to the morphing rounded island geometry ONLY during active
        // expand/collapse or hidden-fade transitions (skipped completely when settled expanded!).
        let content_alpha = app.ui.anim.expanded_content_alpha();
        let need_panel_layer = expand_e < 0.999 || hidden_fade < 0.999;
        let mut pushed_panel_layer = false;
        if need_panel_layer {
            if let Ok(geom) = d2d_factory.CreateRoundedRectangleGeometry(&panel_rr) {
                let layer_opacity = if content_alpha > 0.005 {
                    hidden_fade * content_alpha
                } else {
                    hidden_fade
                };
                let mut layer_params = D2D1_LAYER_PARAMETERS {
                    contentBounds: panel_rr.rect,
                    geometricMask: std::mem::ManuallyDrop::new(Some(geom.into())),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: layer_opacity,
                    opacityBrush: std::mem::ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS_NONE,
                };
                rt.PushLayer(&layer_params, panel_layer.as_ref());
                // PushLayer borrows the mask. Release the extra COM reference in the ABI struct.
                std::mem::ManuallyDrop::drop(&mut layer_params.geometricMask);
                pushed_panel_layer = true;
            }
        }

        let collapsed_alpha = app.ui.anim.collapsed_content_alpha();

        // Render Live-Activity Windows notification banner pill when a new system notification arrives
        if collapsed_alpha > 0.005 && notif_banner_e > 0.05 {
            if let Some(ref notif) = app.ui.active_banner {
                let pill_alpha = collapsed_alpha
                    * ((notif_banner_e - 0.08) / 0.92).clamp(0.0, 1.0);
                if pill_alpha > 0.01 {
                    let b_n_badge = make_brush(&rt, scale_alpha(pal.accent_soft, pill_alpha))
                        .unwrap_or_else(|| b_accent_soft.clone());
                    let b_n_acc = make_brush(&rt, scale_alpha(pal.accent, pill_alpha))
                        .unwrap_or_else(|| b_accent.clone());
                    let b_n_ink1 = make_brush(&rt, scale_alpha(pal.ink_primary, pill_alpha))
                        .unwrap_or_else(|| b_ink1.clone());
                    let b_n_ink2 = make_brush(&rt, scale_alpha(pal.ink_secondary, pill_alpha))
                        .unwrap_or_else(|| b_ink2.clone());

                    let badge_cx = ox + 24.0;
                    let badge_cy = oy + ih * 0.5;
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: badge_cx, y: badge_cy },
                            radiusX: 14.0,
                            radiusY: 14.0,
                        },
                        &b_n_badge,
                    );
                    draw_bell(&rt, badge_cx - 8.0, badge_cy - 8.0, true, &b_n_acc, stroke);

                    let headline = notif.banner_headline();
                    let subtitle = notif.banner_subtitle();
                    draw_text(
                        &rt,
                        &d2d.font_bold,
                        &headline,
                        D2D_RECT_F {
                            left: ox + 46.0,
                            top: oy + 7.0,
                            right: ox + iw - 16.0,
                            bottom: oy + 25.0,
                        },
                        &b_n_ink1,
                    );
                    draw_text(
                        &rt,
                        &d2d.font_small,
                        &subtitle,
                        D2D_RECT_F {
                            left: ox + 46.0,
                            top: oy + 25.5,
                            right: ox + iw - 16.0,
                            bottom: oy + ih - 5.0,
                        },
                        if notif.otp_code.is_some() { &b_n_acc } else { &b_n_ink2 },
                    );
                }
            }
        } else if collapsed_alpha > 0.005 && !hidden_icon_mode {
            // Render macOS Dynamic Island compact icon/telemetry capsule (strictly dissolves before
            // expanded content appears — zero overlap during expand/collapse!).
            let pill_alpha = collapsed_alpha;
            let toast_e = app.ui.anim.eased_toast();
            let hover_e = app.ui.anim.eased_pill_hover();

            let icon_alpha = pill_alpha * lerp(0.92, 1.0, hover_e.max(toast_e));
            let b_p_icon = make_brush(&rt, scale_alpha(pal.ink_primary, icon_alpha))
                .unwrap_or_else(|| b_ink1.clone());
            let b_p_clasp = make_brush(&rt, scale_alpha(pal.accent, icon_alpha))
                .unwrap_or_else(|| b_accent.clone());
            let b_p_lines = make_brush(&rt, scale_alpha(pal.ink_secondary, icon_alpha))
                .unwrap_or_else(|| b_ink2.clone());
            let b_p_dot = make_brush(
                &rt,
                scale_alpha(
                    if app.ui.unread_notifications > 0 || !app.shelf.is_empty() {
                        pal.accent
                    } else if paused {
                        pal.status_warn
                    } else if fs {
                        pal.ink_muted
                    } else {
                        pal.status_ok
                    },
                    pill_alpha,
                ),
            )
            .unwrap_or_else(|| b_ok.clone());

            // Dead-center ClipIsland signature mark in icon-only mode; sits on the left when
            // live telemetry data or a transient toast is displayed.
            let has_live = app.ui.pill_live_text.is_some();
            let icon_x = if has_live {
                ox + 12.0
            } else {
                lerp(ox + iw * 0.5 - 8.0, ox + 14.0, toast_e)
            };
            let icon_y = oy + (ih - 16.0) * 0.5;
            draw_brand_mark(&rt, icon_x, icon_y, &b_p_icon, &b_p_clasp, &b_p_lines, stroke);

            // Tiny luminous emerald/amber/blue status dot tucked at bottom-right with crisp cutout ring
            let dot_cx = icon_x + 14.0;
            let dot_cy = icon_y + 13.8;
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: dot_cx, y: dot_cy },
                    radiusX: 3.7,
                    radiusY: 3.7,
                },
                &b_bg,
            );
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: dot_cx, y: dot_cy },
                    radiusX: 2.4,
                    radiusY: 2.4,
                },
                &b_p_dot,
            );

            // Live telemetry readout (strictly disjoint crossfade from transient toast)
            let live_alpha = app.ui.anim.pill_live_alpha() * pill_alpha;
            if live_alpha > 0.01 {
                if let Some(ref live_txt) = app.ui.pill_live_text {
                    let b_live = make_brush(&rt, scale_alpha(pal.ink_primary, live_alpha))
                        .unwrap_or_else(|| b_ink1.clone());
                    draw_text(
                        &rt,
                        &d2d.font_small,
                        live_txt,
                        D2D_RECT_F {
                            left: ox + 36.0,
                            top: oy + (ih - 16.0) * 0.5 + 0.5,
                            right: ox + iw - 12.0,
                            bottom: oy + ih - 4.0,
                        },
                        &b_live,
                    );
                }
            }

            // Live-Activity transient toast label (fades in strictly after live telemetry clears)
            let toast_alpha = app.ui.anim.pill_toast_alpha() * pill_alpha;
            if toast_alpha > 0.01 {
                if let Some(ref msg) = app.ui.toast_message {
                    let b_toast = make_brush(&rt, scale_alpha(pal.ink_primary, toast_alpha))
                        .unwrap_or_else(|| b_ink1.clone());
                    draw_text(
                        &rt,
                        &d2d.font_small,
                        msg,
                        D2D_RECT_F {
                            left: ox + 38.0,
                            top: oy + (ih - 16.0) * 0.5 + 0.5,
                            right: ox + iw - 14.0,
                            bottom: oy + ih - 4.0,
                        },
                        &b_toast,
                    );
                }
            }

            // Integrated subtle bottom dwell progress rim inside the pill (replaces competing top bar)
            let cue_e = app.ui.anim.eased_cue();
            let dwell_p = app.ui.anim.dwell_progress.clamp(0.0, 1.0);
            if cue_e > 0.01 && dwell_p > 0.01 {
                let rim_alpha = 0.72 * cue_e * pill_alpha;
                if rim_alpha > 0.01 {
                    let max_w = (iw - 24.0).max(16.0);
                    let rim_w = max_w * dwell_p;
                    let cx = ox + iw * 0.5;
                    let rim_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: cx - rim_w * 0.5,
                            top: oy + ih - 2.6,
                            right: cx + rim_w * 0.5,
                            bottom: oy + ih - 0.6,
                        },
                        radiusX: 1.0,
                        radiusY: 1.0,
                    };
                    if let Some(b_rim) = make_brush(&rt, scale_alpha(pal.accent, rim_alpha)) {
                        rt.FillRoundedRectangle(&rim_rr, &b_rim);
                    }
                }
            }
        }

        // Gentle Raycast/macOS-style content emergence: subtle 0.92 -> 1.0 scale centered on
        // `ox + iw * 0.5` + `-8px -> 0px` top-anchored glide, while `panel_layer` handles opacity
        // so all interior brushes stay 100% static cached COM objects.
        if content_alpha > 0.005 {
            let (ew, eh) = app.ui.expanded_size();
            let morphing_content = expand_e < 0.999;
            if morphing_content {
                let k = lerp(0.92, 1.0, content_alpha);
                let slide_y = lerp(-8.0, 0.0, content_alpha);
                let src_cx = ox + ew * 0.5;
                let dst_cx = ox + iw * 0.5;
                rt.SetTransform(&Matrix3x2 {
                    M11: k,
                    M22: k,
                    M31: dst_cx - k * src_cx,
                    M32: oy * (1.0 - k) + slide_y,
                    ..Default::default()
                });
            }

            let b_c_ink1 = b_ink1.clone();
            let b_c_ink2 = b_ink2.clone();
            let b_c_ink3 = b_ink3.clone();
            let b_card_bg = b_cached_card_bg.clone();
            let b_card_border = b_cached_card_border.clone();

            // Helper closure: renders a crisp rounded search field with magnifying glass, blinking caret,
            // select-all highlight, and clickable clear `×` button.
            let draw_search_field = |box_l: f32, box_t: f32, box_r: f32, box_b: f32| {
                let field_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: box_l,
                        top: box_t,
                        right: box_r,
                        bottom: box_b,
                    },
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                };
                rt.FillRoundedRectangle(&field_rr, &b_card_bg);
                rt.DrawRoundedRectangle(&field_rr, &b_card_border, 0.9, None);

                let mid_y = (box_t + box_b) * 0.5;
                let unified = app.ui.active_view == IslandView::Clipboard;
                if unified {
                    draw_text(&rt, &d2d.font_small_center, if searching { "返回" } else { "全搜" }, D2D_RECT_F {
                        left: box_l, right: box_l + 44.0, top: box_t, bottom: box_b,
                    }, if app.ui.hover == HoverTarget::SearchAll { &b_c_ink1 } else { &b_accent });
                } else {
                    draw_search(&rt, box_l + 9.0, mid_y - 7.5, &b_c_ink3, stroke);
                }

                let has_query = !app.ui.search_query.is_empty();
                let search_display = if has_query {
                    app.ui.search_query.as_str()
                } else if searching {
                    "搜索剪贴板、便签和文件"
                } else if app.ui.is_files_view() {
                    "全盘秒搜文件名 (如 合同 .pdf d:)"
                } else if app.ui.is_shelf_view() {
                    "筛选文件名或路径"
                } else {
                    ZH.search_placeholder
                };
                let text_l = box_l + if unified { 44.0 } else { 30.0 };
                let text_r = if has_query { box_r - 26.0 } else { box_r - 8.0 };
                let max_w = (text_r - text_l).max(8.0);
                if has_query && app.ui.search_select_all {
                    let full_w = measure_text_width(
                        &dwrite_factory,
                        &d2d.font_body,
                        &app.ui.search_query,
                        max_w,
                    )
                    .min(max_w);
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: text_l - 2.0,
                                top: mid_y - 9.5,
                                right: text_l + 2.0 + full_w,
                                bottom: mid_y + 9.5,
                            },
                            radiusX: 4.0,
                            radiusY: 4.0,
                        },
                        &b_accent_soft,
                    );
                }
                draw_text(
                    &rt,
                    &d2d.font_body,
                    search_display,
                    D2D_RECT_F {
                        left: text_l,
                        top: box_t + 5.5,
                        right: text_r,
                        bottom: box_b - 3.0,
                    },
                    if has_query { &b_c_ink1 } else { &b_c_ink3 },
                );
                if content_alpha > 0.95 && app.ui.caret_visible {
                    let caret_offset = if has_query {
                        let mut byte_idx = app.ui.search_cursor.min(app.ui.search_query.len());
                        while byte_idx > 0 && !app.ui.search_query.is_char_boundary(byte_idx) {
                            byte_idx -= 1;
                        }
                        measure_text_width(
                            &dwrite_factory,
                            &d2d.font_body,
                            &app.ui.search_query[..byte_idx],
                            max_w,
                        )
                    } else {
                        0.0
                    };
                    let caret_x = (text_l + 0.5 + caret_offset).min(text_r - 1.0);
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: caret_x,
                                top: mid_y - 8.0,
                                right: caret_x + 1.6,
                                bottom: mid_y + 8.0,
                            },
                            radiusX: 0.8,
                            radiusY: 0.8,
                        },
                        &b_accent,
                    );
                }
                if has_query {
                    let cx_btn = box_r - 26.0;
                    let cy_btn = mid_y - 12.0;
                    if app.ui.hover == HoverTarget::SearchClear {
                        draw_icon_hover_pill(&rt, cx_btn, cy_btn, 24.0, &b_btn_hov);
                    }
                    draw_close(
                        &rt,
                        cx_btn + 4.0,
                        cy_btn + 4.0,
                        if app.ui.hover == HoverTarget::SearchClear {
                            &b_c_ink1
                        } else {
                            &b_c_ink3
                        },
                        stroke,
                    );
                }
            };

            // 1. Primary Navigation Bar (Row 1, y=0..44):
            //    Left: 5-module segmented switcher [ 剪贴板 | 日历 | 中转站 | 文件 | 通知• ]
            //    Middle (Horizontal only): Search field / Shelf subtitle
            //    Right: Only 2 global window controls [ ⚙ | ^ ]
            let nav_track_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: ox + 12.0,
                    top: oy + 8.0,
                    right: ox + 306.0,
                    bottom: oy + 36.0,
                },
                radiusX: 9.0,
                radiusY: 9.0,
            };
            rt.FillRoundedRectangle(&nav_track_rr, &b_hover);
            let b_nav_active = make_brush(
                &rt,
                if app.ui.dark_mode {
                    [1.0, 1.0, 1.0, 0.14]
                } else {
                    [1.0, 1.0, 1.0, 0.98]
                },
            )
            .unwrap_or_else(|| b_sel.clone());

            let nav_items: [(IslandView, HoverTarget, &str, f32, f32); 5] = [
                (IslandView::Clipboard, HoverTarget::HeaderClipboard, "剪贴板", 14.0, 76.0),
                (IslandView::Calendar, HoverTarget::HeaderCalendar, "日历", 76.0, 130.0),
                (IslandView::Shelf, HoverTarget::HeaderShelf, ZH.shelf_title, 130.0, 192.0),
                (IslandView::Files, HoverTarget::HeaderFiles, "文件", 192.0, 246.0),
                (IslandView::Notifications, HoverTarget::HeaderNotifications, "通知", 246.0, 304.0),
            ];
            for (view, target, label, nl, nr) in nav_items {
                let active = app.ui.active_view == view;
                let hovered = app.ui.hover == target;
                let cell = D2D_RECT_F {
                    left: ox + nl,
                    top: oy + 10.0,
                    right: ox + nr,
                    bottom: oy + 34.0,
                };
                if active {
                    let pill_rr = D2D1_ROUNDED_RECT {
                        rect: cell,
                        radiusX: 7.0,
                        radiusY: 7.0,
                    };
                    rt.FillRoundedRectangle(&pill_rr, &b_nav_active);
                    if !app.ui.dark_mode {
                        rt.DrawRoundedRectangle(&pill_rr, &b_card_border, 0.8, None);
                    }
                } else if hovered {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: cell,
                            radiusX: 7.0,
                            radiusY: 7.0,
                        },
                        &b_btn_hov,
                    );
                }
                draw_text(
                    &rt,
                    &d2d.font_small_center,
                    label,
                    if view == IslandView::Shelf && !app.shelf.is_empty() {
                        D2D_RECT_F { right: cell.right - 18.0, ..cell }
                    } else {
                        cell
                    },
                    if active { &b_c_ink1 } else { &b_c_ink2 },
                );
                if view == IslandView::Shelf && !app.shelf.is_empty() {
                    let badge = D2D_RECT_F {
                        left: cell.right - 21.0,
                        right: cell.right - 2.0,
                        top: cell.top + 3.0,
                        bottom: cell.bottom - 3.0,
                    };
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT { rect: badge, radiusX: 8.0, radiusY: 8.0 },
                        &b_accent,
                    );
                    draw_text(&rt, &d2d.font_small_center, &app.shelf.len().to_string(), badge, &b_white);
                } else if view == IslandView::Files && app.ui.file_search_status.running {
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: ox + nr - 8.0, y: oy + 17.5 },
                            radiusX: 2.4,
                            radiusY: 2.4,
                        },
                        &b_ok,
                    );
                } else if view == IslandView::Notifications && app.ui.unread_notifications > 0 {
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: ox + nr - 9.0, y: oy + 17.5 },
                            radiusX: 2.6,
                            radiusY: 2.6,
                        },
                        &b_danger,
                    );
                }
            }

            if horiz {
                draw_search_field(ox + 314.0, oy + 7.0, ox + 634.0, oy + 37.0);
            }

            // Right: Only 2 global window controls (Settings + Collapse)
            let hdr_y = oy + 8.0;
            if app.ui.hover == HoverTarget::HeaderSettings {
                draw_icon_hover_pill(&rt, ox + ew - 70.0, hdr_y, 28.0, &b_btn_hov);
            }
            draw_settings(&rt, ox + ew - 64.0, hdr_y + 6.0, &b_c_ink2, stroke);

            if app.ui.hover == HoverTarget::HeaderCollapse {
                draw_icon_hover_pill(&rt, ox + ew - 38.0, hdr_y, 28.0, &b_btn_hov);
            }
            draw_chevron_up(&rt, ox + ew - 32.0, hdr_y + 6.0, &b_c_ink2, stroke);

            rt.DrawLine(
                D2D_POINT_2F { x: ox, y: oy + IslandUiModel::HEADER_HEIGHT },
                D2D_POINT_2F { x: ox + ew, y: oy + IslandUiModel::HEADER_HEIGHT },
                &b_hair,
                1.0,
                None,
            );

            // 2. Contextual Banner (Batch / Undo / Paused / Fullscreen)
            let has_banner = app.ui.has_status_banner(paused, fs);
            if has_banner {
                let by = oy + IslandUiModel::HEADER_HEIGHT;
                rt.FillRectangle(
                    &D2D_RECT_F {
                        left: ox,
                        top: by,
                        right: ox + ew,
                        bottom: by + IslandUiModel::BANNER_HEIGHT,
                    },
                    &b_accent_soft,
                );
                if app.ui.batch_mode {
                    let msg = format!("已选 {} 项", app.ui.batch_selected.len());
                    draw_text(&rt, &d2d.font_small, &msg, D2D_RECT_F { left: ox + 14.0, top: by + 8.0, right: ox + ew - 226.0, bottom: by + 28.0 }, &b_c_ink1);
                    draw_text(&rt, &d2d.font_small, "批量复制", D2D_RECT_F { left: ox + ew - 224.0, top: by + 8.0, right: ox + ew - 162.0, bottom: by + 28.0 }, &b_accent);
                    draw_text(&rt, &d2d.font_small, "导出", D2D_RECT_F { left: ox + ew - 156.0, top: by + 8.0, right: ox + ew - 110.0, bottom: by + 28.0 }, &b_c_ink1);
                    draw_text(&rt, &d2d.font_small, "删除", D2D_RECT_F { left: ox + ew - 104.0, top: by + 8.0, right: ox + ew - 58.0, bottom: by + 28.0 }, &b_danger);
                    draw_text(&rt, &d2d.font_small, "取消", D2D_RECT_F { left: ox + ew - 52.0, top: by + 8.0, right: ox + ew - 10.0, bottom: by + 28.0 }, &b_c_ink2);
                } else if app.ui.undo_banner_active {
                    draw_text(&rt, &d2d.font_small, "已删除 1 项", D2D_RECT_F { left: ox + 14.0, top: by + 8.0, right: ox + ew - 110.0, bottom: by + 28.0 }, &b_c_ink1);
                    draw_text(&rt, &d2d.font_medium, "撤销 (Ctrl+Z)", D2D_RECT_F { left: ox + ew - 102.0, top: by + 7.5, right: ox + ew - 12.0, bottom: by + 28.0 }, &b_accent);
                } else if paused {
                    draw_text(&rt, &d2d.font_small, "已暂停记录", D2D_RECT_F { left: ox + 14.0, top: by + 8.0, right: ox + ew - 72.0, bottom: by + 28.0 }, &b_warn);
                    draw_text(&rt, &d2d.font_medium, "恢复", D2D_RECT_F { left: ox + ew - 50.0, top: by + 7.5, right: ox + ew - 14.0, bottom: by + 28.0 }, &b_accent);
                } else if fs {
                    draw_text(&rt, &d2d.font_small, "全屏静音中", D2D_RECT_F { left: ox + 14.0, top: by + 8.0, right: ox + ew - 14.0, bottom: by + 28.0 }, &b_c_ink2);
                }
            }

            // 3. View-specific Toolbar / Calendar Timeline Chrome
            if app.ui.is_calendar_view() {
                let g = calendar_island_geom(&app.ui, paused, fs);
                let to_rect = |b: (f32, f32, f32, f32)| D2D_RECT_F {
                    left: ox + b.0,
                    top: oy + b.1,
                    right: ox + b.2,
                    bottom: oy + b.3,
                };
                let (ty, tm, td) = today_local_ymd();
                let is_today =
                    app.ui.cal_year == ty && app.ui.cal_month == tm && app.ui.cal_day == td;

                // 3a. Date navigation strip: [ ‹ ] [ 12月30日 周三 ] [ › ] [ 今天 ] ([ 月历 ]) ... [ +标记 ] [ 复盘 ]
                let prev_r = to_rect(g.prev_day);
                if app.ui.hover == HoverTarget::CalPrevDay {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: prev_r,
                            radiusX: UiRadius::CONTROL,
                            radiusY: UiRadius::CONTROL,
                        },
                        &b_btn_hov,
                    );
                }
                draw_text(&rt, &d2d.font_small_center, "‹", prev_r, &b_c_ink2);

                let wk = weekday_cn(app.ui.cal_year, app.ui.cal_month, app.ui.cal_day);
                let date_lbl = format!("{}月{}日 {}", app.ui.cal_month, app.ui.cal_day, wk);
                draw_text(&rt, &d2d.font_medium, &date_lbl, {
                    let mut r = to_rect(g.date_text);
                    r.top += 4.0;
                    r
                }, &b_c_ink1);

                let next_r = to_rect(g.next_day);
                if app.ui.hover == HoverTarget::CalNextDay {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: next_r,
                            radiusX: UiRadius::CONTROL,
                            radiusY: UiRadius::CONTROL,
                        },
                        &b_btn_hov,
                    );
                }
                draw_text(&rt, &d2d.font_small_center, "›", next_r, &b_c_ink2);

                let today_r = to_rect(g.today_btn);
                let today_hov = app.ui.hover == HoverTarget::CalToday;
                if !is_today || today_hov {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: today_r,
                            radiusX: UiRadius::CONTROL,
                            radiusY: UiRadius::CONTROL,
                        },
                        if today_hov {
                            &b_btn_hov
                        } else {
                            &b_accent_soft
                        },
                    );
                }
                draw_text(
                    &rt,
                    &d2d.font_small_center,
                    "今天",
                    today_r,
                    if is_today { &b_c_ink3 } else { &b_accent },
                );

                if let Some(tg) = g.toggle_grid_btn {
                    let tg_r = to_rect(tg);
                    let tg_hov = app.ui.hover == HoverTarget::CalToggleGrid;
                    if app.ui.cal_show_month_grid || tg_hov {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: tg_r,
                                radiusX: UiRadius::CONTROL,
                                radiusY: UiRadius::CONTROL,
                            },
                            if app.ui.cal_show_month_grid {
                                &b_accent_soft
                            } else {
                                &b_btn_hov
                            },
                        );
                    }
                    draw_text(
                        &rt,
                        &d2d.font_small_center,
                        "月历",
                        tg_r,
                        if app.ui.cal_show_month_grid {
                            &b_accent
                        } else {
                            &b_c_ink2
                        },
                    );
                }

                // Active tags + narrative pill in the wide center strip of Horizontal Date Bar
                let tags_slice: &[String] = app
                    .ui
                    .cal_day_digest
                    .as_ref()
                    .map(|d| d.tags.as_slice())
                    .unwrap_or(&[]);
                let narrative = app
                    .ui
                    .cal_day_digest
                    .as_ref()
                    .map(|d| d.narrative.as_str())
                    .unwrap_or("");
                if horiz {
                    let mut ctx_parts: Vec<String> = tags_slice
                        .iter()
                        .take(3)
                        .map(|t| format!("#{t}"))
                        .collect();
                    if !narrative.is_empty() && narrative != "当天暂无剪贴板记录" {
                        ctx_parts.push(narrative.to_string());
                    }
                    let ctx_text = if ctx_parts.is_empty() {
                        "点击 +标记 记录当天项目或客户上下文".to_string()
                    } else {
                        ctx_parts.join("  ·  ")
                    };
                    draw_text(
                        &rt,
                        &d2d.font_small,
                        &ctx_text,
                        D2D_RECT_F {
                            left: ox + g.today_btn.2 + 12.0,
                            top: oy + g.date_bar_top + 10.0,
                            right: ox + g.tag_add_btn.0 - 8.0,
                            bottom: oy + g.date_bar_top + 28.0,
                        },
                        if tags_slice.is_empty() { &b_c_ink3 } else { &b_accent },
                    );
                }

                // Right actions: [ +标记 ] [ 复盘 ]
                let tag_r = to_rect(g.tag_add_btn);
                let tag_hov = app.ui.hover == HoverTarget::CalTagAdd;
                if tag_hov || !tags_slice.is_empty() {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: tag_r,
                            radiusX: UiRadius::CONTROL,
                            radiusY: UiRadius::CONTROL,
                        },
                        if tag_hov { &b_btn_hov } else { &b_accent_soft },
                    );
                }
                let tag_lbl = if tags_slice.is_empty() {
                    "+标记".to_string()
                } else {
                    format!("标记({})", tags_slice.len())
                };
                draw_text(
                    &rt,
                    &d2d.font_small_center,
                    &tag_lbl,
                    tag_r,
                    if tags_slice.is_empty() { &b_c_ink2 } else { &b_accent },
                );

                let night_r = to_rect(g.nightly_btn);
                if app.ui.hover == HoverTarget::CalNightlyDigest {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: night_r,
                            radiusX: UiRadius::CONTROL,
                            radiusY: UiRadius::CONTROL,
                        },
                        &b_accent_soft,
                    );
                }
                draw_text(
                    &rt,
                    &d2d.font_small_center,
                    "复盘",
                    night_r,
                    if app.ui.hover == HoverTarget::CalNightlyDigest {
                        &b_accent
                    } else {
                        &b_c_ink2
                    },
                );

                rt.DrawLine(
                    D2D_POINT_2F {
                        x: ox,
                        y: oy + g.date_bar_top + IslandUiModel::CAL_DATE_BAR_H,
                    },
                    D2D_POINT_2F {
                        x: ox + ew,
                        y: oy + g.date_bar_top + IslandUiModel::CAL_DATE_BAR_H,
                    },
                    &b_hair,
                    1.0,
                    None,
                );

                // 3b. Day-Part selector pills (全天 / 上午 / 下午 / 晚间)
                for (i, &dp_box) in g.day_parts.iter().enumerate() {
                    let part = DayPart::ALL[i];
                    let active =
                        app.ui.cal_selected_hour.is_none() && app.ui.cal_day_part == part;
                    let hovered = app.ui.hover == HoverTarget::CalDayPart(i);
                    let r = to_rect(dp_box);
                    if active || hovered {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: r,
                                radiusX: UiRadius::CONTROL_INNER,
                                radiusY: UiRadius::CONTROL_INNER,
                            },
                            if active { &b_sel } else { &b_hover },
                        );
                    }
                    draw_text(
                        &rt,
                        &d2d.font_small_center,
                        part.label(),
                        r,
                        if active { &b_c_ink1 } else { &b_c_ink2 },
                    );
                }

                // In Vertical mode, show active day tags / selected hour right next to DayPart pills
                if !horiz {
                    let meta_str = if let Some(h) = app.ui.cal_selected_hour {
                        let cnt = app
                            .ui
                            .cal_day_digest
                            .as_ref()
                            .and_then(|d| d.hours.get(h as usize))
                            .map(|b| b.count)
                            .unwrap_or(0);
                        format!("{h:02}:00–{h:02}:59 · {cnt} 条")
                    } else if !tags_slice.is_empty() {
                        tags_slice
                            .iter()
                            .take(3)
                            .map(|t| format!("#{t}"))
                            .collect::<Vec<_>>()
                            .join(" ")
                    } else {
                        narrative.to_string()
                    };
                    let _ = d2d
                        .font_small
                        .SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                    draw_text(
                        &rt,
                        &d2d.font_small,
                        &meta_str,
                        D2D_RECT_F {
                            left: ox + g.day_parts[3].2 + 8.0,
                            top: oy + g.day_parts[0].1 + 2.0,
                            right: ox + ew - 12.0,
                            bottom: oy + g.day_parts[0].3,
                        },
                        if app.ui.cal_selected_hour.is_some() || !tags_slice.is_empty() {
                            &b_accent
                        } else {
                            &b_c_ink3
                        },
                    );
                    let _ = d2d
                        .font_small
                        .SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                }

                // 3c. 24-Hour interactive activity histogram
                let hb_r = to_rect(g.hour_bar_area);
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: hb_r,
                        radiusX: 5.0,
                        radiusY: 5.0,
                    },
                    &b_hover,
                );
                let max_hour_cnt = app
                    .ui
                    .cal_day_digest
                    .as_ref()
                    .map(|d| d.hours.iter().map(|h| h.count).max().unwrap_or(0))
                    .unwrap_or(0)
                    .max(1);
                let hb_w = (hb_r.right - hb_r.left - 6.0).max(24.0);
                let hb_h = (hb_r.bottom - hb_r.top - 4.0).max(6.0);
                let step = hb_w / 24.0;
                let (dp_start, dp_end) = app.ui.cal_day_part.hour_range();
                for h in 0..24u8 {
                    let cnt = app
                        .ui
                        .cal_day_digest
                        .as_ref()
                        .and_then(|d| d.hours.get(h as usize))
                        .map(|b| b.count)
                        .unwrap_or(0);
                    let selected_h = app.ui.cal_selected_hour == Some(h);
                    let hovered_h = app.ui.hover == HoverTarget::CalHourBar(h);
                    let in_part = app.ui.cal_selected_hour.is_none()
                        && h >= dp_start
                        && h < dp_end;
                    let frac = if cnt == 0 {
                        0.0
                    } else {
                        (cnt as f32 / max_hour_cnt as f32).clamp(0.22, 1.0)
                    };
                    let bar_h = if cnt == 0 { 2.0 } else { (hb_h * frac).max(3.5) };
                    let bl = hb_r.left + 3.0 + h as f32 * step + 1.0;
                    let br = (bl + (step - 2.0).max(2.0)).min(hb_r.right - 3.0);
                    let bb = hb_r.bottom - 2.0;
                    let bt = (bb - bar_h).max(hb_r.top + 2.0);
                    let brush = if selected_h || hovered_h {
                        &b_accent
                    } else if cnt > 0 && in_part {
                        &b_accent_soft
                    } else if cnt > 0 {
                        &b_c_ink3
                    } else {
                        &b_hair
                    };
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: bl,
                                top: bt,
                                right: br,
                                bottom: bb,
                            },
                            radiusX: 1.5,
                            radiusY: 1.5,
                        },
                        brush,
                    );
                }

                // 3d. Monday-first 6x7 Month Calendar Grid (always visible left sidebar in Horiz, toggleable in Vertical)
                if let Some(mg) = g.month_grid {
                    if horiz {
                        rt.DrawLine(
                            D2D_POINT_2F {
                                x: ox + IslandUiModel::CAL_HORIZ_SIDEBAR_W,
                                y: oy + g.date_bar_top + IslandUiModel::CAL_DATE_BAR_H,
                            },
                            D2D_POINT_2F {
                                x: ox + IslandUiModel::CAL_HORIZ_SIDEBAR_W,
                                y: oy + g.list_bottom,
                            },
                            &b_hair,
                            1.0,
                            None,
                        );
                    }
                    let month_lbl =
                        format!("{}年{}月", app.ui.cal_grid_year, app.ui.cal_grid_month);
                    draw_text(
                        &rt,
                        &d2d.font_small,
                        &month_lbl,
                        D2D_RECT_F {
                            left: ox + mg.left + 4.0,
                            top: oy + mg.top + 3.0,
                            right: ox + mg.prev_month.0 - 4.0,
                            bottom: oy + mg.top + 20.0,
                        },
                        &b_c_ink1,
                    );
                    let pm_r = to_rect(mg.prev_month);
                    if app.ui.hover == HoverTarget::CalGridPrevMonth {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: pm_r,
                                radiusX: 5.0,
                                radiusY: 5.0,
                            },
                            &b_btn_hov,
                        );
                    }
                    draw_text(&rt, &d2d.font_small_center, "‹", pm_r, &b_c_ink2);

                    let nm_r = to_rect(mg.next_month);
                    if app.ui.hover == HoverTarget::CalGridNextMonth {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: nm_r,
                                radiusX: 5.0,
                                radiusY: 5.0,
                            },
                            &b_btn_hov,
                        );
                    }
                    draw_text(&rt, &d2d.font_small_center, "›", nm_r, &b_c_ink2);

                    // Weekday headers (Monday-first: 一 二 三 四 五 六 日)
                    const WKS: [&str; 7] = ["一", "二", "三", "四", "五", "六", "日"];
                    for (col, wk_s) in WKS.iter().enumerate() {
                        let cl = ox + mg.left + col as f32 * mg.cell_w;
                        draw_text(
                            &rt,
                            &d2d.font_small_center,
                            wk_s,
                            D2D_RECT_F {
                                left: cl,
                                top: oy + mg.wk_top,
                                right: cl + mg.cell_w,
                                bottom: oy + mg.wk_top + 15.0,
                            },
                            &b_c_ink3,
                        );
                    }

                    let cells = build_month_grid(
                        app.ui.cal_grid_year,
                        app.ui.cal_grid_month,
                        (ty, tm, td),
                    );
                    let sel_key = app.ui.cal_day_key();
                    for (idx, cell) in cells.iter().enumerate() {
                        let row = idx / 7;
                        let col = idx % 7;
                        let cl = ox + mg.left + col as f32 * mg.cell_w;
                        let ct = oy + mg.cells_top + row as f32 * mg.cell_h;
                        let cr = cl + mg.cell_w;
                        let cb = ct + mg.cell_h;
                        let is_sel = cell.day_key == sel_key;
                        let is_hov = app.ui.hover == HoverTarget::CalGridCell(idx);
                        let summary = app.ui.cal_month_summaries.get(&cell.day_key);
                        let count = summary.map(|s| s.total_count).unwrap_or(0);
                        let has_tags = summary.is_some_and(|s| !s.tags.is_empty());

                        let pill_rect = D2D_RECT_F {
                            left: cl + 2.0,
                            top: ct + 1.5,
                            right: cr - 2.0,
                            bottom: cb - 1.5,
                        };
                        let pill_rr = D2D1_ROUNDED_RECT {
                            rect: pill_rect,
                            radiusX: 7.0,
                            radiusY: 7.0,
                        };
                        if is_sel {
                            rt.FillRoundedRectangle(&pill_rr, &b_accent_soft);
                            rt.DrawRoundedRectangle(&pill_rr, &b_accent, 1.1, None);
                        } else if is_hov {
                            rt.FillRoundedRectangle(&pill_rr, &b_hover);
                        } else if cell.is_today {
                            rt.DrawRoundedRectangle(&pill_rr, &b_card_border, 0.9, None);
                        }

                        let num_s = cell.day.to_string();
                        let num_brush = if is_sel {
                            &b_accent
                        } else if !cell.in_current_month {
                            &b_c_ink3
                        } else {
                            &b_c_ink1
                        };
                        draw_text(
                            &rt,
                            &d2d.font_small_center,
                            &num_s,
                            D2D_RECT_F {
                                left: pill_rect.left,
                                top: pill_rect.top,
                                right: pill_rect.right,
                                bottom: pill_rect.bottom - 5.0,
                            },
                            num_brush,
                        );

                        // Subtle activity dot (accent) + tag dot (amber) at bottom of active day cell
                        if count > 0 || has_tags {
                            let mid_x = (pill_rect.left + pill_rect.right) * 0.5;
                            let dot_y = pill_rect.bottom - 3.5;
                            if count > 0 && has_tags {
                                rt.FillEllipse(
                                    &D2D1_ELLIPSE {
                                        point: D2D_POINT_2F { x: mid_x - 3.0, y: dot_y },
                                        radiusX: 1.8,
                                        radiusY: 1.8,
                                    },
                                    &b_accent,
                                );
                                rt.FillEllipse(
                                    &D2D1_ELLIPSE {
                                        point: D2D_POINT_2F { x: mid_x + 3.0, y: dot_y },
                                        radiusX: 1.8,
                                        radiusY: 1.8,
                                    },
                                    &b_warn,
                                );
                            } else if count > 0 {
                                rt.FillEllipse(
                                    &D2D1_ELLIPSE {
                                        point: D2D_POINT_2F { x: mid_x, y: dot_y },
                                        radiusX: 1.8,
                                        radiusY: 1.8,
                                    },
                                    &b_accent,
                                );
                            } else {
                                rt.FillEllipse(
                                    &D2D1_ELLIPSE {
                                        point: D2D_POINT_2F { x: mid_x, y: dot_y },
                                        radiusX: 1.8,
                                        radiusY: 1.8,
                                    },
                                    &b_warn,
                                );
                            }
                        }
                    }

                    if !horiz {
                        rt.DrawLine(
                            D2D_POINT_2F {
                                x: ox + 12.0,
                                y: oy + g.list_top - 2.0,
                            },
                            D2D_POINT_2F {
                                x: ox + ew - 12.0,
                                y: oy + g.list_top - 2.0,
                            },
                            &b_hair,
                            1.0,
                            None,
                        );
                    }
                }
            } else if !horiz {
                let tb = oy + app.ui.toolbar_top_y(paused, fs);
                if app.ui.is_notifications_view() {
                    draw_search_field(ox + 12.0, tb + 5.0, ox + ew - 134.0, tb + 35.0);
                    let mark_r = D2D_RECT_F {
                        left: ox + ew - 128.0,
                        top: tb + 6.0,
                        right: ox + ew - 60.0,
                        bottom: tb + 34.0,
                    };
                    if app.ui.hover == HoverTarget::NotifMarkAllRead {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: mark_r, radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL },
                            &b_hover,
                        );
                    }
                    draw_text(
                        &rt,
                        &d2d.font_small_center,
                        ZH.notif_all_read,
                        mark_r,
                        if app.ui.unread_notifications > 0 { &b_accent } else { &b_c_ink3 },
                    );
                    let clear_r = D2D_RECT_F {
                        left: ox + ew - 54.0,
                        top: tb + 6.0,
                        right: ox + ew - 10.0,
                        bottom: tb + 34.0,
                    };
                    if app.ui.hover == HoverTarget::NotifClearAll {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: clear_r, radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL },
                            &b_hover,
                        );
                    }
                    draw_text(&rt, &d2d.font_small_center, ZH.act_clear, clear_r, &b_c_ink3);
                } else if app.ui.is_shelf_view() {
                    draw_search_field(ox + 12.0, tb + 5.0, ox + ew - 160.0, tb + 35.0);
                    if !app.ui.shelf_items.is_empty() {
                        let drag_r = D2D_RECT_F {
                            left: ox + ew - 154.0,
                            top: tb + 6.0,
                            right: ox + ew - 60.0,
                            bottom: tb + 34.0,
                        };
                        let drag_hov = app.ui.hover == HoverTarget::ShelfDragAll;
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: drag_r, radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL },
                            if drag_hov { &b_accent } else { &b_accent_soft },
                        );
                        draw_text(
                            &rt,
                            &d2d.font_small_center,
                            &shelf_transfer_label(&app.ui),
                            drag_r,
                            if drag_hov { &b_white } else { &b_accent },
                        );
                        let clear_r = D2D_RECT_F {
                            left: ox + ew - 54.0,
                            top: tb + 6.0,
                            right: ox + ew - 10.0,
                            bottom: tb + 34.0,
                        };
                        if app.ui.hover == HoverTarget::ShelfClearAll {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT { rect: clear_r, radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL },
                                &b_hover,
                            );
                        }
                        draw_text(&rt, &d2d.font_small_center, app.ui.shelf_remove_label(), clear_r, &b_c_ink3);
                    }
                } else if app.ui.is_files_view() {
                    draw_search_field(ox + 12.0, tb + 5.0, ox + ew - 72.0, tb + 35.0);
                    let act_r = D2D_RECT_F {
                        left: ox + ew - 66.0,
                        top: tb + 6.0,
                        right: ox + ew - 10.0,
                        bottom: tb + 34.0,
                    };
                    let running = app.ui.file_search_status.running;
                    let hov = if running {
                        app.ui.hover == HoverTarget::FilesRebuildBtn
                    } else {
                        app.ui.hover == HoverTarget::FilesEnableBtn
                    };
                    if !running || hov {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: act_r,
                                radiusX: UiRadius::CONTROL,
                                radiusY: UiRadius::CONTROL,
                            },
                            if !running {
                                if hov { &b_accent } else { &b_accent_soft }
                            } else {
                                &b_hover
                            },
                        );
                    }
                    draw_text(
                        &rt,
                        &d2d.font_small_center,
                        if running { "重建" } else { "开启" },
                        act_r,
                        if !running {
                            if hov { &b_white } else { &b_accent }
                        } else {
                            &b_c_ink2
                        },
                    );
                } else if searching {
                    draw_search_field(ox + 12.0, tb + 5.0, ox + ew - 12.0, tb + 35.0);
                } else {
                    // Clipboard view toolbar: Search + contextual Pause / Batch / Clear / Sort
                    draw_search_field(ox + 12.0, tb + 5.0, ox + ew - 176.0, tb + 35.0);
                    if app.ui.hover == HoverTarget::HeaderPause || paused {
                        draw_icon_hover_pill(
                            &rt,
                            ox + ew - 168.0,
                            tb + 6.0,
                            28.0,
                            if paused { &b_accent_soft } else { &b_btn_hov },
                        );
                    }
                    draw_pause_or_play(
                        &rt,
                        ox + ew - 162.0,
                        tb + 12.0,
                        paused,
                        if paused { &b_warn } else { &b_c_ink2 },
                        stroke,
                    );
                    if app.ui.hover == HoverTarget::HeaderBatch || app.ui.batch_mode {
                        draw_icon_hover_pill(
                            &rt,
                            ox + ew - 136.0,
                            tb + 6.0,
                            28.0,
                            if app.ui.batch_mode { &b_accent_soft } else { &b_btn_hov },
                        );
                    }
                    draw_batch(
                        &rt,
                        ox + ew - 130.0,
                        tb + 12.0,
                        if app.ui.batch_mode { &b_accent } else { &b_c_ink2 },
                        stroke,
                    );
                    if app.ui.hover == HoverTarget::HeaderClear {
                        draw_icon_hover_pill(&rt, ox + ew - 104.0, tb + 6.0, 28.0, &b_btn_hov);
                    }
                    draw_trash(
                        &rt,
                        ox + ew - 98.0,
                        tb + 12.0,
                        if app.ui.hover == HoverTarget::HeaderClear {
                            &b_danger
                        } else {
                            &b_c_ink2
                        },
                        stroke,
                    );
                    let sort_r = D2D_RECT_F {
                        left: ox + ew - 72.0,
                        top: tb + 6.0,
                        right: ox + ew - 10.0,
                        bottom: tb + 34.0,
                    };
                    if app.ui.hover == HoverTarget::SortBtn {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: sort_r, radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL },
                            &b_hover,
                        );
                    }
                    draw_text(&rt, &d2d.font_small_center, app.ui.sort_label(), sort_r, &b_c_ink2);
                }
            }

            // 4. Filter / Sub-Bar (Vertical Row 3 for Clipboard & Notifications; Horizontal Row 2 for all views)
            let filter_top = oy + app.ui.filter_top_y(paused, fs);
            if searching {
                unified::draw(app.search_page.as_ref().unwrap(), &app.ui, &rt, d2d,
                    ox, filter_top, oy + app.ui.list_top_y(paused, fs),
                    oy + eh - IslandUiModel::FOOTER_HEIGHT, ew,
                    &b_c_ink1, &b_c_ink2, &b_accent, &b_sel, &b_hover);
            } else if !app.ui.is_calendar_view() && horiz {
                if app.ui.is_notifications_view() {
                    let unread_lbl = if app.ui.unread_notifications > 0 {
                        format!("未读 ({})", app.ui.unread_notifications)
                    } else {
                        "未读".to_string()
                    };
                    for (idx, (lbl, l, r)) in [
                        ("全部", 14.0f32, 74.0f32),
                        (unread_lbl.as_str(), 80.0, 158.0),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let active = (idx == 0 && app.ui.notif_filter == NotifFilter::All)
                            || (idx == 1 && app.ui.notif_filter == NotifFilter::Unread);
                        let hovered = app.ui.hover == HoverTarget::NotifFilter(idx);
                        let rect = D2D_RECT_F {
                            left: ox + l,
                            top: filter_top + 4.0,
                            right: ox + r,
                            bottom: filter_top + 30.0,
                        };
                        if active || hovered {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT { rect, radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL },
                                if active { &b_sel } else { &b_hover },
                            );
                        }
                        draw_text(&rt, &d2d.font_small_center, lbl, rect, if active { &b_c_ink1 } else { &b_c_ink2 });
                    }
                    let mark_r = D2D_RECT_F {
                        left: ox + ew - 134.0,
                        top: filter_top + 4.0,
                        right: ox + ew - 64.0,
                        bottom: filter_top + 30.0,
                    };
                    if app.ui.hover == HoverTarget::NotifMarkAllRead {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: mark_r, radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL },
                            &b_hover,
                        );
                    }
                    draw_text(
                        &rt,
                        &d2d.font_small_center,
                        "全部已读",
                        mark_r,
                        if app.ui.unread_notifications > 0 { &b_accent } else { &b_c_ink3 },
                    );
                    let clear_r = D2D_RECT_F {
                        left: ox + ew - 58.0,
                        top: filter_top + 4.0,
                        right: ox + ew - 12.0,
                        bottom: filter_top + 30.0,
                    };
                    if app.ui.hover == HoverTarget::NotifClearAll {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: clear_r, radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL },
                            &b_hover,
                        );
                    }
                    draw_text(&rt, &d2d.font_small_center, "清空", clear_r, &b_c_ink3);
                } else if app.ui.is_shelf_view() {
                    let has_files = !app.ui.shelf_items.is_empty();
                    let shelf_hint = if has_files {
                        "Ctrl / Shift 多选 · 点击复制，拖出发送"
                    } else if !app.ui.search_query.is_empty() {
                        "没有匹配的文件"
                    } else {
                        "暂无暂存文件"
                    };
                    draw_text(
                        &rt,
                        &d2d.font_small,
                        shelf_hint,
                        D2D_RECT_F {
                            left: ox + 16.0,
                            top: filter_top + 9.0,
                            right: ox + ew - if has_files { 180.0 } else { 16.0 },
                            bottom: filter_top + 28.0,
                        },
                        &b_c_ink3,
                    );
                    if has_files {
                        let drag_r = D2D_RECT_F {
                            left: ox + ew - 170.0,
                            top: filter_top + 4.0,
                            right: ox + ew - 64.0,
                            bottom: filter_top + 30.0,
                        };
                        let drag_hov = app.ui.hover == HoverTarget::ShelfDragAll;
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: drag_r, radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL },
                            if drag_hov { &b_accent } else { &b_accent_soft },
                        );
                        draw_text(
                            &rt,
                            &d2d.font_small_center,
                            &shelf_transfer_label(&app.ui),
                            drag_r,
                            if drag_hov { &b_white } else { &b_accent },
                        );
                        let clear_r = D2D_RECT_F {
                            left: ox + ew - 58.0,
                            top: filter_top + 4.0,
                            right: ox + ew - 12.0,
                            bottom: filter_top + 30.0,
                        };
                        if app.ui.hover == HoverTarget::ShelfClearAll {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT { rect: clear_r, radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL },
                                &b_hover,
                            );
                        }
                        draw_text(&rt, &d2d.font_small_center, app.ui.shelf_remove_label(), clear_r, &b_c_ink3);
                    }
                } else if app.ui.is_files_view() {
                    let st = &app.ui.file_search_status;
                    let status_line = if st.running {
                        let vols = if st.volumes.is_empty() {
                            "NTFS".to_string()
                        } else {
                            st.volumes
                                .iter()
                                .map(|c| format!("{c}:"))
                                .collect::<Vec<_>>()
                                .join(" ")
                        };
                        if st.indexing {
                            format!("正在索引 {vols} · 已收录 {} 个文件…", st.indexed_files)
                        } else {
                            format!(
                                "已索引 {} 个文件 · 卷 {vols} · 约 {:.1} MB",
                                st.indexed_files,
                                st.approx_mem_kb as f64 / 1024.0
                            )
                        }
                    } else {
                        "内置 NTFS 极速索引服务未运行 · 点击右侧开启（仅需授权一次）".to_string()
                    };
                    draw_text(
                        &rt,
                        &d2d.font_small,
                        &status_line,
                        D2D_RECT_F {
                            left: ox + 16.0,
                            top: filter_top + 9.0,
                            right: ox + ew - 102.0,
                            bottom: filter_top + 28.0,
                        },
                        &b_c_ink3,
                    );
                    let act_r = D2D_RECT_F {
                        left: ox + ew - 94.0,
                        top: filter_top + 4.0,
                        right: ox + ew - 12.0,
                        bottom: filter_top + 30.0,
                    };
                    let hov = if st.running {
                        app.ui.hover == HoverTarget::FilesRebuildBtn
                    } else {
                        app.ui.hover == HoverTarget::FilesEnableBtn
                    };
                    if !st.running || hov {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: act_r,
                                radiusX: UiRadius::CONTROL,
                                radiusY: UiRadius::CONTROL,
                            },
                            if !st.running {
                                if hov { &b_accent } else { &b_accent_soft }
                            } else {
                                &b_hover
                            },
                        );
                    }
                    draw_text(
                        &rt,
                        &d2d.font_small_center,
                        if st.running { "重建索引" } else { "开启服务" },
                        act_r,
                        if !st.running {
                            if hov { &b_white } else { &b_accent }
                        } else {
                            &b_c_ink2
                        },
                    );
                } else {
                    // Horizontal Clipboard Sub-Bar: 6 filter pills + Pause / Batch / Sort
                    let tab_w = 60.0;
                    for (idx, tab) in FilterTab::ALL.iter().enumerate() {
                        let tx = ox + 14.0 + idx as f32 * tab_w;
                        let is_active = *tab == app.ui.active_filter;
                        let is_hovered = app.ui.hover == HoverTarget::FilterTab(idx);
                        let rect = D2D_RECT_F {
                            left: tx + 2.0,
                            top: filter_top + 4.0,
                            right: tx + tab_w - 2.0,
                            bottom: filter_top + 30.0,
                        };
                        if is_active || is_hovered {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT { rect, radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL },
                                if is_active { &b_sel } else { &b_hover },
                            );
                        }
                        draw_text(&rt, &d2d.font_small_center, tab.label(), rect, if is_active { &b_c_ink1 } else { &b_c_ink2 });
                    }
                    if app.ui.hover == HoverTarget::HeaderPause || paused {
                        draw_icon_hover_pill(
                            &rt,
                            ox + ew - 172.0,
                            filter_top + 3.0,
                            28.0,
                            if paused { &b_accent_soft } else { &b_btn_hov },
                        );
                    }
                    draw_pause_or_play(
                        &rt,
                        ox + ew - 166.0,
                        filter_top + 9.0,
                        paused,
                        if paused { &b_warn } else { &b_c_ink2 },
                        stroke,
                    );
                    if app.ui.hover == HoverTarget::HeaderBatch || app.ui.batch_mode {
                        draw_icon_hover_pill(
                            &rt,
                            ox + ew - 140.0,
                            filter_top + 3.0,
                            28.0,
                            if app.ui.batch_mode { &b_accent_soft } else { &b_btn_hov },
                        );
                    }
                    draw_batch(
                        &rt,
                        ox + ew - 134.0,
                        filter_top + 9.0,
                        if app.ui.batch_mode { &b_accent } else { &b_c_ink2 },
                        stroke,
                    );
                    if app.ui.hover == HoverTarget::HeaderClear {
                        draw_icon_hover_pill(&rt, ox + ew - 108.0, filter_top + 3.0, 28.0, &b_btn_hov);
                    }
                    draw_trash(
                        &rt,
                        ox + ew - 102.0,
                        filter_top + 9.0,
                        if app.ui.hover == HoverTarget::HeaderClear {
                            &b_danger
                        } else {
                            &b_c_ink2
                        },
                        stroke,
                    );
                    let sort_r = D2D_RECT_F {
                        left: ox + ew - 74.0,
                        top: filter_top + 4.0,
                        right: ox + ew - 12.0,
                        bottom: filter_top + 30.0,
                    };
                    if app.ui.hover == HoverTarget::SortBtn {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT { rect: sort_r, radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL },
                            &b_hover,
                        );
                    }
                    draw_text(&rt, &d2d.font_small_center, app.ui.sort_label(), sort_r, &b_c_ink2);
                }
            } else if !app.ui.is_calendar_view() && !app.ui.is_shelf_view() && !app.ui.is_files_view() {
                if app.ui.is_notifications_view() {
                    let unread_lbl = if app.ui.unread_notifications > 0 {
                        format!("未读 ({})", app.ui.unread_notifications)
                    } else {
                        "未读".to_string()
                    };
                    for (idx, (lbl, l, r)) in [
                        ("全部", 12.0f32, 74.0f32),
                        (unread_lbl.as_str(), 80.0, 158.0),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let active = (idx == 0 && app.ui.notif_filter == NotifFilter::All)
                            || (idx == 1 && app.ui.notif_filter == NotifFilter::Unread);
                        let hovered = app.ui.hover == HoverTarget::NotifFilter(idx);
                        let rect = D2D_RECT_F {
                            left: ox + l,
                            top: filter_top + 4.0,
                            right: ox + r,
                            bottom: filter_top + 30.0,
                        };
                        if active || hovered {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT { rect, radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL },
                                if active { &b_sel } else { &b_hover },
                            );
                        }
                        draw_text(&rt, &d2d.font_small_center, lbl, rect, if active { &b_c_ink1 } else { &b_c_ink2 });
                    }
                } else {
                    // Full-width spacious 6 filter pills for Vertical Clipboard view
                    let usable_w = ew - 24.0;
                    let tab_w = usable_w / FilterTab::ALL.len() as f32;
                    for (idx, tab) in FilterTab::ALL.iter().enumerate() {
                        let tx = ox + 12.0 + idx as f32 * tab_w;
                        let is_active = *tab == app.ui.active_filter;
                        let is_hovered = app.ui.hover == HoverTarget::FilterTab(idx);
                        let rect = D2D_RECT_F {
                            left: tx + 1.5,
                            top: filter_top + 4.0,
                            right: tx + tab_w - 1.5,
                            bottom: filter_top + 30.0,
                        };
                        if is_active || is_hovered {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT { rect, radiusX: UiRadius::CONTROL, radiusY: UiRadius::CONTROL },
                                if is_active { &b_sel } else { &b_hover },
                            );
                        }
                        draw_text(&rt, &d2d.font_small_center, tab.label(), rect, if is_active { &b_c_ink1 } else { &b_c_ink2 });
                    }
                }
            }

            // 4. Content: Top File Drop Shelf OR Notifications Center OR Calendar Timeline OR Clipboard
            let list_top = oy + app.ui.list_top_y(paused, fs);
            let list_bot = oy + eh - IslandUiModel::FOOTER_HEIGHT;
            let visible = app.ui.visible_rows_with_state(paused, fs);
            let max_vis_scroll = app.ui.active_max_scroll_offset() as f32;
            let vis_scroll = if app.ui.anim.scroll_visual_initialized {
                app.ui.anim.scroll_visual.clamp(0.0, max_vis_scroll)
            } else {
                (app.ui.active_scroll_offset() as f32).clamp(0.0, max_vis_scroll)
            };
            let list_clip = D2D_RECT_F {
                left: if horiz && app.ui.is_calendar_view() {
                    ox + IslandUiModel::CAL_HORIZ_SIDEBAR_W + 2.0
                } else {
                    ox
                },
                top: list_top,
                right: ox + ew,
                bottom: list_bot,
            };
            rt.PushAxisAlignedClip(&list_clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

            if searching {
                // Search results share the category strip and are painted above.
            } else if app.ui.is_shelf_view() {
                if app.ui.shelf_items.is_empty() {
                    let center_x = ox + ew * 0.5;
                    let center_y = (list_top + list_bot) * 0.5;
                    let avail_h = (list_bot - list_top).max(80.0);
                    let zone_w =
                        ((ew - 96.0).clamp(240.0, 560.0)).min((ew - 32.0).max(220.0));
                    let zone_h = (avail_h - 16.0).clamp(92.0, 176.0);
                    let compact = zone_h < 150.0;
                    let icon_size = if compact { 40.0 } else { 48.0 };
                    let title_h = if compact { 21.0 } else { 24.0 };
                    let show_desc = zone_h >= 128.0;
                    let desc_h = if show_desc {
                        if compact { 34.0 } else { 38.0 }
                    } else {
                        0.0
                    };
                    let gap_icon_title = if compact { 8.0 } else { 12.0 };
                    let gap_title_desc = if show_desc {
                        if compact { 2.0 } else { 4.0 }
                    } else {
                        0.0
                    };
                    let content_h =
                        icon_size + gap_icon_title + title_h + gap_title_desc + desc_h;
                    let zone_top = center_y - zone_h * 0.5;
                    let zone_rect = D2D_RECT_F {
                        left: center_x - zone_w * 0.5,
                        top: zone_top,
                        right: center_x + zone_w * 0.5,
                        bottom: zone_top + zone_h,
                    };
                    let zone_rr = D2D1_ROUNDED_RECT {
                        rect: zone_rect,
                        radiusX: 18.0,
                        radiusY: 18.0,
                    };
                    rt.FillRoundedRectangle(&zone_rr, &b_card_bg);
                    rt.DrawRoundedRectangle(
                        &zone_rr,
                        &b_card_border,
                        1.0,
                        d2d.dash_stroke.as_ref(),
                    );

                    let content_top = zone_top + ((zone_h - content_h) * 0.5).max(6.0);
                    let icon_left = center_x - icon_size * 0.5;
                    let icon_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: icon_left,
                            top: content_top,
                            right: icon_left + icon_size,
                            bottom: content_top + icon_size,
                        },
                        radiusX: icon_size * 0.34,
                        radiusY: icon_size * 0.34,
                    };
                    rt.FillRoundedRectangle(&icon_rr, &b_accent_soft);
                    draw_inbox(
                        &rt,
                        center_x - 8.0,
                        content_top + icon_size * 0.5 - 8.0,
                        false,
                        &b_accent,
                        stroke,
                    );

                    let title_top = content_top + icon_size + gap_icon_title;
                    let text_pad = if compact { 18.0 } else { 28.0 };
                    let text_left = zone_rect.left + text_pad;
                    let text_right = zone_rect.right - text_pad;
                    let (empty_title, empty_desc) = if !app.engine.config().shelf.enabled {
                        (
                            "顶部文件中转站已关闭",
                            "可在「设置 → 桌面整理」中开启",
                        )
                    } else if !app.ui.search_query.is_empty() {
                        (
                            "没有找到匹配的文件",
                            "按 Esc 清空搜索，或调整关键词后重试",
                        )
                    } else {
                        (
                            "把文件拖到屏幕顶部即可暂存",
                            "仅保存轻量路径引用，支持单项或批量拖出\n可发送到微信、飞书、浏览器或文件夹",
                        )
                    };
                    draw_text(
                        &rt,
                        &d2d.font_empty_title,
                        empty_title,
                        D2D_RECT_F {
                            left: text_left,
                            top: title_top,
                            right: text_right,
                            bottom: title_top + title_h,
                        },
                        &b_c_ink1,
                    );
                    if show_desc {
                        let desc_top = title_top + title_h + gap_title_desc;
                        draw_text(
                            &rt,
                            &d2d.font_empty_desc,
                            empty_desc,
                            D2D_RECT_F {
                                left: text_left,
                                top: desc_top,
                                right: text_right,
                                bottom: desc_top + desc_h,
                            },
                            &b_c_ink3,
                        );
                    }
                } else if horiz {
                    let card_top = list_top + 10.0;
                    let card_bot = list_bot - 12.0;
                    let cw = IslandUiModel::HORIZ_CARD_WIDTH;
                    let stride = cw + IslandUiModel::HORIZ_CARD_GAP;

                    let gliding_sel_rr = app.ui.selected_card_target_x().map(|tx| {
                        let sx = ox
                            + if app.ui.anim.sel_x_initialized {
                                app.ui.anim.sel_x
                            } else {
                                tx
                            };
                        D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: sx,
                                top: card_top,
                                right: sx + cw,
                                bottom: card_bot,
                            },
                            radiusX: UiRadius::CARD,
                            radiusY: UiRadius::CARD,
                        }
                    });
                    if let Some(ref sel_rr) = gliding_sel_rr {
                        rt.FillRoundedRectangle(sel_rr, &b_sel);
                    }

                    let vis_start = (vis_scroll.floor() as usize).min(app.ui.shelf_items.len());
                    for (col_idx, item) in app
                        .ui
                        .shelf_items
                        .iter()
                        .skip(vis_start)
                        .take(visible + 2)
                        .enumerate()
                    {
                        let s_idx = vis_start + col_idx;
                        let shift = app.ui.refill_slot_shift(s_idx);
                        let cx = ox
                            + IslandUiModel::HORIZ_CARD_PAD_X
                            + (s_idx as f32 - vis_scroll + shift) * stride;
                        let is_sel = s_idx == app.ui.shelf_selected_index;
                        let is_hov = matches!(
                            app.ui.hover,
                            HoverTarget::ShelfRow(i) | HoverTarget::ShelfRemove(i) if i == s_idx
                        );
                        let card_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: cx,
                                top: card_top,
                                right: cx + cw,
                                bottom: card_bot,
                            },
                            radiusX: UiRadius::CARD,
                            radiusY: UiRadius::CARD,
                        };
                        if app.ui.shelf_marked.contains(&item.path) {
                            rt.FillRoundedRectangle(&card_rr, &b_accent_soft);
                            rt.DrawRoundedRectangle(&card_rr, &b_accent, 1.4, None);
                        } else if !is_sel {
                            rt.FillRoundedRectangle(
                                &card_rr,
                                if is_hov { &b_hover } else { &b_card_bg },
                            );
                        }

                        // Top row: native Shell icon or 48x48 image thumbnail + size tag
                        if let Some(bmp) = ensure_shelf_icon(&mut app.shelf_icons, &rt, app.hwnd, &item.path) {
                            let dest = D2D_RECT_F {
                                left: cx + 10.0,
                                top: card_top + 9.0,
                                right: cx + 34.0,
                                bottom: card_top + 33.0,
                            };
                            rt.DrawBitmap(bmp, Some(&dest), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                        } else if item.is_dir {
                            draw_folder(&rt, cx + 12.0, card_top + 12.0, &b_accent, stroke);
                        } else {
                            icons::draw_kubai_icon(
                                &rt,
                                crate::kubai_icons::KubaiIcon::FileText,
                                cx + 12.0,
                                card_top + 12.0,
                                16.0,
                                &b_accent,
                                stroke,
                                false,
                            );
                        }
                        let meta_tag = if !item.exists {
                            "已移动".to_string()
                        } else if item.is_dir {
                            "文件夹".to_string()
                        } else {
                            format_bytes(item.size_bytes as usize)
                        };
                        let _ = d2d.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                        draw_text(
                            &rt,
                            &d2d.font_small,
                            &meta_tag,
                            D2D_RECT_F {
                                left: cx + 40.0,
                                top: card_top + 12.0,
                                right: cx + cw - 12.0,
                                bottom: card_top + 29.0,
                            },
                            if item.exists { &b_c_ink3 } else { &b_danger },
                        );
                        let _ = d2d.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);

                        // Filename (wrapped up to 2 lines)
                        draw_text(
                            &rt,
                            &d2d.font_card_wrap,
                            &item.name,
                            D2D_RECT_F {
                                left: cx + 12.0,
                                top: card_top + 38.0,
                                right: cx + cw - 12.0,
                                bottom: card_top + 82.0,
                            },
                            &b_c_ink1,
                        );

                        // Parent directory hint
                        let parent_str = item
                            .path
                            .parent()
                            .map(|p| p.to_string_lossy().to_string())
                            .unwrap_or_default();
                        draw_text(
                            &rt,
                            &d2d.font_small,
                            &parent_str,
                            D2D_RECT_F {
                                left: cx + 12.0,
                                top: card_top + 88.0,
                                right: cx + cw - 12.0,
                                bottom: card_bot - 36.0,
                            },
                            &b_c_ink3,
                        );

                        // Bottom hint + remove button
                        draw_text(
                            &rt,
                            &d2d.font_small,
                            "拖拽直出 · 点击复制",
                            D2D_RECT_F {
                                left: cx + 12.0,
                                top: card_bot - 26.0,
                                right: cx + cw - 36.0,
                                bottom: card_bot - 8.0,
                            },
                            &b_c_ink3,
                        );
                        if is_sel || is_hov {
                            let ax = cx + cw - 30.0;
                            let ay = card_bot - 30.0;
                            let del_hov = app.ui.hover == HoverTarget::ShelfRemove(s_idx);
                            if del_hov {
                                draw_icon_hover_pill(&rt, ax, ay, 24.0, &b_btn_hov);
                            }
                            draw_trash(
                                &rt,
                                ax + 4.0,
                                ay + 4.0,
                                if del_hov { &b_danger } else { &b_c_ink2 },
                                stroke,
                            );
                        }
                        rt.DrawRoundedRectangle(&card_rr, &b_card_border, 0.8, None);
                    }
                    if let Some(ref sel_rr) = gliding_sel_rr {
                        rt.DrawRoundedRectangle(sel_rr, &b_accent, 1.35, None);
                    }
                } else {
                    // Vertical Shelf List Rows with gliding selection pill + delete refill slide
                    if let Some(target_y) = app.ui.selected_row_target_y(paused, fs) {
                        let sy = if app.ui.anim.sel_y_initialized {
                            oy + app.ui.anim.sel_y
                        } else {
                            oy + target_y
                        };
                        let sel_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: ox + 8.0,
                                top: sy + 2.0,
                                right: ox + ew - 10.0,
                                bottom: sy + IslandUiModel::ROW_HEIGHT - 2.0,
                            },
                            radiusX: UiRadius::ITEM,
                            radiusY: UiRadius::ITEM,
                        };
                        rt.FillRoundedRectangle(&sel_rr, &b_sel);
                    }
                    let vis_start = (vis_scroll.floor() as usize).min(app.ui.shelf_items.len());
                    for (row_idx, item) in app
                        .ui
                        .shelf_items
                        .iter()
                        .skip(vis_start)
                        .take(visible + 2)
                        .enumerate()
                    {
                        let s_idx = vis_start + row_idx;
                        let shift = app.ui.refill_slot_shift(s_idx);
                        let ry = list_top
                            + (s_idx as f32 - vis_scroll + shift) * IslandUiModel::ROW_HEIGHT;
                        let is_sel = s_idx == app.ui.shelf_selected_index;
                        let is_hov = matches!(
                            app.ui.hover,
                            HoverTarget::ShelfRow(i) | HoverTarget::ShelfRemove(i) if i == s_idx
                        );
                        let marked = app.ui.shelf_marked.contains(&item.path);
                        if marked || (is_hov && !is_sel) {
                            let rr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: ox + 8.0,
                                    top: ry + 2.0,
                                    right: ox + ew - 10.0,
                                    bottom: ry + IslandUiModel::ROW_HEIGHT - 2.0,
                                },
                                radiusX: UiRadius::ITEM,
                                radiusY: UiRadius::ITEM,
                            };
                            if marked {
                                rt.FillRoundedRectangle(&rr, &b_accent_soft);
                                rt.DrawRoundedRectangle(&rr, &b_accent, 1.4, None);
                            } else {
                                rt.FillRoundedRectangle(&rr, &b_hover);
                            }
                        }

                        if let Some(bmp) = ensure_shelf_icon(&mut app.shelf_icons, &rt, app.hwnd, &item.path) {
                            let dest = D2D_RECT_F {
                                left: ox + 15.0,
                                top: ry + 18.0,
                                right: ox + 41.0,
                                bottom: ry + 44.0,
                            };
                            rt.DrawBitmap(bmp, Some(&dest), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                        } else if item.is_dir {
                            draw_folder(&rt, ox + 20.0, ry + 23.0, &b_accent, stroke);
                        } else {
                            icons::draw_kubai_icon(
                                &rt,
                                crate::kubai_icons::KubaiIcon::FileText,
                                ox + 20.0,
                                ry + 23.0,
                                16.0,
                                &b_accent,
                                stroke,
                                false,
                            );
                        }

                        let text_left = ox + 46.0;
                        let text_right = if is_sel || is_hov {
                            ox + ew - 46.0
                        } else {
                            ox + ew - 18.0
                        };
                        draw_text(
                            &rt,
                            &d2d.font_medium,
                            &item.name,
                            D2D_RECT_F {
                                left: text_left,
                                top: ry + 11.0,
                                right: text_right,
                                bottom: ry + 32.0,
                            },
                            if item.exists { &b_c_ink1 } else { &b_danger },
                        );
                        let sub = if !item.exists {
                            "原文件已移动或删除".to_string()
                        } else {
                            let size_lbl = if item.is_dir {
                                "文件夹".to_string()
                            } else {
                                format_bytes(item.size_bytes as usize)
                            };
                            let parent = item
                                .path
                                .parent()
                                .map(|p| p.to_string_lossy().to_string())
                                .unwrap_or_default();
                            format!("{size_lbl}  ·  {parent}")
                        };
                        draw_text(
                            &rt,
                            &d2d.font_small,
                            &sub,
                            D2D_RECT_F {
                                left: text_left,
                                top: ry + 34.0,
                                right: text_right,
                                bottom: ry + 53.0,
                            },
                            &b_c_ink3,
                        );

                        if is_sel || is_hov {
                            let ax = ox + ew - 38.0;
                            let ay = ry + 19.0;
                            let del_hov = app.ui.hover == HoverTarget::ShelfRemove(s_idx);
                            if del_hov {
                                draw_icon_hover_pill(&rt, ax, ay, 24.0, &b_btn_hov);
                            }
                            draw_trash(
                                &rt,
                                ax + 4.0,
                                ay + 4.0,
                                if del_hov { &b_danger } else { &b_c_ink2 },
                                stroke,
                            );
                        }
                    }
                }
            } else if app.ui.is_files_view() {
                let running = app.ui.file_search_status.running;
                if !running || app.ui.file_search_hits.is_empty() {
                    let layout = file_search_empty_card_layout(ox, ew, list_top, list_bot, !running);
                    let center_x = ox + ew * 0.5;
                    let zone_rect = D2D_RECT_F {
                        left: layout.zone_left,
                        top: layout.zone_top,
                        right: layout.zone_left + layout.zone_w,
                        bottom: layout.zone_top + layout.zone_h,
                    };
                    let zone_rr = D2D1_ROUNDED_RECT {
                        rect: zone_rect,
                        radiusX: 18.0,
                        radiusY: 18.0,
                    };
                    rt.FillRoundedRectangle(&zone_rr, &b_card_bg);
                    rt.DrawRoundedRectangle(
                        &zone_rr,
                        &b_card_border,
                        1.0,
                        d2d.dash_stroke.as_ref(),
                    );

                    let icon_left = center_x - layout.icon_size * 0.5;
                    let icon_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: icon_left,
                            top: layout.content_top,
                            right: icon_left + layout.icon_size,
                            bottom: layout.content_top + layout.icon_size,
                        },
                        radiusX: layout.icon_size * 0.34,
                        radiusY: layout.icon_size * 0.34,
                    };
                    rt.FillRoundedRectangle(&icon_rr, &b_accent_soft);
                    draw_search(
                        &rt,
                        center_x - 8.0,
                        layout.content_top + layout.icon_size * 0.5 - 8.0,
                        &b_accent,
                        stroke,
                    );

                    let (empty_title, empty_desc) = if !running {
                        (
                            "内置 NTFS 全盘极速文件搜索",
                            "直接读取 NTFS 主文件表 · 毫秒级全盘搜索\n后台零轮询 · 结果可直接拖出到微信 / 浏览器",
                        )
                    } else if app.ui.search_query.trim().is_empty() {
                        (
                            "输入关键词即可全盘秒搜",
                            "支持多词、后缀与盘符过滤\n示例：季度报告 .pdf · ext:rs · d: 截图",
                        )
                    } else {
                        (
                            "没有找到匹配的文件",
                            "可尝试多词空格、.后缀 或盘符如 d:\n按 Esc 清空搜索后重新输入关键词",
                        )
                    };
                    let text_pad = if layout.icon_size < 44.0 { 18.0 } else { 28.0 };
                    let title_top = layout.content_top + layout.icon_size + layout.gap_icon_title;
                    draw_text(
                        &rt,
                        &d2d.font_empty_title,
                        empty_title,
                        D2D_RECT_F {
                            left: layout.zone_left + text_pad,
                            top: title_top,
                            right: layout.zone_left + layout.zone_w - text_pad,
                            bottom: title_top + layout.title_h,
                        },
                        &b_c_ink1,
                    );
                    if layout.show_desc {
                        let desc_top = title_top + layout.title_h + layout.gap_title_desc;
                        draw_text(
                            &rt,
                            &d2d.font_empty_desc,
                            empty_desc,
                            D2D_RECT_F {
                                left: layout.zone_left + text_pad,
                                top: desc_top,
                                right: layout.zone_left + layout.zone_w - text_pad,
                                bottom: desc_top + layout.desc_h,
                            },
                            &b_c_ink3,
                        );
                    }
                    if let Some(btn_r) = layout.cta_rect {
                        let btn_hov = app.ui.hover == HoverTarget::FilesEnableBtn;
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: btn_r,
                                radiusX: UiRadius::CONTROL,
                                radiusY: UiRadius::CONTROL,
                            },
                            if btn_hov { &b_accent } else { &b_accent_soft },
                        );
                        draw_text(
                            &rt,
                            &d2d.font_small_center,
                            "开启全盘极速搜索（需授权一次）",
                            btn_r,
                            if btn_hov { &b_white } else { &b_accent },
                        );
                    }
                } else if horiz {
                    let card_top = list_top + 10.0;
                    let card_bot = list_bot - 12.0;
                    let cw = IslandUiModel::HORIZ_CARD_WIDTH;
                    let stride = cw + IslandUiModel::HORIZ_CARD_GAP;

                    let gliding_sel_rr = app.ui.selected_card_target_x().map(|tx| {
                        let sx = ox
                            + if app.ui.anim.sel_x_initialized {
                                app.ui.anim.sel_x
                            } else {
                                tx
                            };
                        D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: sx,
                                top: card_top,
                                right: sx + cw,
                                bottom: card_bot,
                            },
                            radiusX: UiRadius::CARD,
                            radiusY: UiRadius::CARD,
                        }
                    });
                    if let Some(ref sel_rr) = gliding_sel_rr {
                        rt.FillRoundedRectangle(sel_rr, &b_sel);
                    }

                    let vis_start =
                        (vis_scroll.floor() as usize).min(app.ui.file_search_hits.len());
                    for (col_idx, hit) in app
                        .ui
                        .file_search_hits
                        .iter()
                        .skip(vis_start)
                        .take(visible + 2)
                        .enumerate()
                    {
                        let f_idx = vis_start + col_idx;
                        let cx = ox
                            + IslandUiModel::HORIZ_CARD_PAD_X
                            + (f_idx as f32 - vis_scroll) * stride;
                        let is_sel = f_idx == app.ui.file_search_selected_index;
                        let is_hov = app.ui.hover == HoverTarget::FilesRow(f_idx);
                        let card_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: cx,
                                top: card_top,
                                right: cx + cw,
                                bottom: card_bot,
                            },
                            radiusX: UiRadius::CARD,
                            radiusY: UiRadius::CARD,
                        };
                        if !is_sel {
                            rt.FillRoundedRectangle(
                                &card_rr,
                                if is_hov { &b_hover } else { &b_card_bg },
                            );
                        }

                        let hit_path = PathBuf::from(&hit.path);
                        if let Some(bmp) =
                            ensure_shelf_icon(&mut app.shelf_icons, &rt, app.hwnd, &hit_path)
                        {
                            let dest = D2D_RECT_F {
                                left: cx + 10.0,
                                top: card_top + 9.0,
                                right: cx + 34.0,
                                bottom: card_top + 33.0,
                            };
                            rt.DrawBitmap(
                                bmp,
                                Some(&dest),
                                1.0,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                None,
                            );
                        } else if hit.is_dir {
                            draw_folder(&rt, cx + 12.0, card_top + 12.0, &b_accent, stroke);
                        } else {
                            icons::draw_kubai_icon(
                                &rt,
                                KubaiIcon::FileText,
                                cx + 12.0,
                                card_top + 12.0,
                                16.0,
                                &b_accent,
                                stroke,
                                false,
                            );
                        }
                        let badge = format!("{}:", hit.drive);
                        let _ = d2d.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                        draw_text(
                            &rt,
                            &d2d.font_small,
                            &badge,
                            D2D_RECT_F {
                                left: cx + cw - 42.0,
                                top: card_top + 12.0,
                                right: cx + cw - 10.0,
                                bottom: card_top + 30.0,
                            },
                            &b_c_ink3,
                        );
                        let _ = d2d.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);

                        draw_text_highlighted(
                            &rt,
                            &dwrite_factory,
                            &d2d.font_medium,
                            &hit.name,
                            &app.ui.search_query,
                            D2D_RECT_F {
                                left: cx + 10.0,
                                top: card_top + 42.0,
                                right: cx + cw - 10.0,
                                bottom: card_top + 66.0,
                            },
                            &b_c_ink1,
                            &b_accent,
                        );
                        draw_text(
                            &rt,
                            &d2d.font_small,
                            &hit.parent_dir,
                            D2D_RECT_F {
                                left: cx + 10.0,
                                top: card_top + 70.0,
                                right: cx + cw - 10.0,
                                bottom: card_bot - 10.0,
                            },
                            &b_c_ink3,
                        );
                        if !is_sel {
                            rt.DrawRoundedRectangle(&card_rr, &b_card_border, 0.8, None);
                        }
                    }
                } else {
                    let gliding_sel_rr = app.ui.selected_row_target_y(paused, fs).map(|ty| {
                        let sy = oy
                            + if app.ui.anim.sel_y_initialized {
                                app.ui.anim.sel_y
                            } else {
                                ty
                            };
                        D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: ox + 8.0,
                                top: sy + 2.0,
                                right: ox + ew - 8.0,
                                bottom: sy + IslandUiModel::ROW_HEIGHT - 2.0,
                            },
                            radiusX: UiRadius::CARD,
                            radiusY: UiRadius::CARD,
                        }
                    });
                    if let Some(ref sel_rr) = gliding_sel_rr {
                        rt.FillRoundedRectangle(sel_rr, &b_sel);
                    }

                    let vis_start =
                        (vis_scroll.floor() as usize).min(app.ui.file_search_hits.len());
                    for (row_idx, hit) in app
                        .ui
                        .file_search_hits
                        .iter()
                        .skip(vis_start)
                        .take(visible + 2)
                        .enumerate()
                    {
                        let f_idx = vis_start + row_idx;
                        let ry = list_top + (f_idx as f32 - vis_scroll) * IslandUiModel::ROW_HEIGHT;
                        let is_sel = f_idx == app.ui.file_search_selected_index;
                        let is_hov = app.ui.hover == HoverTarget::FilesRow(f_idx);
                        if !is_sel && is_hov {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: D2D_RECT_F {
                                        left: ox + 8.0,
                                        top: ry + 2.0,
                                        right: ox + ew - 8.0,
                                        bottom: ry + IslandUiModel::ROW_HEIGHT - 2.0,
                                    },
                                    radiusX: UiRadius::CARD,
                                    radiusY: UiRadius::CARD,
                                },
                                &b_hover,
                            );
                        }

                        let hit_path = PathBuf::from(&hit.path);
                        if let Some(bmp) =
                            ensure_shelf_icon(&mut app.shelf_icons, &rt, app.hwnd, &hit_path)
                        {
                            let dest = D2D_RECT_F {
                                left: ox + 16.0,
                                top: ry + 13.0,
                                right: ox + 42.0,
                                bottom: ry + 39.0,
                            };
                            rt.DrawBitmap(
                                bmp,
                                Some(&dest),
                                1.0,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                None,
                            );
                        } else if hit.is_dir {
                            draw_folder(&rt, ox + 20.0, ry + 18.0, &b_accent, stroke);
                        } else {
                            icons::draw_kubai_icon(
                                &rt,
                                KubaiIcon::FileText,
                                ox + 20.0,
                                ry + 18.0,
                                16.0,
                                &b_accent,
                                stroke,
                                false,
                            );
                        }

                        draw_text_highlighted(
                            &rt,
                            &dwrite_factory,
                            &d2d.font_medium,
                            &hit.name,
                            &app.ui.search_query,
                            D2D_RECT_F {
                                left: ox + 50.0,
                                top: ry + 8.0,
                                right: ox + ew - 52.0,
                                bottom: ry + 28.0,
                            },
                            &b_c_ink1,
                            &b_accent,
                        );
                        draw_text(
                            &rt,
                            &d2d.font_small,
                            &hit.parent_dir,
                            D2D_RECT_F {
                                left: ox + 50.0,
                                top: ry + 29.0,
                                right: ox + ew - 52.0,
                                bottom: ry + 47.0,
                            },
                            &b_c_ink3,
                        );
                        let badge = if hit.is_dir {
                            format!("{}: 📁", hit.drive)
                        } else {
                            format!("{}:", hit.drive)
                        };
                        let _ = d2d.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                        draw_text(
                            &rt,
                            &d2d.font_small,
                            &badge,
                            D2D_RECT_F {
                                left: ox + ew - 50.0,
                                top: ry + 18.0,
                                right: ox + ew - 16.0,
                                bottom: ry + 36.0,
                            },
                            &b_c_ink3,
                        );
                        let _ = d2d.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                    }
                }
            } else if app.ui.is_notifications_view() {
                if app.ui.notifications.is_empty() {
                    let mid_x = ox + ew * 0.5;
                    let mid_y = (list_top + list_bot) * 0.5;
                    draw_bell(&rt, mid_x - 8.0, mid_y - 28.0, false, &b_c_ink3, stroke);
                    let empty_title = if !app.engine.config().notifications.enabled {
                        "消息通知接入已关闭 · 可在「设置 → 消息通知」中开启"
                    } else if !app.ui.search_query.is_empty() {
                        "未找到匹配通知 · 按 Esc 清空搜索"
                    } else if app.ui.notif_filter == NotifFilter::Unread {
                        "暂无未读通知 · 全部消息都已处理"
                    } else {
                        "暂无 Windows 消息通知 · 收到微信、浏览器或系统通知将自动同步"
                    };
                    draw_text(
                        &rt,
                        &d2d.font_small_center,
                        empty_title,
                        D2D_RECT_F {
                            left: ox + 24.0,
                            top: mid_y - 2.0,
                            right: ox + ew - 24.0,
                            bottom: mid_y + 22.0,
                        },
                        &b_c_ink3,
                    );
                    if app.engine.config().notifications.enabled {
                        let status_line = app.notif_status.summary();
                        draw_text(
                            &rt,
                            &d2d.font_small_center,
                            &status_line,
                            D2D_RECT_F {
                                left: ox + 24.0,
                                top: mid_y + 20.0,
                                right: ox + ew - 24.0,
                                bottom: mid_y + 42.0,
                            },
                            &b_c_ink3,
                        );
                    }
                } else if horiz {
                    let card_top = list_top + 10.0;
                    let card_bot = list_bot - 12.0;
                    let cw = IslandUiModel::HORIZ_CARD_WIDTH;
                    let stride = cw + IslandUiModel::HORIZ_CARD_GAP;

                    let gliding_sel_rr = app.ui.selected_card_target_x().map(|tx| {
                        let sx = ox
                            + if app.ui.anim.sel_x_initialized {
                                app.ui.anim.sel_x
                            } else {
                                tx
                            };
                        D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: sx,
                                top: card_top,
                                right: sx + cw,
                                bottom: card_bot,
                            },
                            radiusX: UiRadius::CARD,
                            radiusY: UiRadius::CARD,
                        }
                    });
                    if let Some(ref sel_rr) = gliding_sel_rr {
                        rt.FillRoundedRectangle(sel_rr, &b_sel);
                    }

                    let vis_start = (vis_scroll.floor() as usize).min(app.ui.notifications.len());
                    for (col_idx, notif) in app
                        .ui
                        .notifications
                        .iter()
                        .skip(vis_start)
                        .take(visible + 2)
                        .enumerate()
                    {
                        let notif_idx = vis_start + col_idx;
                        let shift = app.ui.refill_slot_shift(notif_idx);
                        let cx = ox
                            + IslandUiModel::HORIZ_CARD_PAD_X
                            + (notif_idx as f32 - vis_scroll + shift) * stride;
                        let is_sel = notif_idx == app.ui.notif_selected_index;
                        let is_hov = matches!(
                            app.ui.hover,
                            HoverTarget::NotifRow(i)
                                | HoverTarget::NotifCopyOtp(i)
                                | HoverTarget::NotifDismiss(i)
                                if i == notif_idx
                        );

                        let card_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: cx,
                                top: card_top,
                                right: cx + cw,
                                bottom: card_bot,
                            },
                            radiusX: UiRadius::CARD,
                            radiusY: UiRadius::CARD,
                        };
                        // Subtle stacked under-card layer when repetitive notifications are collapsed
                        if notif.stack_role == NotificationRowRole::CollapsedGroup {
                            let stack_rr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: cx + 7.0,
                                    top: card_bot - 6.0,
                                    right: cx + cw - 7.0,
                                    bottom: card_bot + 4.0,
                                },
                                radiusX: UiRadius::CONTROL,
                                radiusY: UiRadius::CONTROL,
                            };
                            rt.FillRoundedRectangle(&stack_rr, &b_hover);
                            rt.DrawRoundedRectangle(&stack_rr, &b_card_border, 0.7, None);
                        }
                        if !is_sel {
                            rt.FillRoundedRectangle(
                                &card_rr,
                                if is_hov { &b_hover } else { &b_card_bg },
                            );
                        }
                        // Subtle left accent thread rail for expanded child cards
                        if notif.is_group_child() {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: D2D_RECT_F {
                                        left: cx + 3.0,
                                        top: card_top + 12.0,
                                        right: cx + 6.0,
                                        bottom: card_bot - 12.0,
                                    },
                                    radiusX: 1.5,
                                    radiusY: 1.5,
                                },
                                &b_accent_soft,
                            );
                        }

                        // Top meta: unread indicator + app name + stack badge + relative time
                        let mut app_left = cx + 12.0;
                        if !notif.read {
                            rt.FillEllipse(
                                &D2D1_ELLIPSE {
                                    point: D2D_POINT_2F {
                                        x: cx + 16.0,
                                        y: card_top + 18.0,
                                    },
                                    radiusX: 3.2,
                                    radiusY: 3.2,
                                },
                                &b_accent,
                            );
                            app_left = cx + 25.0;
                        }
                        let rel_time = format_relative_time(notif.arrived_at_ms, now_ms);
                        let app_label = match notif.stack_role {
                            NotificationRowRole::CollapsedGroup => {
                                format!("{} ×{} ▸", notif.app_name, notif.repeat_count)
                            }
                            NotificationRowRole::ExpandedGroupHeader => {
                                format!("{} ×{} ▾", notif.app_name, notif.repeat_count)
                            }
                            _ => notif.app_name.clone(),
                        };
                        draw_text(
                            &rt,
                            &d2d.font_small,
                            &app_label,
                            D2D_RECT_F {
                                left: app_left,
                                top: card_top + 10.0,
                                right: cx + cw - 58.0,
                                bottom: card_top + 27.0,
                            },
                            if notif.read && notif.stack_role != NotificationRowRole::ExpandedGroupHeader {
                                &b_c_ink3
                            } else {
                                &b_accent
                            },
                        );
                        let _ = d2d.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                        draw_text(
                            &rt,
                            &d2d.font_small,
                            &rel_time,
                            D2D_RECT_F {
                                left: cx + cw - 60.0,
                                top: card_top + 10.0,
                                right: cx + cw - 12.0,
                                bottom: card_top + 27.0,
                            },
                            &b_c_ink3,
                        );
                        let _ = d2d.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);

                        // Title
                        let headline = if notif.title.is_empty() {
                            notif.app_name.as_str()
                        } else {
                            notif.title.as_str()
                        };
                        draw_text(
                            &rt,
                            &d2d.font_medium,
                            headline,
                            D2D_RECT_F {
                                left: cx + 12.0,
                                top: card_top + 32.0,
                                right: cx + cw - 12.0,
                                bottom: card_top + 54.0,
                            },
                            &b_c_ink1,
                        );

                        // Wrapped body
                        let body_text = if notif.body.is_empty() {
                            match notif.stack_role {
                                NotificationRowRole::CollapsedGroup => "点击展开查看全部聚合消息",
                                NotificationRowRole::ExpandedGroupHeader => "已展开全部聚合消息，点击收起",
                                _ if notif.can_activate_source() && notif.otp_code.is_none() => {
                                    "点击直接唤起应用窗口"
                                }
                                _ => "点击复制通知内容",
                            }
                        } else {
                            notif.body.as_str()
                        };
                        draw_text(
                            &rt,
                            &d2d.font_card_wrap,
                            body_text,
                            D2D_RECT_F {
                                left: cx + 12.0,
                                top: card_top + 56.0,
                                right: cx + cw - 12.0,
                                bottom: card_bot - 38.0,
                            },
                            &b_c_ink2,
                        );

                        // Bottom action bar: OTP copy pill (if detected) + dismiss trash icon
                        if let Some(ref otp) = notif.otp_code {
                            let otp_hov = app.ui.hover == HoverTarget::NotifCopyOtp(notif_idx);
                            let otp_rect = D2D_RECT_F {
                                left: cx + 10.0,
                                top: card_bot - 32.0,
                                right: cx + cw - 38.0,
                                bottom: card_bot - 8.0,
                            };
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: otp_rect,
                                    radiusX: UiRadius::CONTROL,
                                    radiusY: UiRadius::CONTROL,
                                },
                                if otp_hov { &b_accent } else { &b_accent_soft },
                            );
                            draw_text(
                                &rt,
                                &d2d.font_small_center,
                                &format!("复制验证码 {otp}"),
                                otp_rect,
                                if otp_hov { &b_white } else { &b_accent },
                            );
                        } else {
                            let footer_hint = match notif.stack_role {
                                NotificationRowRole::CollapsedGroup => {
                                    format!("点击展开 {} 条", notif.repeat_count)
                                }
                                NotificationRowRole::ExpandedGroupHeader => {
                                    "已展开 · 点击收起".to_string()
                                }
                                _ if notif.can_activate_source() => {
                                    if notif.read {
                                        format!("点击打开 {}", notif.app_name)
                                    } else {
                                        format!("未读 · 点击打开 {}", notif.app_name)
                                    }
                                }
                                _ => {
                                    if notif.read {
                                        "点击复制".to_string()
                                    } else {
                                        "未读 · 点击复制".to_string()
                                    }
                                }
                            };
                            draw_text(
                                &rt,
                                &d2d.font_small,
                                &footer_hint,
                                D2D_RECT_F {
                                    left: cx + 12.0,
                                    top: card_bot - 26.0,
                                    right: cx + cw - 36.0,
                                    bottom: card_bot - 8.0,
                                },
                                if notif.is_group_header() { &b_accent } else { &b_c_ink3 },
                            );
                        }

                        if is_sel || is_hov {
                            let ax = cx + cw - 30.0;
                            let ay = card_bot - 30.0;
                            let del_hov = app.ui.hover == HoverTarget::NotifDismiss(notif_idx);
                            if del_hov {
                                draw_icon_hover_pill(&rt, ax, ay, 24.0, &b_btn_hov);
                            }
                            draw_trash(
                                &rt,
                                ax + 4.0,
                                ay + 4.0,
                                if del_hov { &b_danger } else { &b_c_ink2 },
                                stroke,
                            );
                        }

                        rt.DrawRoundedRectangle(&card_rr, &b_card_border, 0.8, None);
                    }
                    if let Some(ref sel_rr) = gliding_sel_rr {
                        rt.DrawRoundedRectangle(sel_rr, &b_accent, 1.35, None);
                    }

                    // Horizontal scroll indicator
                    let total_n = app.ui.notifications.len();
                    if total_n > visible {
                        let track_w = 140.0;
                        let track_l = ox + (ew - track_w) * 0.5;
                        let track_y = list_bot - 6.0;
                        let max_off = total_n.saturating_sub(visible).max(1) as f32;
                        let frac_w = (visible as f32 / total_n as f32).clamp(0.16, 1.0);
                        let thumb_w = track_w * frac_w;
                        let ratio = (vis_scroll / max_off).clamp(0.0, 1.0);
                        let thumb_l = track_l + (track_w - thumb_w) * ratio;
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: track_l,
                                    top: track_y,
                                    right: track_l + track_w,
                                    bottom: track_y + 3.0,
                                },
                                radiusX: 1.5,
                                radiusY: 1.5,
                            },
                            &b_hair,
                        );
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: thumb_l,
                                    top: track_y,
                                    right: thumb_l + thumb_w,
                                    bottom: track_y + 3.0,
                                },
                                radiusX: 1.5,
                                radiusY: 1.5,
                            },
                            &b_scroll_thumb,
                        );
                    }
                } else {
                    // Vertical Notifications List Rows
                    let vis_start = (vis_scroll.floor() as usize).min(app.ui.notifications.len());
                    for (row_idx, notif) in app
                        .ui
                        .notifications
                        .iter()
                        .skip(vis_start)
                        .take(visible + 2)
                        .enumerate()
                    {
                        let notif_idx = vis_start + row_idx;
                        let shift = app.ui.refill_slot_shift(notif_idx);
                        let ry = list_top
                            + (notif_idx as f32 - vis_scroll + shift) * IslandUiModel::ROW_HEIGHT;
                        let is_sel = notif_idx == app.ui.notif_selected_index;
                        let is_hov = matches!(
                            app.ui.hover,
                            HoverTarget::NotifRow(i)
                                | HoverTarget::NotifCopyOtp(i)
                                | HoverTarget::NotifDismiss(i)
                                if i == notif_idx
                        );

                        let is_child = notif.is_group_child();
                        let is_exp_hdr =
                            notif.stack_role == NotificationRowRole::ExpandedGroupHeader;

                        if is_sel || is_hov || is_exp_hdr {
                            let row_left = if is_child { ox + 22.0 } else { ox + 8.0 };
                            let rr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: row_left,
                                    top: ry + 2.0,
                                    right: ox + ew - 10.0,
                                    bottom: ry + IslandUiModel::ROW_HEIGHT - 2.0,
                                },
                                radiusX: UiRadius::ITEM,
                                radiusY: UiRadius::ITEM,
                            };
                            let fill = if is_sel {
                                &b_sel
                            } else if is_hov {
                                &b_hover
                            } else {
                                &b_card_bg
                            };
                            rt.FillRoundedRectangle(&rr, fill);
                        }

                        if is_child {
                            // Subtle vertical thread connector rail for expanded children
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: D2D_RECT_F {
                                        left: ox + 27.0,
                                        top: ry + 4.0,
                                        right: ox + 29.0,
                                        bottom: ry + IslandUiModel::ROW_HEIGHT - 4.0,
                                    },
                                    radiusX: 1.0,
                                    radiusY: 1.0,
                                },
                                &b_hair,
                            );
                            // Clean status dot (accent if unread, subtle muted if read)
                            rt.FillEllipse(
                                &D2D1_ELLIPSE {
                                    point: D2D_POINT_2F {
                                        x: ox + 41.0,
                                        y: ry + 22.0,
                                    },
                                    radiusX: if notif.read { 2.2 } else { 3.0 },
                                    radiusY: if notif.read { 2.2 } else { 3.0 },
                                },
                                if notif.read { &b_c_ink3 } else { &b_accent },
                            );
                        } else {
                            // Leading bell icon + unread indicator dot
                            draw_bell(
                                &rt,
                                ox + 20.0,
                                ry + 23.0,
                                !notif.read,
                                if notif.read && !is_exp_hdr { &b_c_ink3 } else { &b_accent },
                                stroke,
                            );
                            if !notif.read {
                                rt.FillEllipse(
                                    &D2D1_ELLIPSE {
                                        point: D2D_POINT_2F {
                                            x: ox + 35.0,
                                            y: ry + 24.0,
                                        },
                                        radiusX: 2.8,
                                        radiusY: 2.8,
                                    },
                                    &b_accent,
                                );
                            }
                        }

                        let has_otp = notif.otp_code.is_some();
                        let is_group_hdr = notif.is_group_header();
                        let text_left = if is_child { ox + 52.0 } else { ox + 46.0 };
                        let text_right = if has_otp {
                            ox + ew - 130.0
                        } else if is_sel || is_hov {
                            ox + ew - 46.0
                        } else {
                            ox + ew - 18.0
                        };

                        // Dedicated right-aligned count + chevron pill for grouped rows so long
                        // titles never truncate the ×N ▸ / ×N ▾ affordance.
                        let badge_text = if is_group_hdr {
                            let arrow = if is_exp_hdr { "▾" } else { "▸" };
                            Some(format!("×{} {arrow}", notif.repeat_count))
                        } else {
                            None
                        };
                        let badge_w = badge_text
                            .as_ref()
                            .map(|t| (t.chars().count() as f32 * 7.5 + 14.0).clamp(44.0, 68.0))
                            .unwrap_or(0.0);
                        let title_right = if is_group_hdr {
                            (text_right - badge_w - 8.0).max(text_left + 40.0)
                        } else {
                            text_right
                        };

                        // Row 1: Headline (children prioritize distinct body; headers show app/topic)
                        let base_title = if notif.title.is_empty() {
                            notif.app_name.clone()
                        } else if notif.title == notif.app_name {
                            notif.title.clone()
                        } else {
                            format!("{} · {}", notif.app_name, notif.title)
                        };
                        let title_line = match notif.stack_role {
                            NotificationRowRole::ExpandedGroupChild => {
                                if !notif.body.is_empty() {
                                    notif.body.clone()
                                } else {
                                    base_title.clone()
                                }
                            }
                            _ => base_title.clone(),
                        };
                        draw_text(
                            &rt,
                            &d2d.font_medium,
                            &title_line,
                            D2D_RECT_F {
                                left: text_left,
                                top: ry + 10.0,
                                right: title_right,
                                bottom: ry + 31.0,
                            },
                            &b_c_ink1,
                        );
                        if let Some(ref bt) = badge_text {
                            let pill_rect = D2D_RECT_F {
                                left: text_right - badge_w,
                                top: ry + 11.0,
                                right: text_right,
                                bottom: ry + 30.0,
                            };
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: pill_rect,
                                    radiusX: 9.5,
                                    radiusY: 9.5,
                                },
                                if is_exp_hdr { &b_accent_soft } else { &b_btn_hov },
                            );
                            draw_text(
                                &rt,
                                &d2d.font_small_center,
                                bt,
                                pill_rect,
                                if is_exp_hdr { &b_accent } else { &b_c_ink2 },
                            );
                        }

                        // Row 2: Body preview / expand hint + relative time
                        let rel_time = format_relative_time(notif.arrived_at_ms, now_ms);
                        let act_hint = if notif.can_activate_source() && !has_otp {
                            "点击打开"
                        } else {
                            "点击复制"
                        };
                        let sub_line = match notif.stack_role {
                            NotificationRowRole::CollapsedGroup => {
                                if notif.body.is_empty() {
                                    format!("已聚合 {} 条 · 点击展开   ·   {rel_time}", notif.repeat_count)
                                } else {
                                    format!(
                                        "已聚合 {} 条 · 点击展开 · {}   ·   {rel_time}",
                                        notif.repeat_count, notif.body
                                    )
                                }
                            }
                            NotificationRowRole::ExpandedGroupHeader => {
                                format!("已展开 {} 条 · 点击收起   ·   最新于 {rel_time}", notif.repeat_count)
                            }
                            NotificationRowRole::ExpandedGroupChild => {
                                if !notif.title.is_empty() && !notif.body.is_empty() {
                                    format!("{}   ·   {rel_time}   {act_hint}", notif.title)
                                } else {
                                    format!("{rel_time}   ·   {act_hint}")
                                }
                            }
                            NotificationRowRole::Single => {
                                if notif.body.is_empty() {
                                    format!("{rel_time}   {act_hint}")
                                } else {
                                    format!("{}   ·   {rel_time}", notif.body)
                                }
                            }
                        };
                        draw_text(
                            &rt,
                            &d2d.font_small,
                            &sub_line,
                            D2D_RECT_F {
                                left: text_left,
                                top: ry + 34.0,
                                right: text_right,
                                bottom: ry + 52.0,
                            },
                            if is_exp_hdr { &b_accent } else { &b_c_ink3 },
                        );

                        // Optional 1-click OTP copy pill
                        if let Some(ref otp) = notif.otp_code {
                            let otp_hov = app.ui.hover == HoverTarget::NotifCopyOtp(notif_idx);
                            let otp_rect = D2D_RECT_F {
                                left: ox + ew - 124.0,
                                top: ry + 18.0,
                                right: ox + ew - 46.0,
                                bottom: ry + 44.0,
                            };
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: otp_rect,
                                    radiusX: UiRadius::CONTROL,
                                    radiusY: UiRadius::CONTROL,
                                },
                                if otp_hov { &b_accent } else { &b_accent_soft },
                            );
                            draw_text(
                                &rt,
                                &d2d.font_small_center,
                                &format!("复制 {otp}"),
                                otp_rect,
                                if otp_hov { &b_white } else { &b_accent },
                            );
                        }

                        // Trailing dismiss button on hover / selection
                        if is_sel || is_hov {
                            let ax = ox + ew - 40.0;
                            let ay = ry + 18.0;
                            let del_hov = app.ui.hover == HoverTarget::NotifDismiss(notif_idx);
                            if del_hov {
                                draw_icon_hover_pill(&rt, ax, ay, 26.0, &b_btn_hov);
                            }
                            draw_trash(
                                &rt,
                                ax + 5.0,
                                ay + 5.0,
                                if del_hov { &b_danger } else { &b_c_ink2 },
                                stroke,
                            );
                        }
                    }

                    // Vertical scrollbar thumb
                    let total_n = app.ui.notifications.len();
                    if total_n > visible {
                        let track_t = list_top + 6.0;
                        let track_h = (list_bot - list_top - 12.0).max(20.0);
                        let frac = (visible as f32 / total_n as f32).clamp(0.12, 1.0);
                        let thumb_h = (track_h * frac).max(22.0);
                        let max_off = total_n.saturating_sub(visible).max(1) as f32;
                        let ratio = (vis_scroll / max_off).clamp(0.0, 1.0);
                        let thumb_t = track_t + (track_h - thumb_h) * ratio;
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: ox + ew - 6.0,
                                    top: thumb_t,
                                    right: ox + ew - 2.5,
                                    bottom: thumb_t + thumb_h,
                                },
                                radiusX: 1.75,
                                radiusY: 1.75,
                            },
                            &b_scroll_thumb,
                        );
                    }
                }
            } else if app.ui.items.is_empty() {
                let empty_l = if horiz && app.ui.is_calendar_view() {
                    ox + IslandUiModel::CAL_HORIZ_SIDEBAR_W + 12.0
                } else {
                    ox + 24.0
                };
                let empty_r = ox + ew - 24.0;
                let mid_x = (empty_l + empty_r) * 0.5;
                let mid_y = (list_top + list_bot) * 0.5;
                if app.ui.is_calendar_view() {
                    icons::draw_calendar(&rt, mid_x - 8.0, mid_y - 26.0, false, &b_accent, stroke);
                } else {
                    draw_brand_mark(&rt, mid_x - 8.0, mid_y - 26.0, &b_c_ink3, &b_accent, &b_c_ink3, stroke);
                }
                let empty_msg = if !app.ui.search_query.is_empty() {
                    "未找到匹配记录 · 按 Esc 清空搜索"
                } else if app.ui.is_calendar_view() {
                    if app.ui.cal_selected_hour.is_some() || app.ui.cal_day_part != DayPart::All {
                        "该时段暂无记录 · 点击「全天」或切换日期查看"
                    } else {
                        "当天暂无剪贴板记录 · 点击「+标记」或切换日期"
                    }
                } else {
                    "暂无剪贴板记录 · 复制任意文本或截图自动收入"
                };
                draw_text(
                    &rt,
                    &d2d.font_small_center,
                    empty_msg,
                    D2D_RECT_F {
                        left: empty_l,
                        top: mid_y + 2.0,
                        right: empty_r,
                        bottom: mid_y + 28.0,
                    },
                    &b_c_ink3,
                );
            } else if horiz && !app.ui.is_calendar_view() {
                let card_top = list_top + 10.0;
                let card_bot = list_bot - 12.0;
                let cw = IslandUiModel::HORIZ_CARD_WIDTH;
                let stride = cw + IslandUiModel::HORIZ_CARD_GAP;

                let gliding_sel_rr = if !app.ui.batch_mode {
                    app.ui.selected_card_target_x().map(|tx| {
                        let sx = ox
                            + if app.ui.anim.sel_x_initialized {
                                app.ui.anim.sel_x
                            } else {
                                tx
                            };
                        D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: sx,
                                top: card_top,
                                right: sx + cw,
                                bottom: card_bot,
                            },
                            radiusX: UiRadius::CARD,
                            radiusY: UiRadius::CARD,
                        }
                    })
                } else {
                    None
                };
                if let Some(ref sel_rr) = gliding_sel_rr {
                    rt.FillRoundedRectangle(sel_rr, &b_sel);
                }

                let vis_start = (vis_scroll.floor() as usize).min(app.ui.items.len());
                for (col_idx, item) in app
                    .ui
                    .items
                    .iter()
                    .skip(vis_start)
                    .take(visible + 2)
                    .enumerate()
                {
                    let item_idx = vis_start + col_idx;
                    let shift = app.ui.refill_slot_shift(item_idx);
                    let cx = ox
                        + IslandUiModel::HORIZ_CARD_PAD_X
                        + (item_idx as f32 - vis_scroll + shift) * stride;
                    let is_sel = item_idx == app.ui.selected_index;
                    let is_hov = matches!(
                        app.ui.hover,
                        HoverTarget::Row(i) | HoverTarget::RowAction(i, _) if i == item_idx
                    );
                    let is_checked = app.ui.is_batch_selected(&item.id);
                    let show_actions = (is_sel || is_hov) && !app.ui.batch_mode;

                    let card_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: cx,
                            top: card_top,
                            right: cx + cw,
                            bottom: card_bot,
                        },
                        radiusX: UiRadius::CARD,
                        radiusY: UiRadius::CARD,
                    };
                    if is_checked {
                        rt.FillRoundedRectangle(&card_rr, &b_accent_soft);
                    } else if !is_sel || app.ui.batch_mode {
                        rt.FillRoundedRectangle(
                            &card_rr,
                            if is_hov { &b_hover } else { &b_card_bg },
                        );
                    }

                    let app_name = format_item_source_badge(item);
                    let rel_time = format_relative_time(item.created_at, now_ms);
                    let has_ocr = item.item_type == ItemType::Image
                        && has_ocr_text(&item.metadata_json);

                    // Full-Bleed Horizontal Image Card via GPU ID2D1BitmapBrush (zero offscreen PushLayer!)
                    let mut rendered_full_bleed = false;
                    if item.item_type == ItemType::Image {
                        let engine_ref = &app.engine;
                        if let Some((bmp, bw, bh)) = app.thumb_bitmaps.get_or_load(&rt, &item.id, || {
                            engine_ref.read_thumb_png(&item.id).ok().flatten()
                        }) {
                            let img_rect = D2D_RECT_F {
                                left: cx + 5.0,
                                top: card_top + 5.0,
                                right: cx + cw - 5.0,
                                bottom: card_bot - 5.0,
                            };
                            d2d_kit::fill_rounded_bitmap_cover(
                                &rt,
                                bmp,
                                bw,
                                bh,
                                img_rect,
                                UiRadius::CONTROL,
                                1.0,
                            );

                            // Frosted top-left pill: source app · time
                            let top_pill = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: cx + 10.0,
                                    top: card_top + 10.0,
                                    right: cx + cw - 10.0,
                                    bottom: card_top + 30.0,
                                },
                                radiusX: UiRadius::CONTROL_INNER,
                                radiusY: UiRadius::CONTROL_INNER,
                            };
                            rt.FillRoundedRectangle(&top_pill, &b_scrim_dark);
                            let top_meta = if has_ocr {
                                format!("{app_name} · {rel_time} · OCR")
                            } else {
                                format!("{app_name} · {rel_time}")
                            };
                            draw_text(
                                &rt,
                                &d2d.font_small,
                                &top_meta,
                                D2D_RECT_F {
                                    left: cx + 16.0,
                                    top: card_top + 12.0,
                                    right: cx + cw - 16.0,
                                    bottom: card_top + 29.0,
                                },
                                &b_white,
                            );

                            // Frosted bottom bar: dimensions/size on left + hover action icons on right
                            let bot_pill = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: cx + 10.0,
                                    top: card_bot - 34.0,
                                    right: cx + cw - 10.0,
                                    bottom: card_bot - 8.0,
                                },
                                radiusX: UiRadius::CONTROL_INNER,
                                radiusY: UiRadius::CONTROL_INNER,
                            };
                            rt.FillRoundedRectangle(&bot_pill, &b_scrim_dark);
                            let dim_label = format!(
                                "{}{}",
                                item.preview.trim_start_matches("图片 "),
                                if item.pinned { " · 固" } else if item.favorite { " · 藏" } else { "" }
                            );
                            draw_text(
                                &rt,
                                &d2d.font_small,
                                &dim_label,
                                D2D_RECT_F {
                                    left: cx + 15.0,
                                    top: card_bot - 29.0,
                                    right: if show_actions { cx + cw - 110.0 } else { cx + cw - 15.0 },
                                    bottom: card_bot - 10.0,
                                },
                                &b_white,
                            );

                            if show_actions {
                                let ay = card_bot - 33.0;
                                let actions = [
                                    (cx + cw - 108.0, RowAction::Preview),
                                    (cx + cw - 82.0, RowAction::Pin),
                                    (cx + cw - 56.0, RowAction::Favorite),
                                    (cx + cw - 30.0, RowAction::Delete),
                                ];
                                for (ax, act) in actions {
                                    let btn_hovered = app.ui.hover == HoverTarget::RowAction(item_idx, act);
                                    if btn_hovered {
                                        draw_icon_hover_pill(&rt, ax, ay, 24.0, &b_btn_hov);
                                    }
                                    let ix = ax + 4.0;
                                    let iy = ay + 4.0;
                                    match act {
                                        RowAction::Preview => draw_eye(&rt, ix, iy, &b_white, stroke),
                                        RowAction::Pin => draw_pin(&rt, ix, iy, item.pinned, if item.pinned { &b_accent } else { &b_white }, stroke),
                                        RowAction::Favorite => draw_star(&rt, ix, iy, item.favorite, if item.favorite { &b_warn } else { &b_white }, stroke),
                                        RowAction::Delete => draw_trash(&rt, ix, iy, if btn_hovered { &b_danger } else { &b_white }, stroke),
                                    }
                                }
                            }
                            rendered_full_bleed = true;
                        }
                    }

                    if !rendered_full_bleed {
                        // Card Header: smart color swatch OR bare type icon + source/domain + time
                        let smart_col = if item.item_type == ItemType::Text {
                            parse_color(&item.preview)
                        } else {
                            None
                        };
                        if let Some(col) = smart_col {
                            if let Some(b_sw) = make_brush(&rt, col.rgba_f32()) {
                                let ell = D2D1_ELLIPSE {
                                    point: D2D_POINT_2F { x: cx + 19.0, y: card_top + 18.0 },
                                    radiusX: 7.0,
                                    radiusY: 7.0,
                                };
                                rt.FillEllipse(&ell, &b_sw);
                                rt.DrawEllipse(&ell, &b_card_border, 1.0, None);
                            }
                        } else {
                            let icon_brush = if item.sensitive {
                                &b_danger
                            } else {
                                match item.item_type {
                                    ItemType::Image => &b_ok,
                                    ItemType::Link => &b_accent,
                                    ItemType::File => &b_warn,
                                    ItemType::Rich => &b_c_ink1,
                                    ItemType::Text => &b_c_ink2,
                                }
                            };
                            draw_item_bare_icon(&rt, item, cx + 11.0, card_top + 10.0, icon_brush, stroke);
                        }

                        let link_dom = if item.item_type == ItemType::Link {
                            item.link_url
                                .as_deref()
                                .or(Some(item.preview.as_str()))
                                .and_then(extract_link_domain)
                        } else {
                            None
                        };
                        let hdr_meta = if let Some(dom) = link_dom {
                            format!("{dom} · {rel_time}")
                        } else {
                            format!("{app_name} · {rel_time}")
                        };
                        draw_text(
                            &rt,
                            &d2d.font_small,
                            &hdr_meta,
                            D2D_RECT_F {
                                left: cx + 32.0,
                                top: card_top + 10.5,
                                right: cx + cw - 10.0,
                                bottom: card_top + 28.0,
                            },
                            &b_c_ink3,
                        );

                        // Card Body: smart color preview banner OR wrapped snippet
                        let body_top = card_top + 34.0;
                        let body_bot = card_bot - 36.0;
                        if let Some(col) = smart_col {
                            if let Some(b_sw) = make_brush(&rt, col.rgba_f32()) {
                                let sw_rr = D2D1_ROUNDED_RECT {
                                    rect: D2D_RECT_F {
                                        left: cx + 12.0,
                                        top: body_top + 2.0,
                                        right: cx + cw - 12.0,
                                        bottom: body_top + 46.0,
                                    },
                                    radiusX: UiRadius::ITEM,
                                    radiusY: UiRadius::ITEM,
                                };
                                rt.FillRoundedRectangle(&sw_rr, &b_sw);
                                rt.DrawRoundedRectangle(&sw_rr, &b_card_border, 0.8, None);
                            }
                            let col_lines = format!("{}\n{}", col.to_hex(), col.to_rgb_string());
                            draw_text(
                                &rt,
                                &d2d.font_card_wrap,
                                &col_lines,
                                D2D_RECT_F {
                                    left: cx + 12.0,
                                    top: body_top + 54.0,
                                    right: cx + cw - 12.0,
                                    bottom: body_bot,
                                },
                                &b_c_ink1,
                            );
                        } else {
                            draw_text(
                                &rt,
                                &d2d.font_card_wrap,
                                &item.preview,
                                D2D_RECT_F {
                                    left: cx + 12.0,
                                    top: body_top + 2.0,
                                    right: cx + cw - 12.0,
                                    bottom: body_bot,
                                },
                                &b_c_ink1,
                            );
                        }

                        // Card Footer: size/badges on left + 4 crisp action buttons on hover/selection
                        let size_str = format_bytes(item.size_bytes);
                        let broken_suffix = if is_broken_file_item(item) {
                            " · 已失效"
                        } else {
                            ""
                        };
                        let badge = if item.pinned {
                            format!("{size_str} · 固定{broken_suffix}")
                        } else if item.favorite {
                            format!("{size_str} · 收藏{broken_suffix}")
                        } else if !broken_suffix.is_empty() {
                            format!("{size_str}{broken_suffix}")
                        } else {
                            size_str
                        };
                        draw_text(
                            &rt,
                            &d2d.font_small,
                            &badge,
                            D2D_RECT_F {
                                left: cx + 12.0,
                                top: card_bot - 26.0,
                                right: if show_actions { cx + cw - 110.0 } else { cx + cw - 12.0 },
                                bottom: card_bot - 8.0,
                            },
                            &b_c_ink3,
                        );

                        if show_actions {
                            let ay = card_bot - 30.0;
                            let actions = [
                                (cx + cw - 108.0, RowAction::Preview),
                                (cx + cw - 82.0, RowAction::Pin),
                                (cx + cw - 56.0, RowAction::Favorite),
                                (cx + cw - 30.0, RowAction::Delete),
                            ];
                            for (ax, act) in actions {
                                let btn_hovered = app.ui.hover == HoverTarget::RowAction(item_idx, act);
                                if btn_hovered {
                                    draw_icon_hover_pill(&rt, ax, ay, 24.0, &b_btn_hov);
                                }
                                let ix = ax + 4.0;
                                let iy = ay + 4.0;
                                match act {
                                    RowAction::Preview => draw_eye(&rt, ix, iy, if btn_hovered { &b_c_ink1 } else { &b_c_ink2 }, stroke),
                                    RowAction::Pin => draw_pin(&rt, ix, iy, item.pinned, if item.pinned { &b_accent } else if btn_hovered { &b_c_ink1 } else { &b_c_ink2 }, stroke),
                                    RowAction::Favorite => draw_star(&rt, ix, iy, item.favorite, if item.favorite { &b_warn } else if btn_hovered { &b_c_ink1 } else { &b_c_ink2 }, stroke),
                                    RowAction::Delete => draw_trash(&rt, ix, iy, if btn_hovered { &b_danger } else { &b_c_ink2 }, stroke),
                                }
                            }
                        }
                    }

                    rt.DrawRoundedRectangle(
                        &card_rr,
                        if is_checked { &b_accent } else { &b_card_border },
                        if is_checked { 1.35 } else { 0.8 },
                        None,
                    );
                }
                if let Some(ref sel_rr) = gliding_sel_rr {
                    rt.DrawRoundedRectangle(sel_rr, &b_accent, 1.35, None);
                }

                // Subtle Horizontal scroll indicator bar right above footer when more items exist
                if app.ui.total_items > visible {
                    let track_w = 140.0;
                    let track_l = ox + (ew - track_w) * 0.5;
                    let track_y = list_bot - 6.0;
                    let max_off = app.ui.total_items.saturating_sub(visible).max(1) as f32;
                    let frac_w = (visible as f32 / app.ui.total_items as f32).clamp(0.16, 1.0);
                    let thumb_w = track_w * frac_w;
                    let ratio = (vis_scroll / max_off).clamp(0.0, 1.0);
                    let thumb_l = track_l + (track_w - thumb_w) * ratio;
                    let track_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: track_l,
                            top: track_y,
                            right: track_l + track_w,
                            bottom: track_y + 3.0,
                        },
                        radiusX: 1.5,
                        radiusY: 1.5,
                    };
                    let thumb_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: thumb_l,
                            top: track_y,
                            right: thumb_l + thumb_w,
                            bottom: track_y + 3.0,
                        },
                        radiusX: 1.5,
                        radiusY: 1.5,
                    };
                    rt.FillRoundedRectangle(&track_rr, &b_hair);
                    rt.FillRoundedRectangle(&thumb_rr, &b_scroll_thumb);
                }
            } else {
                // Vertical List Rows (Clipboard vertical OR Calendar timeline with exact HH:MM timestamps)
                let is_cal = app.ui.is_calendar_view();
                let row_h = app.ui.active_row_height();
                let row_left = if horiz && is_cal {
                    ox + IslandUiModel::CAL_HORIZ_SIDEBAR_W + 4.0
                } else {
                    ox + 8.0
                };
                let row_right = ox + ew - 10.0;
                let compact_row = row_h < 56.0;
                let icon_off_y = if compact_row { 9.0 } else { 14.0 };
                let title_top_off = if compact_row { 6.0 } else { 12.0 };
                let meta_top_off = if compact_row { 27.0 } else { 35.0 };
                let act_off_y = if compact_row { 12.0 } else { 18.0 };

                if !app.ui.batch_mode {
                    if let Some(target_y) = app.ui.selected_row_target_y(paused, fs) {
                        let sy = if app.ui.anim.sel_y_initialized {
                            oy + app.ui.anim.sel_y
                        } else {
                            oy + target_y
                        };
                        let sel_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: row_left,
                                top: sy + 2.0,
                                right: row_right,
                                bottom: sy + row_h - 2.0,
                            },
                            radiusX: UiRadius::ITEM,
                            radiusY: UiRadius::ITEM,
                        };
                        rt.FillRoundedRectangle(&sel_rr, &b_sel);
                    }
                }

                let vis_start = (vis_scroll.floor() as usize).min(app.ui.items.len());
                for (row_idx, item) in app
                    .ui
                    .items
                    .iter()
                    .skip(vis_start)
                    .take(visible + 2)
                    .enumerate()
                {
                    let item_idx = vis_start + row_idx;
                    let shift = app.ui.refill_slot_shift(item_idx);
                    let ry = list_top + (item_idx as f32 - vis_scroll + shift) * row_h;
                    let is_sel = item_idx == app.ui.selected_index;
                    let is_hov = matches!(
                        app.ui.hover,
                        HoverTarget::Row(i) | HoverTarget::RowAction(i, _) if i == item_idx
                    );
                    let is_checked = app.ui.is_batch_selected(&item.id);

                    if is_checked {
                        let rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: row_left,
                                top: ry + 2.0,
                                right: row_right,
                                bottom: ry + row_h - 2.0,
                            },
                            radiusX: UiRadius::ITEM,
                            radiusY: UiRadius::ITEM,
                        };
                        rt.FillRoundedRectangle(&rr, &b_accent_soft);
                    } else if is_hov && !is_sel {
                        let rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: row_left,
                                top: ry + 2.0,
                                right: row_right,
                                bottom: ry + row_h - 2.0,
                            },
                            radiusX: UiRadius::ITEM,
                            radiusY: UiRadius::ITEM,
                        };
                        rt.FillRoundedRectangle(&rr, &b_hover);
                    }

                    // Smart circular color swatch OR bare 16px rounded-cap item type icon
                    let smart_col = if item.item_type == ItemType::Text {
                        parse_color(&item.preview)
                    } else {
                        None
                    };
                    if let Some(col) = smart_col {
                        if let Some(b_sw) = make_brush(&rt, col.rgba_f32()) {
                            let ell = D2D1_ELLIPSE {
                                point: D2D_POINT_2F {
                                    x: row_left + 18.0,
                                    y: ry + icon_off_y + 8.0,
                                },
                                radiusX: 7.5,
                                radiusY: 7.5,
                            };
                            rt.FillEllipse(&ell, &b_sw);
                            rt.DrawEllipse(&ell, &b_card_border, 1.0, None);
                        }
                    } else {
                        let icon_brush = if item.sensitive {
                            &b_danger
                        } else {
                            match item.item_type {
                                ItemType::Image => &b_ok,
                                ItemType::Link => &b_accent,
                                ItemType::File => &b_warn,
                                ItemType::Rich => &b_c_ink1,
                                ItemType::Text => &b_c_ink2,
                            }
                        };
                        draw_item_bare_icon(
                            &rt,
                            item,
                            row_left + 10.0,
                            ry + icon_off_y,
                            icon_brush,
                            stroke,
                        );
                    }

                    // Rounded-corner clipped image thumbnail via GPU ID2D1BitmapBrush (zero PushLayer!)
                    let mut text_left = row_left + 36.0;
                    if item.item_type == ItemType::Image {
                        let engine_ref = &app.engine;
                        if let Some((bmp, bw, bh)) = app.thumb_bitmaps.get_or_load(&rt, &item.id, || {
                            engine_ref.read_thumb_png(&item.id).ok().flatten()
                        }) {
                            let thumb_h = if compact_row { 34.0 } else { 38.0 };
                            let thumb_t = ry + (row_h - thumb_h) * 0.5;
                            let thumb_rect = D2D_RECT_F {
                                left: row_left + 36.0,
                                top: thumb_t,
                                right: row_left + 84.0,
                                bottom: thumb_t + thumb_h,
                            };
                            let thumb_rr = D2D1_ROUNDED_RECT {
                                rect: thumb_rect,
                                radiusX: UiRadius::CONTROL_INNER,
                                radiusY: UiRadius::CONTROL_INNER,
                            };
                            d2d_kit::fill_rounded_bitmap_cover(
                                &rt,
                                bmp,
                                bw,
                                bh,
                                thumb_rect,
                                UiRadius::CONTROL_INNER,
                                1.0,
                            );
                            rt.DrawRoundedRectangle(&thumb_rr, &b_hair, 1.0, None);
                            text_left = row_left + 94.0;
                        }
                    }

                    let show_actions = (is_sel || is_hov) && !app.ui.batch_mode;
                    let text_right = if show_actions {
                        ox + ew - 128.0
                    } else {
                        ox + ew - 18.0
                    };

                    // Primary content line (Regular/Medium weight + automatic `…` ellipsis trimming!)
                    let title_font = if item.item_type == ItemType::Image || item.item_type == ItemType::File {
                        &d2d.font_medium
                    } else {
                        &d2d.font_body
                    };
                    draw_text(
                        &rt,
                        title_font,
                        &item.preview,
                        D2D_RECT_F {
                            left: text_left,
                            top: ry + title_top_off,
                            right: text_right,
                            bottom: ry + title_top_off + 20.0,
                        },
                        &b_c_ink1,
                    );

                    // Clean human-readable metadata: exact HH:MM in Calendar view, relative time in Clipboard view
                    let time_lbl = if is_cal {
                        format_local_hhmm(item.created_at)
                    } else {
                        format_relative_time(item.created_at, now_ms)
                    };
                    let size_str = format_bytes(item.size_bytes);
                    let app_name = format_item_source_badge(item);
                    let lead = if item.item_type == ItemType::Link {
                        item.link_url
                            .as_deref()
                            .or(Some(item.preview.as_str()))
                            .and_then(extract_link_domain)
                            .unwrap_or(app_name)
                    } else if let Some(col) = smart_col {
                        col.to_rgb_string()
                    } else {
                        app_name
                    };
                    let has_ocr = item.item_type == ItemType::Image
                        && has_ocr_text(&item.metadata_json);
                    let broken_file = is_broken_file_item(item);
                    let meta = if is_cal {
                        format!(
                            "{time_lbl}   {lead}   {size_str}{}{}{}{}",
                            if has_ocr { "   OCR" } else { "" },
                            if broken_file { "   已失效" } else { "" },
                            if item.pinned { "   已固定" } else { "" },
                            if item.favorite { "   收藏" } else { "" }
                        )
                    } else {
                        format!(
                            "{lead}   {time_lbl}   {size_str}{}{}{}{}",
                            if has_ocr { "   OCR" } else { "" },
                            if broken_file { "   已失效" } else { "" },
                            if item.pinned { "   已固定" } else { "" },
                            if item.favorite { "   收藏" } else { "" }
                        )
                    };
                    draw_text(
                        &rt,
                        &d2d.font_small,
                        &meta,
                        D2D_RECT_F {
                            left: text_left,
                            top: ry + meta_top_off,
                            right: text_right,
                            bottom: ry + meta_top_off + 18.0,
                        },
                        &b_c_ink3,
                    );

                    // 4 Crisp Round-Cap Vector Icon Buttons on Hover/Selection
                    if show_actions {
                        let ay = ry + act_off_y;
                        let actions = [
                            (ox + ew - 124.0, RowAction::Preview),
                            (ox + ew - 96.0, RowAction::Pin),
                            (ox + ew - 68.0, RowAction::Favorite),
                            (ox + ew - 40.0, RowAction::Delete),
                        ];
                        for (ax, act) in actions {
                            let btn_hovered = app.ui.hover == HoverTarget::RowAction(item_idx, act);
                            if btn_hovered {
                                draw_icon_hover_pill(&rt, ax, ay, 26.0, &b_btn_hov);
                            }
                            let ix = ax + 5.0;
                            let iy = ay + 5.0;
                            match act {
                                RowAction::Preview => draw_eye(&rt, ix, iy, if btn_hovered { &b_c_ink1 } else { &b_c_ink2 }, stroke),
                                RowAction::Pin => draw_pin(&rt, ix, iy, item.pinned, if item.pinned { &b_accent } else if btn_hovered { &b_c_ink1 } else { &b_c_ink2 }, stroke),
                                RowAction::Favorite => draw_star(&rt, ix, iy, item.favorite, if item.favorite { &b_warn } else if btn_hovered { &b_c_ink1 } else { &b_c_ink2 }, stroke),
                                RowAction::Delete => draw_trash(&rt, ix, iy, if btn_hovered { &b_danger } else { &b_c_ink2 }, stroke),
                            }
                        }
                    }
                }

                // Sleek 4px Vertical scrollbar thumb along right edge when list exceeds viewport
                if app.ui.total_items > visible {
                    let track_t = list_top + 6.0;
                    let track_h = (list_bot - list_top - 12.0).max(20.0);
                    let frac = (visible as f32 / app.ui.total_items as f32).clamp(0.12, 1.0);
                    let thumb_h = (track_h * frac).max(22.0);
                    let max_off = app.ui.total_items.saturating_sub(visible).max(1) as f32;
                    let ratio = (vis_scroll / max_off).clamp(0.0, 1.0);
                    let thumb_t = track_t + (track_h - thumb_h) * ratio;
                    let sb_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: ox + ew - 6.0,
                            top: thumb_t,
                            right: ox + ew - 2.5,
                            bottom: thumb_t + thumb_h,
                        },
                        radiusX: 1.75,
                        radiusY: 1.75,
                    };
                    rt.FillRoundedRectangle(&sb_rr, &b_scroll_thumb);
                }
            }
            rt.PopAxisAlignedClip();

            // Recent file-search queries: shown while the search box is empty and the index
            // service is running. Drawn after the result clip so it overlays the list like a
            // dropdown, and hit-tested before the rows beneath it.
            if let Some((panel, rows)) =
                file_search_history_rows(&app.ui, &app.file_search_history, paused, fs)
            {
                let p = D2D_RECT_F {
                    left: panel.left + ox,
                    top: panel.top + oy,
                    right: panel.right + ox,
                    bottom: panel.bottom + oy,
                };
                let panel_rr = D2D1_ROUNDED_RECT {
                    rect: p,
                    radiusX: UiRadius::CARD,
                    radiusY: UiRadius::CARD,
                };
                if let Some(panel_bg) = make_brush(&rt, pal.island_bg) {
                    rt.FillRoundedRectangle(&panel_rr, &panel_bg);
                }
                rt.DrawRoundedRectangle(&panel_rr, &b_card_border, 1.0, None);
                draw_text(
                    &rt,
                    &d2d.font_small,
                    "最近搜索",
                    D2D_RECT_F {
                        left: p.left + 12.0,
                        top: p.top + 4.0,
                        right: p.right - 12.0,
                        bottom: p.top + 22.0,
                    },
                    &b_c_ink3,
                );
                for (idx, row) in rows.iter().enumerate() {
                    let r = D2D_RECT_F {
                        left: row.left + ox,
                        top: row.top + oy,
                        right: row.right + ox,
                        bottom: row.bottom + oy,
                    };
                    let hovered = app.ui.hover == HoverTarget::FileSearchHistory(idx);
                    if hovered {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: r,
                                radiusX: UiRadius::CONTROL,
                                radiusY: UiRadius::CONTROL,
                            },
                            &b_accent_soft,
                        );
                    }
                    draw_search(
                        &rt,
                        r.left + 10.0,
                        (r.top + r.bottom) * 0.5 - 7.5,
                        if hovered { &b_accent } else { &b_c_ink3 },
                        stroke,
                    );
                    if let Some(query) = app.file_search_history.get(idx) {
                        draw_text(
                            &rt,
                            &d2d.font_body,
                            query,
                            D2D_RECT_F {
                                left: r.left + 32.0,
                                top: r.top + 4.0,
                                right: r.right - 10.0,
                                bottom: r.bottom - 2.0,
                            },
                            if hovered { &b_c_ink1 } else { &b_c_ink2 },
                        );
                    }
                }
            }

            // 5. Footer
            let fy = oy + eh - IslandUiModel::FOOTER_HEIGHT;
            rt.DrawLine(
                D2D_POINT_2F { x: ox, y: fy },
                D2D_POINT_2F { x: ox + ew, y: fy },
                &b_hair,
                1.0,
                None,
            );
            let compact_footer = ew < 500.0;
            let (footer_hint, quota) = if searching {
                unified::footer(app.search_page.as_ref().unwrap(), &app.ui,
                    app.engine.config().file_search.enabled, app.unified_files_for.as_ref() == Some(&app.ui.search_query))
            } else if app.ui.is_calendar_view() {
                let hint = if let Some(h) = app.ui.cal_selected_hour {
                    format!("{h:02}:00–{h:02}:59 · Esc 返回全天 · ←/→ 切日 · Enter 复制")
                } else if compact_footer {
                    "←/→ 切日 · Tab 时段 · Enter 复制 · 右键复制为".to_string()
                } else {
                    "←/→ 切日 · Tab 时段 · 点击小时条定位 · Enter 复制 · 右键复制为".to_string()
                };
                let tag_cnt = app
                    .ui
                    .cal_day_digest
                    .as_ref()
                    .map(|d| d.tags.len())
                    .unwrap_or(0);
                let count = if tag_cnt > 0 {
                    format!("{} 条 · {} 标记", app.ui.total_items, tag_cnt)
                } else {
                    format!("{} 条", app.ui.total_items)
                };
                (hint, count)
            } else if app.ui.is_shelf_view() {
                let hint = if compact_footer {
                    "Ctrl / Shift 多选 · 点击复制，拖出发送".to_string()
                } else {
                    "Enter 打开 · Shift+Enter 定位 · Del 移除".to_string()
                };
                let count = if !app.ui.shelf_marked.is_empty() {
                    format!("已选 {}", app.ui.shelf_marked.len())
                } else if !app.ui.search_query.is_empty() {
                    format!("{} / {}", app.ui.shelf_items.len(), app.shelf.len())
                } else {
                    format!("{} / 64", app.shelf.len())
                };
                (hint, count)
            } else if app.ui.is_files_view() {
                let hint = if !app.ui.file_search_status.running {
                    "点击「开启」授权一次即可毫秒级全盘搜索".to_string()
                } else if !horiz {
                    "单击右侧预览 · 双击打开 · Enter 打开 · 拖拽直出".to_string()
                } else if compact_footer {
                    "Enter 打开 · Shift+Enter 定位 · 拖拽直出".to_string()
                } else {
                    "Enter 打开 · Shift+Enter 定位 · 右键更多 · 拖拽直出至应用".to_string()
                };
                let count = if !app.ui.file_search_status.running {
                    "未启动".to_string()
                } else if !app.ui.search_query.trim().is_empty() {
                    format!(
                        "{} 项 · {}ms",
                        app.ui.file_search_hits.len(),
                        app.ui.file_search_elapsed_ms
                    )
                } else {
                    let n = app.ui.file_search_status.indexed_files;
                    if n >= 100_000 {
                        format!("{:.1}万 文件", n as f64 / 10_000.0)
                    } else {
                        format!("{n} 文件")
                    }
                };
                (hint, count)
            } else if app.ui.is_notifications_view() {
                let sel_notif = app.ui.selected_notification();
                let hint = if !horiz {
                    "单击右侧预览/展开 · 双击打开 · Tab 未读 · Del 清除".to_string()
                } else if sel_notif.and_then(|n| n.otp_code.as_ref()).is_some() {
                    "Enter 复制验证码 · Tab 未读 · Del 清除".to_string()
                } else if sel_notif.is_some_and(|n| !n.is_group_header() && n.can_activate_source())
                {
                    "Enter 打开应用 · Shift+Enter 复制 · Tab 未读 · Del 清除".to_string()
                } else {
                    "Enter 复制 · Tab 未读 · Del 清除".to_string()
                };
                let count = if app.ui.unread_notifications > 0 {
                    format!("{} · {} 未读", app.ui.notifications.len(), app.ui.unread_notifications)
                } else {
                    format!("{} 条", app.ui.notifications.len())
                };
                (hint, count)
            } else {
                let act_verb = if app.engine.config().hotkey.auto_paste && !app.ui.preview_pinned && !app.prev_foreground.0.is_null() {
                    "粘贴"
                } else {
                    "复制"
                };
                let hint = if !horiz {
                    format!("单击右侧预览 · 双击{act_verb} · Enter {act_verb} · 拖拽直出")
                } else {
                    match app.ui.selected_item() {
                        Some(item) if item.item_type == ItemType::Image => {
                            format!("单击预览 · 双击{act_verb} · 滚轮缩放/拖拽 · R 旋转")
                        }
                        Some(item) if item.item_type == ItemType::Link => {
                            format!("Enter {act_verb} · Ctrl+O 打开 · Shift+Enter MD")
                        }
                        Some(item) if item.item_type == ItemType::File => {
                            format!("Enter {act_verb} · Shift+Enter 路径 · 拖拽直出")
                        }
                        Some(item) if item.item_type == ItemType::Rich => {
                            format!("Enter {act_verb} · Shift+Enter 纯文本 · Space 预览")
                        }
                        Some(item)
                            if item.item_type == ItemType::Text
                                && parse_color(&item.preview).is_some() =>
                        {
                            format!("Enter {act_verb} · Shift+Enter 换算色值 · Space 色板")
                        }
                        _ if compact_footer => format!("Tab 分类 · Space 预览 · Enter {act_verb}"),
                        _ => "←/→ 切换 · Tab 分类 · Alt+1~9 快选".to_string(),
                    }
                };
                let count = format!(
                    "{} / {}",
                    app.ui.total_items,
                    app.engine.config().history.total_limit
                );
                (hint, count)
            };
            let right_reserve = if searching || app.ui.is_notifications_view()
                || app.ui.is_calendar_view()
                || app.ui.is_files_view()
            {
                104.0
            } else {
                72.0
            };
            let action = if searching { None } else if app.ui.is_shelf_view() && app.shelf_undo.is_some() {
                Some("已移除 · 撤销 Ctrl+Z")
            } else if app.shelf_feedback {
                Some("已暂存 · 查看中转站")
            } else {
                None
            };
            draw_text(
                &rt,
                &d2d.font_small,
                action.unwrap_or(&footer_hint),
                D2D_RECT_F {
                    left: ox + 14.0,
                    top: fy + 10.0,
                    right: ox + ew - right_reserve,
                    bottom: oy + eh - 4.0,
                },
                if action.is_some() { &b_accent } else { &b_c_ink3 },
            );
            let _ = d2d.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
            draw_text(
                &rt,
                &d2d.font_small,
                &quota,
                D2D_RECT_F {
                    left: ox + ew - right_reserve - 4.0,
                    top: fy + 10.0,
                    right: ox + ew - 14.0,
                    bottom: oy + eh - 4.0,
                },
                &b_c_ink3,
            );
            let _ = d2d.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);

            // Live Drop-Target landing overlay when dragging files over the Island
            if app.ui.drop_hover_active {
                let drop_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: ox + 8.0,
                        top: oy + IslandUiModel::HEADER_HEIGHT + 6.0,
                        right: ox + ew - 8.0,
                        bottom: oy + eh - IslandUiModel::FOOTER_HEIGHT - 6.0,
                    },
                    radiusX: UiRadius::CARD,
                    radiusY: UiRadius::CARD,
                };
                rt.FillRoundedRectangle(&drop_rr, &b_accent_soft);
                rt.DrawRoundedRectangle(&drop_rr, &b_accent, 2.0, d2d.dash_stroke.as_ref());

                let pill_w = 168.0;
                let pill_h = 32.0;
                let pill_l = ox + (ew - pill_w) * 0.5;
                let pill_t = (drop_rr.rect.top + drop_rr.rect.bottom - pill_h) * 0.5;
                let pill_rect = D2D_RECT_F {
                    left: pill_l,
                    top: pill_t,
                    right: pill_l + pill_w,
                    bottom: pill_t + pill_h,
                };
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: pill_rect,
                        radiusX: UiRadius::pill(pill_h),
                        radiusY: UiRadius::pill(pill_h),
                    },
                    &b_accent,
                );
                draw_text(
                    &rt,
                    &d2d.font_small_center,
                    "松手放入中转站",
                    pill_rect,
                    &b_white,
                );
            }

            // Delayed 400ms header/toolbar icon tooltip pill
            if content_alpha > 0.9 && !app.ui.drop_hover_active {
                if let Some(tip_target) = app.ui.active_tooltip {
                    if let Some(tip_text) = IslandUiModel::header_tooltip_text(tip_target, paused) {
                        let tb_tip_y = oy + app.ui.toolbar_top_y(paused, fs) + 38.0;
                        let (icon_cx, tip_t) = match tip_target {
                            HoverTarget::HeaderClipboard => (ox + 45.0, oy + 40.0),
                            HoverTarget::HeaderCalendar => (ox + 103.0, oy + 40.0),
                            HoverTarget::HeaderShelf => (ox + 161.0, oy + 40.0),
                            HoverTarget::HeaderFiles => (ox + 219.0, oy + 40.0),
                            HoverTarget::SearchAll => if horiz { (ox + 336.0, oy + 40.0) } else { (ox + 34.0, tb_tip_y) },
                            HoverTarget::HeaderNotifications => (ox + 275.0, oy + 40.0),
                            HoverTarget::HeaderSettings => (ox + ew - 56.0, oy + 40.0),
                            HoverTarget::HeaderCollapse => (ox + ew - 24.0, oy + 40.0),
                            HoverTarget::HeaderPause => {
                                if horiz {
                                    (ox + ew - 158.0, oy + app.ui.filter_top_y(paused, fs) + 34.0)
                                } else {
                                    (ox + ew - 154.0, tb_tip_y)
                                }
                            }
                            HoverTarget::HeaderBatch => {
                                if horiz {
                                    (ox + ew - 126.0, oy + app.ui.filter_top_y(paused, fs) + 34.0)
                                } else {
                                    (ox + ew - 122.0, tb_tip_y)
                                }
                            }
                            HoverTarget::HeaderClear => {
                                if horiz {
                                    (ox + ew - 94.0, oy + app.ui.filter_top_y(paused, fs) + 34.0)
                                } else {
                                    (ox + ew - 90.0, tb_tip_y)
                                }
                            }
                            _ => (ox + ew - 88.0, oy + 40.0),
                        };
                        let text_w = measure_text_width(
                            &dwrite_factory,
                            &d2d.font_small,
                            tip_text,
                            240.0,
                        );
                        let tip_w = (text_w + 18.0).clamp(52.0, 240.0);
                        let tip_h = 24.0;
                        let tip_min = ox + 8.0;
                        let tip_max = (ox + ew - tip_w - 8.0).max(tip_min);
                        let tip_l = (icon_cx - tip_w * 0.5).clamp(tip_min, tip_max);
                        let tip_rect = D2D_RECT_F {
                            left: tip_l,
                            top: tip_t,
                            right: tip_l + tip_w,
                            bottom: tip_t + tip_h,
                        };
                        let tip_rr = D2D1_ROUNDED_RECT {
                            rect: tip_rect,
                            radiusX: UiRadius::CONTROL,
                            radiusY: UiRadius::CONTROL,
                        };
                        rt.FillRoundedRectangle(&tip_rr, &b_scrim_dark);
                        rt.DrawRoundedRectangle(&tip_rr, &b_border, 0.8, None);
                        draw_text(&rt, &d2d.font_small_center, tip_text, tip_rect, &b_white);
                    }
                }
            }
            if morphing_content {
                rt.SetTransform(&Matrix3x2::identity());
            }
        }

        if pushed_panel_layer {
            rt.PopLayer();
        }

        // A single physical pixel around the panel. Dwell feedback stays inside.
        if hidden_fade > 0.005 {
            if let Some(edge) = make_brush(&rt, scale_alpha(pal.island_border, 0.6 * hidden_fade)) {
                rt.DrawRoundedRectangle(&panel_rr, &edge, 1.0 / scale, None);
            }
        }

        // 6. Preview Popover: Notifications detail/group expand OR Files preview OR Adaptive Image Lightbox OR text/link/file viewer
        let has_preview_target = app.ui.has_preview_target();
        if prev_e > 0.01 && expand_e > 0.5 && has_preview_target {
            let px = prev_draw_x;
            let py = prev_draw_y;
            let pw = prev_w;
            let ph = prev_h;

            let prev_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: px,
                    top: py,
                    right: px + pw,
                    bottom: py + ph,
                },
                radiusX: UiRadius::PANEL,
                radiusY: UiRadius::PANEL,
            };

            let b_pbg = make_brush(&rt, scale_alpha(pal.island_bg, prev_e)).unwrap_or_else(|| b_bg.clone());
            let b_pborder = make_brush(&rt, scale_alpha(pal.island_border, prev_e)).unwrap_or_else(|| b_border.clone());
            rt.FillRoundedRectangle(&prev_rr, &b_pbg);

            if let Ok(pgeom) = d2d_factory.CreateRoundedRectangleGeometry(&prev_rr) {
                let mut lp = D2D1_LAYER_PARAMETERS {
                    contentBounds: prev_rr.rect,
                    geometricMask: std::mem::ManuallyDrop::new(Some(pgeom.into())),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: prev_e,
                    opacityBrush: std::mem::ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS_NONE,
                };
                rt.PushLayer(&lp, preview_layer.as_ref());
                std::mem::ManuallyDrop::drop(&mut lp.geometricMask);

                if app.ui.is_notifications_view() {
                    if let Some(notif) = app.ui.selected_notification().cloned() {
                        // Header bar: app name + group count + close button
                        let hdr_title = if notif.is_group_header() {
                            format!("{} · {} 条消息", notif.app_name, notif.effective_ids().len())
                        } else {
                            notif.app_name.clone()
                        };
                        draw_text(
                            &rt,
                            &d2d.font_bold,
                            &hdr_title,
                            D2D_RECT_F {
                                left: px + 14.0,
                                top: py + 12.0,
                                right: px + pw - 42.0,
                                bottom: py + 34.0,
                            },
                            &b_ink1,
                        );
                        if app.ui.hover == HoverTarget::PreviewClose {
                            draw_icon_hover_pill(
                                &rt,
                                px + pw - 34.0,
                                py + 9.0,
                                26.0,
                                &b_btn_hov,
                            );
                        }
                        draw_close(&rt, px + pw - 29.0, py + 14.0, &b_ink2, stroke);
                        rt.DrawLine(
                            D2D_POINT_2F { x: px + 12.0, y: py + IslandUiModel::HEADER_HEIGHT },
                            D2D_POINT_2F { x: px + pw - 12.0, y: py + IslandUiModel::HEADER_HEIGHT },
                            &b_hair,
                            0.8,
                            None,
                        );

                        let body_top = py + IslandUiModel::HEADER_HEIGHT + 10.0;
                        let body_bot = py + ph - 50.0;
                        let now_ms = chrono::Utc::now().timestamp_millis();

                        if notif.is_group_header() {
                            let key = notif.dedup_key();
                            let children: Vec<_> = app
                                .notif_feed
                                .items()
                                .iter()
                                .filter(|n| n.dedup_key() == key)
                                .take(8)
                                .collect();
                            let mut cur_y = body_top;
                            for (ci, child) in children.iter().enumerate() {
                                if cur_y + 44.0 > body_bot {
                                    break;
                                }
                                let title_str = if child.title.trim().is_empty() {
                                    child.app_name.as_str()
                                } else {
                                    child.title.as_str()
                                };
                                let rel = format_relative_time(child.arrived_at_ms, now_ms);
                                draw_text(
                                    &rt,
                                    &d2d.font_medium,
                                    title_str,
                                    D2D_RECT_F {
                                        left: px + 14.0,
                                        top: cur_y,
                                        right: px + pw - 68.0,
                                        bottom: cur_y + 18.0,
                                    },
                                    &b_ink1,
                                );
                                let _ = d2d
                                    .font_small
                                    .SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                                draw_text(
                                    &rt,
                                    &d2d.font_small,
                                    &rel,
                                    D2D_RECT_F {
                                        left: px + pw - 66.0,
                                        top: cur_y + 1.0,
                                        right: px + pw - 14.0,
                                        bottom: cur_y + 18.0,
                                    },
                                    &b_ink3,
                                );
                                let _ = d2d
                                    .font_small
                                    .SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                                let sub = if child.body.trim().is_empty() {
                                    "点击打开应用查看详情"
                                } else {
                                    child.body.as_str()
                                };
                                draw_text(
                                    &rt,
                                    &d2d.font_small,
                                    sub,
                                    D2D_RECT_F {
                                        left: px + 14.0,
                                        top: cur_y + 19.0,
                                        right: px + pw - 14.0,
                                        bottom: cur_y + 38.0,
                                    },
                                    &b_ink2,
                                );
                                cur_y += 44.0;
                                if ci + 1 < children.len() && cur_y + 4.0 < body_bot {
                                    rt.DrawLine(
                                        D2D_POINT_2F { x: px + 14.0, y: cur_y - 3.0 },
                                        D2D_POINT_2F { x: px + pw - 14.0, y: cur_y - 3.0 },
                                        &b_hair,
                                        0.6,
                                        None,
                                    );
                                }
                            }
                        } else {
                            let title_str = if notif.title.trim().is_empty() {
                                notif.app_name.as_str()
                            } else {
                                notif.title.as_str()
                            };
                            draw_text(
                                &rt,
                                &d2d.font_bold,
                                title_str,
                                D2D_RECT_F {
                                    left: px + 14.0,
                                    top: body_top,
                                    right: px + pw - 14.0,
                                    bottom: body_top + 22.0,
                                },
                                &b_ink1,
                            );
                            let rel = format_relative_time(notif.arrived_at_ms, now_ms);
                            draw_text(
                                &rt,
                                &d2d.font_small,
                                &rel,
                                D2D_RECT_F {
                                    left: px + 14.0,
                                    top: body_top + 23.0,
                                    right: px + pw - 14.0,
                                    bottom: body_top + 39.0,
                                },
                                &b_ink3,
                            );
                            let body_text = if notif.body.trim().is_empty() {
                                "（无正文内容，点击下方按钮可打开来源应用）"
                            } else {
                                notif.body.as_str()
                            };
                            draw_text(
                                &rt,
                                &d2d.font_card_wrap,
                                body_text,
                                D2D_RECT_F {
                                    left: px + 14.0,
                                    top: body_top + 46.0,
                                    right: px + pw - 14.0,
                                    bottom: body_bot,
                                },
                                &b_ink2,
                            );
                        }

                        // Bottom action bar
                        let foot_y = py + ph - 44.0;
                        rt.DrawLine(
                            D2D_POINT_2F { x: px + 12.0, y: foot_y },
                            D2D_POINT_2F { x: px + pw - 12.0, y: foot_y },
                            &b_hair,
                            0.8,
                            None,
                        );
                        let sec_r = D2D_RECT_F {
                            left: px + 14.0,
                            top: foot_y + 8.0,
                            right: px + 124.0,
                            bottom: foot_y + 34.0,
                        };
                        if app.ui.hover == HoverTarget::PreviewCopySecondary {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: sec_r,
                                    radiusX: UiRadius::CONTROL,
                                    radiusY: UiRadius::CONTROL,
                                },
                                &b_hover,
                            );
                        }
                        draw_text(
                            &rt,
                            &d2d.font_small_center,
                            if notif.otp_code.is_some() {
                                "复制验证码"
                            } else {
                                "复制内容"
                            },
                            sec_r,
                            &b_ink2,
                        );

                        let pri_r = D2D_RECT_F {
                            left: px + pw - 96.0,
                            top: foot_y + 8.0,
                            right: px + pw - 14.0,
                            bottom: foot_y + 34.0,
                        };
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: pri_r,
                                radiusX: UiRadius::CONTROL,
                                radiusY: UiRadius::CONTROL,
                            },
                            if app.ui.hover == HoverTarget::PreviewCopyPrimary {
                                &b_accent
                            } else {
                                &b_accent_soft
                            },
                        );
                        draw_text(
                            &rt,
                            &d2d.font_small_center,
                            if notif.can_activate_source() {
                                "打开应用"
                            } else {
                                "复制"
                            },
                            pri_r,
                            if app.ui.hover == HoverTarget::PreviewCopyPrimary {
                                &b_white
                            } else {
                                &b_accent
                            },
                        );
                    }
                } else if app.ui.is_files_view() {
                    if let Some(hit) = app.ui.selected_file_hit().cloned() {
                        // Header bar: filename + close button
                        draw_text(
                            &rt,
                            &d2d.font_bold,
                            &hit.name,
                            D2D_RECT_F {
                                left: px + 14.0,
                                top: py + 12.0,
                                right: px + pw - 42.0,
                                bottom: py + 34.0,
                            },
                            &b_ink1,
                        );
                        if app.ui.hover == HoverTarget::PreviewClose {
                            draw_icon_hover_pill(
                                &rt,
                                px + pw - 34.0,
                                py + 9.0,
                                26.0,
                                &b_btn_hov,
                            );
                        }
                        draw_close(&rt, px + pw - 29.0, py + 14.0, &b_ink2, stroke);
                        rt.DrawLine(
                            D2D_POINT_2F { x: px + 12.0, y: py + IslandUiModel::HEADER_HEIGHT },
                            D2D_POINT_2F { x: px + pw - 12.0, y: py + IslandUiModel::HEADER_HEIGHT },
                            &b_hair,
                            0.8,
                            None,
                        );

                        let info = app
                            .file_preview_cache
                            .as_ref()
                            .filter(|c| c.path == hit.path)
                            .cloned();

                        let mut cur_y = py + IslandUiModel::HEADER_HEIGHT + 10.0;
                        let body_bot = py + ph - 50.0;

                        // Metadata line: drive · type · size · modified
                        let mut meta_parts: Vec<String> = Vec::with_capacity(4);
                        meta_parts.push(format!("{}:", hit.drive));
                        let is_dir = info.as_ref().map(|i| i.is_dir).unwrap_or(hit.is_dir);
                        if is_dir {
                            meta_parts.push("文件夹".to_string());
                        } else {
                            let ext = PathBuf::from(&hit.name)
                                .extension()
                                .and_then(|e| e.to_str())
                                .map(|s| s.to_ascii_uppercase())
                                .unwrap_or_else(|| "文件".to_string());
                            meta_parts.push(ext);
                        }
                        if let Some(sz) = info.as_ref().and_then(|i| i.size_bytes) {
                            meta_parts.push(format_bytes(sz.min(usize::MAX as u64) as usize));
                        }
                        if let Some(ref mtime) = info.as_ref().and_then(|i| i.modified_label.clone()) {
                            meta_parts.push(mtime.clone());
                        }
                        let meta_line = meta_parts.join(" · ");
                        draw_text(
                            &rt,
                            &d2d.font_small,
                            &meta_line,
                            D2D_RECT_F {
                                left: px + 14.0,
                                top: cur_y,
                                right: px + pw - 14.0,
                                bottom: cur_y + 18.0,
                            },
                            &b_accent,
                        );
                        cur_y += 20.0;

                        // Full path (wrapped cleanly across up to 2 lines)
                        draw_text(
                            &rt,
                            &d2d.font_card_wrap,
                            &hit.path,
                            D2D_RECT_F {
                                left: px + 14.0,
                                top: cur_y,
                                right: px + pw - 14.0,
                                bottom: (cur_y + 34.0).min(body_bot),
                            },
                            &b_ink3,
                        );
                        cur_y += 38.0;

                        // Body preview card (Image / Directory listing / Text snippet / Summary)
                        if cur_y + 24.0 < body_bot {
                            let content_rect = D2D_RECT_F {
                                left: px + 14.0,
                                top: cur_y,
                                right: px + pw - 14.0,
                                bottom: body_bot,
                            };
                            let card_rr = D2D1_ROUNDED_RECT {
                                rect: content_rect,
                                radiusX: UiRadius::CARD,
                                radiusY: UiRadius::CARD,
                            };
                            rt.FillRoundedRectangle(&card_rr, &b_cached_card_bg);
                            rt.DrawRoundedRectangle(&card_rr, &b_cached_card_border, 0.8, None);

                            let inner_l = content_rect.left + 10.0;
                            let inner_t = content_rect.top + 8.0;
                            let inner_r = content_rect.right - 10.0;
                            let inner_b = content_rect.bottom - 8.0;

                            if let Some(ref err) = info.as_ref().and_then(|i| i.error.clone()) {
                                draw_text(
                                    &rt,
                                    &d2d.font_small,
                                    err,
                                    D2D_RECT_F {
                                        left: inner_l,
                                        top: inner_t + 4.0,
                                        right: inner_r,
                                        bottom: inner_b,
                                    },
                                    &b_ink3,
                                );
                            } else if info.as_ref().is_some_and(|i| i.is_image) {
                                let bmp_key = file_preview_bmp_key(&hit.path);
                                if let Some((bmp, bw, bh)) = app
                                    .preview_bitmaps
                                    .get_cached(&bmp_key)
                                    .map(|(b, w, h)| (b.clone(), w, h))
                                {
                                    let avail_w = (inner_r - inner_l).max(16.0);
                                    let avail_h = (inner_b - inner_t).max(16.0);
                                    let fit = (avail_w / bw.max(1) as f32)
                                        .min(avail_h / bh.max(1) as f32)
                                        .min(1.0);
                                    let dw = bw as f32 * fit;
                                    let dh = bh as f32 * fit;
                                    let dl = inner_l + (avail_w - dw) * 0.5;
                                    let dt = inner_t + (avail_h - dh) * 0.5;
                                    let dest = D2D_RECT_F {
                                        left: dl,
                                        top: dt,
                                        right: dl + dw,
                                        bottom: dt + dh,
                                    };
                                    rt.DrawBitmap(
                                        &bmp,
                                        Some(&dest),
                                        1.0,
                                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                        None,
                                    );
                                } else {
                                    draw_text(
                                        &rt,
                                        &d2d.font_small,
                                        "正在加载图片预览…",
                                        D2D_RECT_F {
                                            left: inner_l,
                                            top: inner_t + 4.0,
                                            right: inner_r,
                                            bottom: inner_b,
                                        },
                                        &b_ink3,
                                    );
                                }
                            } else if is_dir {
                                let entries = info
                                    .as_ref()
                                    .map(|i| i.dir_entries.as_slice())
                                    .unwrap_or(&[]);
                                if entries.is_empty() {
                                    draw_text(
                                        &rt,
                                        &d2d.font_small,
                                        "（空文件夹）",
                                        D2D_RECT_F {
                                            left: inner_l,
                                            top: inner_t + 4.0,
                                            right: inner_r,
                                            bottom: inner_b,
                                        },
                                        &b_ink3,
                                    );
                                } else {
                                    let mut ey = inner_t;
                                    for (name, child_dir) in entries {
                                        if ey + 20.0 > inner_b {
                                            break;
                                        }
                                        let prefix = if *child_dir { "📁 " } else { "📄 " };
                                        let line = format!("{prefix}{name}");
                                        draw_text(
                                            &rt,
                                            &d2d.font_small,
                                            &line,
                                            D2D_RECT_F {
                                                left: inner_l,
                                                top: ey,
                                                right: inner_r,
                                                bottom: ey + 19.0,
                                            },
                                            if *child_dir { &b_ink1 } else { &b_ink2 },
                                        );
                                        ey += 20.0;
                                    }
                                    if info.as_ref().is_some_and(|i| i.dir_has_more)
                                        && ey + 18.0 <= inner_b
                                    {
                                        draw_text(
                                            &rt,
                                            &d2d.font_small,
                                            "… 更多项目请点击「打开」查看",
                                            D2D_RECT_F {
                                                left: inner_l,
                                                top: ey + 2.0,
                                                right: inner_r,
                                                bottom: inner_b,
                                            },
                                            &b_ink3,
                                        );
                                    }
                                }
                            } else if let Some(ref snippet) =
                                info.as_ref().and_then(|i| i.text_snippet.clone())
                            {
                                draw_text(
                                    &rt,
                                    &d2d.font_mono,
                                    snippet,
                                    D2D_RECT_F {
                                        left: inner_l,
                                        top: inner_t,
                                        right: inner_r,
                                        bottom: inner_b,
                                    },
                                    &b_ink2,
                                );
                            } else {
                                draw_text(
                                    &rt,
                                    &d2d.font_card_wrap,
                                    "双击列表项或点击下方「打开」使用系统默认程序打开；按住拖拽可直接拖入其他应用。",
                                    D2D_RECT_F {
                                        left: inner_l,
                                        top: inner_t + 4.0,
                                        right: inner_r,
                                        bottom: inner_b,
                                    },
                                    &b_ink3,
                                );
                            }
                        }

                        // Bottom action bar: 定位目录 + 打开
                        let foot_y = py + ph - 44.0;
                        rt.DrawLine(
                            D2D_POINT_2F { x: px + 12.0, y: foot_y },
                            D2D_POINT_2F { x: px + pw - 12.0, y: foot_y },
                            &b_hair,
                            0.8,
                            None,
                        );
                        let sec_r = D2D_RECT_F {
                            left: px + 14.0,
                            top: foot_y + 8.0,
                            right: px + 124.0,
                            bottom: foot_y + 34.0,
                        };
                        if app.ui.hover == HoverTarget::PreviewCopySecondary {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: sec_r,
                                    radiusX: UiRadius::CONTROL,
                                    radiusY: UiRadius::CONTROL,
                                },
                                &b_hover,
                            );
                        }
                        draw_text(
                            &rt,
                            &d2d.font_small_center,
                            "定位目录",
                            sec_r,
                            &b_ink2,
                        );

                        let pri_r = D2D_RECT_F {
                            left: px + pw - 96.0,
                            top: foot_y + 8.0,
                            right: px + pw - 14.0,
                            bottom: foot_y + 34.0,
                        };
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: pri_r,
                                radiusX: UiRadius::CONTROL,
                                radiusY: UiRadius::CONTROL,
                            },
                            if app.ui.hover == HoverTarget::PreviewCopyPrimary {
                                &b_accent
                            } else {
                                &b_accent_soft
                            },
                        );
                        draw_text(
                            &rt,
                            &d2d.font_small_center,
                            "打开",
                            pri_r,
                            if app.ui.hover == HoverTarget::PreviewCopyPrimary {
                                &b_white
                            } else {
                                &b_accent
                            },
                        );
                    }
                } else if let Some(item) = app.ui.preview_item().cloned() {
                    let locked = item.sensitive
                        && app.engine.config().privacy.mask_by_default
                        && !app.ui.revealed_sensitive.contains(&item.id);
                    let has_ocr = item.item_type == ItemType::Image
                        && clipisland_core::smart::has_ocr_text(&item.metadata_json);

                    if item.item_type == ItemType::Image && !locked {
                        // Frameless Adaptive Image Lightbox:
                        // No header bar, no Zoom/Rotate/Pin buttons, no nested grey container.
                        let pad = IslandUiModel::PREVIEW_IMG_PAD;
                        let foot_h = IslandUiModel::PREVIEW_IMG_FOOTER_H;
                        let img_l = px + pad;
                        let img_t = py + pad;
                        let img_w = (pw - pad * 2.0).max(24.0);
                        let img_h = (ph - foot_h - pad * 1.5).max(24.0);

                        let engine_ref = &app.engine;
                        let full_bmp = app
                            .preview_bitmaps
                            .get_cached(&item.id)
                            .map(|(b, w, h)| (b.clone(), w, h));
                        let bmp_info = if let Some(hit) = full_bmp {
                            Some(hit)
                        } else {
                            app.preview_decoder.request(&item.id, || {
                                engine_ref.read_copy_image_png(&item.id).ok()
                            });
                            app.thumb_bitmaps
                                .get_or_load(&rt, &item.id, || {
                                    engine_ref.read_thumb_png(&item.id).ok().flatten()
                                })
                                .map(|(b, w, h)| (b.clone(), w, h))
                        };

                        let mut dims_label = item.preview.clone();
                        if let Some((bmp, bw, bh)) = bmp_info {
                            if let Some((mw, mh)) = app.ui.preview_img_dims {
                                dims_label = format!("{mw}×{mh}");
                            } else if bw > 0 && bh > 0 {
                                dims_label = format!("{bw}×{bh}");
                            }
                            let swapped = app.ui.preview_rotation % 180 != 0;
                            let eff_w = if swapped { bh } else { bw }.max(1) as f32;
                            let eff_h = if swapped { bw } else { bh }.max(1) as f32;
                            let vis_zoom = app.ui.anim.preview_zoom_vis.clamp(
                                IslandUiModel::PREVIEW_ZOOM_MIN,
                                IslandUiModel::PREVIEW_ZOOM_MAX,
                            );
                            let fit = (img_w / eff_w).min(img_h / eff_h).min(1.0) * vis_zoom;
                            let dw = bw as f32 * fit;
                            let dh = bh as f32 * fit;
                            let tcx = img_l + img_w * 0.5 + app.ui.anim.preview_pan_x_vis;
                            let tcy = img_t + img_h * 0.5 + app.ui.anim.preview_pan_y_vis;

                            let img_clip_rr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: img_l,
                                    top: img_t,
                                    right: img_l + img_w,
                                    bottom: img_t + img_h,
                                },
                                radiusX: UiRadius::CARD,
                                radiusY: UiRadius::CARD,
                            };
                            let img_geom = d2d_factory.CreateRoundedRectangleGeometry(&img_clip_rr).ok();
                            if let Some(ref g) = img_geom {
                                let mut ilp = D2D1_LAYER_PARAMETERS {
                                    contentBounds: img_clip_rr.rect,
                                    geometricMask: std::mem::ManuallyDrop::new(Some(g.clone().into())),
                                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                                    maskTransform: Matrix3x2::identity(),
                                    opacity: 1.0,
                                    opacityBrush: std::mem::ManuallyDrop::new(None),
                                    layerOptions: D2D1_LAYER_OPTIONS_NONE,
                                };
                                rt.PushLayer(&ilp, img_layer.as_ref());
                                std::mem::ManuallyDrop::drop(&mut ilp.geometricMask);
                            }

                            let angle_rad = (app.ui.preview_rotation as f32).to_radians();
                            let cos_a = angle_rad.cos();
                            let sin_a = angle_rad.sin();
                            let rot = Matrix3x2 {
                                M11: cos_a,
                                M12: sin_a,
                                M21: -sin_a,
                                M22: cos_a,
                                M31: tcx - tcx * cos_a + tcy * sin_a,
                                M32: tcy - tcx * sin_a - tcy * cos_a,
                            };
                            rt.SetTransform(&rot);
                            let dest = D2D_RECT_F {
                                left: tcx - dw * 0.5,
                                top: tcy - dh * 0.5,
                                right: tcx + dw * 0.5,
                                bottom: tcy + dh * 0.5,
                            };
                            rt.DrawBitmap(
                                &bmp,
                                Some(&dest),
                                1.0,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                None,
                            );
                            rt.SetTransform(&Matrix3x2::identity());
                            if img_geom.is_some() {
                                rt.PopLayer();
                            }
                        }

                        // Subtle floating close pill at top-right (visible on hover over lightbox)
                        if app.ui.hover.is_preview() {
                            let close_rr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: px + pw - 36.0,
                                    top: py + 10.0,
                                    right: px + pw - 10.0,
                                    bottom: py + 36.0,
                                },
                                radiusX: 13.0,
                                radiusY: 13.0,
                            };
                            let pill_bg = if app.ui.hover == HoverTarget::PreviewClose {
                                make_brush(&rt, [0.06, 0.07, 0.09, 0.78])
                            } else {
                                make_brush(&rt, [0.06, 0.07, 0.09, 0.48])
                            };
                            if let Some(ref b) = pill_bg {
                                rt.FillRoundedRectangle(&close_rr, b);
                            }
                            draw_close(&rt, px + pw - 30.0, py + 16.0, &b_white, stroke);
                        }

                        // Sleek 38px bottom bar: metadata left + secondary action & Copy right
                        let pfy = py + ph - foot_h;
                        rt.DrawLine(
                            D2D_POINT_2F { x: px + 10.0, y: pfy },
                            D2D_POINT_2F { x: px + pw - 10.0, y: pfy },
                            &b_hair,
                            1.0,
                            None,
                        );
                        let mut meta = format!("{} · {}", dims_label, format_bytes(item.size_bytes));
                        let zoom_pct = (app.ui.preview_zoom * 100.0).round() as i32;
                        if zoom_pct != 100 {
                            meta.push_str(&format!(" · {zoom_pct}% 复原"));
                        }
                        if app.ui.preview_rotation != 0 {
                            meta.push_str(&format!(" · {}°", app.ui.preview_rotation));
                        }
                        draw_text(
                            &rt,
                            &d2d.font_small,
                            &meta,
                            D2D_RECT_F {
                                left: px + 12.0,
                                top: pfy + 11.0,
                                right: (px + pw - 146.0).max(px + 20.0),
                                bottom: py + ph - 6.0,
                            },
                            &b_ink3,
                        );

                        let sec_lbl = if has_ocr {
                            ZH.preview_copy_ocr
                        } else {
                            ZH.preview_save_png
                        };
                        let sec_rect = D2D_RECT_F {
                            left: px + pw - 142.0,
                            top: pfy + 7.0,
                            right: px + pw - 72.0,
                            bottom: py + ph - 7.0,
                        };
                        if app.ui.hover == HoverTarget::PreviewCopySecondary {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: sec_rect,
                                    radiusX: UiRadius::CONTROL,
                                    radiusY: UiRadius::CONTROL,
                                },
                                &b_btn_hov,
                            );
                        }
                        draw_text(&rt, &d2d.font_small_center, sec_lbl, sec_rect, &b_ink2);

                        let copy_btn = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: px + pw - 66.0,
                                top: pfy + 7.0,
                                right: px + pw - 10.0,
                                bottom: py + ph - 7.0,
                            },
                            radiusX: UiRadius::CONTROL,
                            radiusY: UiRadius::CONTROL,
                        };
                        rt.FillRoundedRectangle(&copy_btn, &b_accent);
                        draw_text(
                            &rt,
                            &d2d.font_small_center,
                            ZH.preview_copy,
                            copy_btn.rect,
                            &b_white,
                        );
                    } else {
                        // Non-image / locked preview: minimal header + clean content + concise footer
                        draw_text(
                            &rt,
                            &d2d.font_bold,
                            "预览",
                            D2D_RECT_F {
                                left: px + 16.0,
                                top: py + 14.0,
                                right: px + pw - 46.0,
                                bottom: py + 36.0,
                            },
                            &b_ink1,
                        );
                        let ph_y = py + 10.0;
                        if app.ui.hover == HoverTarget::PreviewClose {
                            draw_icon_hover_pill(&rt, px + pw - 38.0, ph_y, 28.0, &b_btn_hov);
                        }
                        draw_close(&rt, px + pw - 32.0, ph_y + 6.0, &b_ink2, stroke);

                        rt.DrawLine(
                            D2D_POINT_2F { x: px, y: py + IslandUiModel::HEADER_HEIGHT },
                            D2D_POINT_2F { x: px + pw, y: py + IslandUiModel::HEADER_HEIGHT },
                            &b_hair,
                            1.0,
                            None,
                        );

                        let smart_col = if item.item_type == ItemType::Text {
                            parse_color(&item.preview)
                        } else {
                            None
                        };

                        if locked {
                            let reveal_top = (ph * 0.45).clamp(140.0, 200.0);
                            icons::draw_item_bare_icon(
                                &rt,
                                &item,
                                px + pw * 0.5 - 8.0,
                                py + reveal_top - 64.0,
                                &b_danger,
                                stroke,
                            );
                            draw_text(
                                &rt,
                                &d2d.font_small_center,
                                ZH.preview_sensitive_hint,
                                D2D_RECT_F {
                                    left: px + 24.0,
                                    top: py + reveal_top - 36.0,
                                    right: px + pw - 24.0,
                                    bottom: py + reveal_top - 10.0,
                                },
                                &b_ink2,
                            );
                            let btn_rr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: px + pw * 0.5 - 56.0,
                                    top: py + reveal_top,
                                    right: px + pw * 0.5 + 56.0,
                                    bottom: py + reveal_top + 32.0,
                                },
                                radiusX: UiRadius::CONTROL,
                                radiusY: UiRadius::CONTROL,
                            };
                            rt.FillRoundedRectangle(
                                &btn_rr,
                                if app.ui.hover == HoverTarget::PreviewReveal {
                                    &b_btn_hov
                                } else {
                                    &b_sel
                                },
                            );
                            draw_text(
                                &rt,
                                &d2d.font_small_center,
                                ZH.preview_reveal,
                                btn_rr.rect,
                                &b_accent,
                            );
                        } else {
                            let content = app.ui.preview_text.as_deref().unwrap_or("");
                            let mut text_top = py + IslandUiModel::HEADER_HEIGHT + 14.0;
                            if let Some(col) = smart_col {
                                if let Some(b_sw) = make_brush(&rt, col.rgba_f32()) {
                                    let sw_rr = D2D1_ROUNDED_RECT {
                                        rect: D2D_RECT_F {
                                            left: px + 16.0,
                                            top: text_top,
                                            right: px + pw - 16.0,
                                            bottom: text_top + 48.0,
                                        },
                                        radiusX: UiRadius::CARD,
                                        radiusY: UiRadius::CARD,
                                    };
                                    rt.FillRoundedRectangle(&sw_rr, &b_sw);
                                    rt.DrawRoundedRectangle(&sw_rr, &b_border, 1.0, None);
                                    text_top += 60.0;
                                }
                            }
                            let is_code_like = item.item_type == ItemType::Rich
                                || item.item_type == ItemType::File
                                || smart_col.is_some()
                                || content.starts_with('{')
                                || content.starts_with('[');
                            let fmt = if is_code_like {
                                &d2d.font_mono
                            } else {
                                &d2d.font_body
                            };
                            let _ = d2d.font_body.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
                            draw_text(
                                &rt,
                                fmt,
                                content,
                                D2D_RECT_F {
                                    left: px + 16.0,
                                    top: text_top,
                                    right: px + pw - 16.0,
                                    bottom: py + ph - 52.0,
                                },
                                &b_ink1,
                            );
                            let _ = d2d.font_body.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                        }

                        // Concise Preview Footer
                        let pfy = py + ph - 44.0;
                        rt.DrawLine(
                            D2D_POINT_2F { x: px, y: pfy },
                            D2D_POINT_2F { x: px + pw, y: pfy },
                            &b_hair,
                            1.0,
                            None,
                        );
                        let secondary_lbl = match item.item_type {
                            ItemType::Link => ZH.preview_open_url,
                            ItemType::File => ZH.preview_copy_path,
                            ItemType::Text if smart_col.is_some() => ZH.preview_convert_color,
                            _ => ZH.preview_copy_text,
                        };
                        if app.ui.hover == HoverTarget::PreviewCopySecondary {
                            let sec_rr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: px + 12.0,
                                    top: pfy + 8.0,
                                    right: px + 116.0,
                                    bottom: py + ph - 8.0,
                                },
                                radiusX: UiRadius::CONTROL,
                                radiusY: UiRadius::CONTROL,
                            };
                            rt.FillRoundedRectangle(&sec_rr, &b_btn_hov);
                        }
                        draw_text(
                            &rt,
                            &d2d.font_small,
                            secondary_lbl,
                            D2D_RECT_F {
                                left: px + 18.0,
                                top: pfy + 13.0,
                                right: px + 132.0,
                                bottom: py + ph - 6.0,
                            },
                            &b_ink2,
                        );

                        let copy_btn = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: px + pw - 84.0,
                                top: pfy + 8.0,
                                right: px + pw - 14.0,
                                bottom: py + ph - 8.0,
                            },
                            radiusX: UiRadius::CONTROL,
                            radiusY: UiRadius::CONTROL,
                        };
                        rt.FillRoundedRectangle(&copy_btn, &b_accent);
                        draw_text(
                            &rt,
                            &d2d.font_small_center,
                            ZH.preview_copy,
                            copy_btn.rect,
                            &b_white,
                        );
                    }
                }

                rt.PopLayer();
            }
            rt.DrawRoundedRectangle(&prev_rr, &b_pborder, 1.0, None);
            if let Some(b_pin) = make_brush(&rt, scale_alpha(pal.island_inner_hl, prev_e)) {
                let prev_inner = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: px + 1.0,
                        top: py + 1.0,
                        right: px + pw - 1.0,
                        bottom: py + ph - 1.0,
                    },
                    radiusX: UiRadius::PANEL_INNER_HL,
                    radiusY: UiRadius::PANEL_INNER_HL,
                };
                rt.DrawRoundedRectangle(&prev_inner, &b_pin, 0.7, None);
            }
        }

        let _ = rt.EndDraw(None, None);
    }

    d2d.surface.present(app.hwnd, dst_x, dst_y);
}

unsafe fn measure_text_width(
    dwrite: &IDWriteFactory,
    fmt: &IDWriteTextFormat,
    text: &str,
    max_width: f32,
) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    with_wide_scratch(text, |wide| {
        if let Ok(layout) = dwrite.CreateTextLayout(wide, fmt, max_width, 24.0) {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut metrics).is_ok() {
                return metrics.widthIncludingTrailingWhitespace;
            }
        }
        0.0
    })
}

unsafe fn draw_text(
    rt: &ID2D1RenderTarget,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: D2D_RECT_F,
    brush: &ID2D1SolidColorBrush,
) {
    with_wide_scratch(text, |wide| {
        rt.DrawText(
            wide,
            fmt,
            &rect,
            brush,
            windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        );
    });
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_text_highlighted(
    rt: &ID2D1RenderTarget,
    dwrite: &IDWriteFactory,
    fmt: &IDWriteTextFormat,
    text: &str,
    query: &str,
    rect: D2D_RECT_F,
    base_brush: &ID2D1SolidColorBrush,
    accent_brush: &ID2D1SolidColorBrush,
) {
    let ranges = clipisland_core::file_search::highlight_match_ranges_utf16(text, query);
    if ranges.is_empty() {
        draw_text(rt, fmt, text, rect, base_brush);
        return;
    }
    let max_w = (rect.right - rect.left).max(1.0);
    let max_h = (rect.bottom - rect.top).max(1.0);
    let drawn = with_wide_scratch(text, |wide| {
        let Ok(layout) = dwrite.CreateTextLayout(wide, fmt, max_w, max_h) else {
            return false;
        };
        for (start, len) in ranges {
            if len == 0 {
                continue;
            }
            let tr = windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_RANGE {
                startPosition: start,
                length: len,
            };
            let _ = layout.SetDrawingEffect(accent_brush, tr);
            let _ = layout.SetFontWeight(
                windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT_SEMI_BOLD,
                tr,
            );
        }
        rt.DrawTextLayout(
            D2D_POINT_2F {
                x: rect.left,
                y: rect.top,
            },
            &layout,
            base_brush,
            windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
        );
        true
    });
    if !drawn {
        draw_text(rt, fmt, text, rect, base_brush);
    }
}

#[cfg(test)]
mod file_empty_card_tests {
    use super::*;

    #[test]
    fn file_empty_card_cta_fits_inside_card_for_common_sizes() {
        for ew in [320.0_f32, 520.0, 900.0] {
            for available_h in [116.0_f32, 132.0, 164.0, 200.0, 300.0] {
                let layout =
                    file_search_empty_card_layout(0.0, ew, 100.0, 100.0 + available_h, true);
                let Some(cta) = layout.cta_rect else {
                    continue;
                };
                assert!(
                    cta.left >= layout.zone_left && cta.right <= layout.zone_left + layout.zone_w,
                    "CTA must stay inside the card horizontally (ew={ew}, h={available_h})"
                );
                assert!(
                    cta.top >= layout.zone_top && cta.bottom <= layout.zone_top + layout.zone_h,
                    "CTA must stay inside the card vertically (ew={ew}, h={available_h})"
                );
                assert!(
                    layout.zone_left + layout.zone_w <= ew + 0.01,
                    "card must stay inside the panel (ew={ew})"
                );
            }
        }
    }

    #[test]
    fn file_empty_card_cta_hidden_when_height_is_tiny_or_running() {
        let tiny = file_search_empty_card_layout(0.0, 520.0, 100.0, 180.0, true);
        assert!(tiny.cta_rect.is_none());

        let running = file_search_empty_card_layout(0.0, 520.0, 100.0, 280.0, false);
        assert!(running.cta_rect.is_none());
        assert!(running.show_desc);
    }

    #[test]
    fn file_empty_card_uses_compact_spacing_in_short_content_area() {
        let layout = file_search_empty_card_layout(0.0, 900.0, 100.0, 280.0, true);
        assert!(layout.icon_size < 48.0);
        assert!(layout.show_desc);
        assert!(layout.cta_rect.is_some());
    }

    #[test]
    fn file_search_history_keeps_latest_five_unique_queries() {
        let mut history = Vec::new();
        for query in ["合同", "PDF", "合同", "  d:\\ ", "", "截图", "发票", "报表", "总结"] {
            push_file_search_history(&mut history, query);
        }
        assert_eq!(history, vec!["总结", "报表", "发票", "截图", "d:\\"]);
    }

    #[test]
    fn file_search_history_load_preserves_newest_first_order() {
        let items = vec![
            "总结".to_string(),
            "报表".to_string(),
            "总结".to_string(),
            String::new(),
            " 发票 ".to_string(),
        ];
        assert_eq!(
            normalize_file_search_history(items),
            vec!["总结", "报表", "发票"]
        );
    }
}
