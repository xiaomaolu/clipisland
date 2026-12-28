//! Desktop Smart Organizer Zones ("桌面智能分区") — Win32 + Direct2D desktop-layer organizer.
//!
//! Architecture:
//! - Zero-injection virtual organizer: monitors `FOLDERID_Desktop` (OneDrive-compatible) and
//!   `FOLDERID_PublicDesktop` via overlapped `ReadDirectoryChangesW` (zero polling, 0% idle CPU).
//! - Classifies desktop items into customizable zones (`Apps`, `Docs`, `Media`, `Other`, `Custom`)
//!   without moving user files on disk, while honoring persistent per-file `manual_overrides`.
//! - Renders per-pixel-alpha Direct2D zone windows on the desktop layer with roll-up ("卷帘折叠"),
//!   hover-peek, 12px magnetic snapping, native Windows Shell icons (`SHGetFileInfoW`), OLE drag-out
//!   and drop-in, and safe idempotent native desktop icon hiding with guaranteed restore on exit.

use crate::kubai_icons::KubaiIcon;
use crate::platform_win::drag_drop::{
    self, DragPayload, DropEvent,
};
use crate::platform_win::icons as d2d_icons;
use crate::platform_win::island_window;
use crate::platform_win::layered_surface::{LayeredD2dSurface, ShadowSpec};
use crate::platform_win::typography::{with_wide_scratch, TypographyContext};
use crate::ui_model::{ThemePalette, UiRadius};
use clipisland_core::config::{AppConfig, ThemeMode};
use clipisland_core::desktop_zones::{
    group_entries_by_zone, scan_desktop_dirs, DesktopEntry, DesktopZoneConfig, DesktopZonesConfig,
    ZoneRule, ZONE_HEADER_HEIGHT, ZONE_MAX_HEIGHT, ZONE_MAX_WIDTH, ZONE_MIN_HEIGHT,
    ZONE_MIN_WIDTH,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
    D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1RenderTarget, ID2D1SolidColorBrush,
    ID2D1StrokeStyle, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
    D2D1_DASH_STYLE_DASH, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, MonitorFromPoint,
    GetMonitorInfoW, ScreenToClient, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED,
    FILE_FLAGS_AND_ATTRIBUTES, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, INFINITE,
};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_PublicDesktop, SHGetFileInfoW, SHGetKnownFolderPath,
    KF_FLAG_DEFAULT, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow, FindWindowExW, FindWindowW, GetCursorPos, GetIconInfo, GetWindowLongPtrW,
    HWND_BOTTOM, HWND_NOTOPMOST, IDC_ARROW, IDC_HAND, IDC_SIZEALL, IDC_SIZENWSE,
    IsWindowVisible, KillTimer, LoadCursorW, LoadIconW, MA_NOACTIVATE, MF_SEPARATOR, MF_STRING,
    PostMessageW, RegisterClassW, SendMessageW, SetCursor, SetForegroundWindow, SetTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TrackPopupMenu, CS_DBLCLKS, GWLP_USERDATA,
    ICONINFO, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_SHOWNOACTIVATE, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_APP, WM_CAPTURECHANGED, WM_COMMAND, WM_DESTROY, WM_DPICHANGED,
    WM_ERASEBKGND, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

pub const WM_DESKTOP_ZONES_UPDATED: u32 = WM_APP + 27;

const ZONE_CLASS: PCWSTR = w!("ClipIslandDesktopZoneClass");
const TIMER_ZORDER: usize = 0x61;

const SHADOW_PAD_X: f32 = 24.0;
const SHADOW_PAD_TOP: f32 = 12.0;
const SHADOW_PAD_BOTTOM: f32 = 30.0;

const CELL_W: f32 = 76.0;
const CELL_H: f32 = 80.0;
const CELL_GAP: f32 = 6.0;
const GRID_PAD_X: f32 = 10.0;
const GRID_TOP: f32 = ZONE_HEADER_HEIGHT + 6.0;
const RESIZE_GRIP: f32 = 16.0;
const SNAP_THRESHOLD_PX: i32 = 12;

const MENU_ITEM_OPEN: usize = 0x201;
const MENU_ITEM_SEND_SHELF: usize = 0x202;
const MENU_ITEM_REVEAL: usize = 0x203;
const MENU_ITEM_RECYCLE: usize = 0x204;
const MENU_ITEM_CLEAR_OVERRIDE: usize = 0x205;
const MENU_MOVE_ZONE_BASE: usize = 0x300;

const MENU_ZONE_TOGGLE_ROLLUP: usize = 0x220;
const MENU_ZONE_REFRESH: usize = 0x221;
const MENU_ZONE_RESET_LAYOUT: usize = 0x222;
const MENU_ZONE_RESTORE_ICONS: usize = 0x223;
const MENU_ZONE_SETTINGS: usize = 0x224;

static NATIVE_ICONS_HIDDEN_BY_US: AtomicBool = AtomicBool::new(false);

struct ZoneSurface {
    factory: ID2D1Factory,
    typo: TypographyContext,
    surface: LayeredD2dSurface,
    round_stroke: Option<ID2D1StrokeStyle>,
    last_size: (i32, i32),
    icon_cache: HashMap<PathBuf, Option<ID2D1Bitmap>>,
}

unsafe fn attach_ellipsis(typo: &TypographyContext, fmt: &IDWriteTextFormat) {
    if let Ok(sign) = typo.dwrite.CreateEllipsisTrimmingSign(fmt) {
        let trimming = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        let _ = fmt.SetTrimming(&trimming, &sign);
    }
}

unsafe fn draw_text_trimmed(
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
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    });
}

unsafe fn draw_kubai_rect(
    rt: &ID2D1RenderTarget,
    icon: KubaiIcon,
    rect: D2D_RECT_F,
    rgba: [f32; 4],
    stroke: Option<&ID2D1StrokeStyle>,
) {
    if let Ok(brush) = rt.CreateSolidColorBrush(&solid(rgba), None) {
        let size = (rect.right - rect.left).min(rect.bottom - rect.top).max(1.0);
        d2d_icons::draw_kubai_icon(rt, icon, rect.left, rect.top, size, &brush, stroke, false);
    }
}

#[derive(Clone, Copy)]
enum ZoneDragKind {
    Move,
    Resize,
    ItemDrag {
        item_idx: usize,
        start_x: f32,
        start_y: f32,
    },
}

struct ZoneDragState {
    kind: ZoneDragKind,
    start_cursor: POINT,
    start_cfg: DesktopZoneConfig,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ZoneHover {
    None,
    RollupBtn,
    ResizeGrip,
    Item(usize),
}

struct ZoneCtx {
    id: String,
    hwnd: HWND,
    cfg: DesktopZoneConfig,
    entries: Vec<DesktopEntry>,
    dark_mode: bool,
    low_power: bool,
    hover_peek_enabled: bool,
    dpi: f32,
    surface: Option<ZoneSurface>,
    drag: Option<ZoneDragState>,
    hover: ZoneHover,
    scroll_row: usize,
    peek_open: bool,
    mouse_tracked: bool,
    drop_hover: bool,
    rendered: bool,
    shown: bool,
    zorder_applied: bool,
    timer_on: bool,
}

struct ZoneEntry {
    id: String,
    hwnd: HWND,
}

struct DesktopDirWatcher {
    stop_flag: Arc<AtomicBool>,
    stop_event: usize,
    handle: Option<JoinHandle<()>>,
}

impl DesktopDirWatcher {
    fn start(owner: HWND, dirs: Vec<PathBuf>) -> Option<Self> {
        if dirs.is_empty() {
            return None;
        }
        let stop_event = unsafe { CreateEventW(None, true, false, None).ok()? };
        let stop_event_raw = stop_event.0 as usize;
        let owner_raw = owner.0 as usize;
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_flag_bg = stop_flag.clone();

        let handle = thread::Builder::new()
            .name("clipisland-desktop-watch".into())
            .spawn(move || {
                run_desktop_watcher(owner_raw, dirs, stop_event_raw, stop_flag_bg);
            })
            .ok()?;

        Some(Self {
            stop_flag,
            stop_event: stop_event_raw,
            handle: Some(handle),
        })
    }

    fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        unsafe {
            let _ = SetEvent(HANDLE(self.stop_event as *mut c_void));
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        unsafe {
            let _ = CloseHandle(HANDLE(self.stop_event as *mut c_void));
        }
    }
}

impl Drop for DesktopDirWatcher {
    fn drop(&mut self) {
        if self.handle.is_some() {
            self.stop();
        }
    }
}

struct DirWatchSlot {
    dir_handle: HANDLE,
    event: HANDLE,
    overlapped: Box<OVERLAPPED>,
    buffer: Vec<u8>,
}

fn arm_dir_watch(slot: &mut DirWatchSlot) -> bool {
    unsafe {
        let _ = ResetEvent(slot.event);
        *slot.overlapped = OVERLAPPED {
            hEvent: slot.event,
            ..Default::default()
        };
        let mut bytes_returned = 0u32;
        ReadDirectoryChangesW(
            slot.dir_handle,
            slot.buffer.as_mut_ptr() as *mut c_void,
            slot.buffer.len() as u32,
            false,
            FILE_NOTIFY_CHANGE_FILE_NAME
                | FILE_NOTIFY_CHANGE_DIR_NAME
                | FILE_NOTIFY_CHANGE_LAST_WRITE,
            Some(&mut bytes_returned),
            Some(slot.overlapped.as_mut() as *mut OVERLAPPED),
            None,
        )
        .is_ok()
    }
}

fn run_desktop_watcher(
    owner_raw: usize,
    dirs: Vec<PathBuf>,
    stop_event_raw: usize,
    stop_flag: Arc<AtomicBool>,
) {
    let stop_event = HANDLE(stop_event_raw as *mut c_void);
    let mut slots: Vec<DirWatchSlot> = Vec::new();

    for dir in dirs {
        let wide: Vec<u16> = OsStr::new(&dir)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let Ok(dir_handle) = (unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                None,
            )
        }) else {
            continue;
        };
        let Ok(event) = (unsafe { CreateEventW(None, true, false, None) }) else {
            unsafe {
                let _ = CloseHandle(dir_handle);
            }
            continue;
        };
        let mut slot = DirWatchSlot {
            dir_handle,
            event,
            overlapped: Box::new(OVERLAPPED::default()),
            buffer: vec![0u8; 8192],
        };
        if arm_dir_watch(&mut slot) {
            slots.push(slot);
        } else {
            unsafe {
                let _ = CloseHandle(slot.event);
                let _ = CloseHandle(slot.dir_handle);
            }
        }
    }

    if slots.is_empty() {
        return;
    }

    let mut wait_handles: Vec<HANDLE> = Vec::with_capacity(slots.len() + 1);
    wait_handles.push(stop_event);
    for s in &slots {
        wait_handles.push(s.event);
    }

    let mut pending_notify_since: Option<Instant> = None;

    while !stop_flag.load(Ordering::Relaxed) {
        let timeout_ms = match pending_notify_since {
            Some(since) => {
                let elapsed = since.elapsed();
                if elapsed >= Duration::from_millis(180) {
                    pending_notify_since = None;
                    unsafe {
                        let _ = PostMessageW(
                            HWND(owner_raw as *mut c_void),
                            WM_DESKTOP_ZONES_UPDATED,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                    INFINITE
                } else {
                    (180u64.saturating_sub(elapsed.as_millis() as u64)).max(10) as u32
                }
            }
            None => INFINITE,
        };

        let res = unsafe { WaitForMultipleObjects(&wait_handles, false, timeout_ms) };
        if res == WAIT_OBJECT_0 {
            break;
        }
        let idx_offset = res.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
        if idx_offset >= 1 && idx_offset <= slots.len() {
            let slot = &mut slots[idx_offset - 1];
            let mut bytes = 0u32;
            unsafe {
                let _ = GetOverlappedResult(
                    slot.dir_handle,
                    slot.overlapped.as_ref() as *const OVERLAPPED,
                    &mut bytes,
                    false,
                );
            }
            let _ = arm_dir_watch(slot);
            pending_notify_since = Some(Instant::now());
        } else if let Some(since) = pending_notify_since {
            if since.elapsed() >= Duration::from_millis(180) {
                pending_notify_since = None;
                unsafe {
                    let _ = PostMessageW(
                        HWND(owner_raw as *mut c_void),
                        WM_DESKTOP_ZONES_UPDATED,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }
    }

    for slot in slots {
        unsafe {
            let _ = CancelIoEx(slot.dir_handle, None);
            let _ = CloseHandle(slot.event);
            let _ = CloseHandle(slot.dir_handle);
        }
    }
}

struct ZoneManager {
    owner: Option<HWND>,
    user_desktop: Option<PathBuf>,
    public_desktop: Option<PathBuf>,
    windows: Vec<ZoneEntry>,
    watcher: Option<DesktopDirWatcher>,
    known_keys: Option<HashSet<String>>,
    all_entries: Vec<DesktopEntry>,
    last_cfg: DesktopZonesConfig,
    dark_mode: bool,
    low_power: bool,
}

impl ZoneManager {
    fn new() -> Self {
        Self {
            owner: None,
            user_desktop: None,
            public_desktop: None,
            windows: Vec::new(),
            watcher: None,
            known_keys: None,
            all_entries: Vec::new(),
            last_cfg: DesktopZonesConfig {
                enabled: false,
                hide_native_icons: false,
                hover_peek_rolled_up: true,
                zones: Vec::new(),
                manual_overrides: HashMap::new(),
            },
            dark_mode: false,
            low_power: false,
        }
    }
}

thread_local! {
    static MANAGER: RefCell<ZoneManager> = RefCell::new(ZoneManager::new());
}

/// Resolves Windows Desktop (`FOLDERID_Desktop`, OneDrive-safe) and Public Desktop folders.
pub fn resolve_desktop_dirs() -> (Option<PathBuf>, Option<PathBuf>) {
    let user = unsafe {
        SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None)
            .ok()
            .and_then(|pw| {
                let s = pw.to_string().ok();
                CoTaskMemFree(Some(pw.0 as *const c_void));
                s.map(PathBuf::from)
            })
    }
    .or_else(|| {
        std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Desktop"))
    });

    let public = unsafe {
        SHGetKnownFolderPath(&FOLDERID_PublicDesktop, KF_FLAG_DEFAULT, None)
            .ok()
            .and_then(|pw| {
                let s = pw.to_string().ok();
                CoTaskMemFree(Some(pw.0 as *const c_void));
                s.map(PathBuf::from)
            })
    };

    (user, public)
}

/// Finds the Windows Explorer desktop icon view (`SHELLDLL_DefView`) and its `SysListView32` child.
unsafe fn find_desktop_defview_and_listview() -> Option<(HWND, HWND)> {
    if let Ok(progman) = FindWindowW(w!("Progman"), PCWSTR::null()) {
        if let Ok(defview) = FindWindowExW(Some(&progman), None, w!("SHELLDLL_DefView"), PCWSTR::null()) {
            if !defview.is_invalid() {
                if let Ok(lv) = FindWindowExW(Some(&defview), None, w!("SysListView32"), PCWSTR::null()) {
                    if !lv.is_invalid() {
                        return Some((defview, lv));
                    }
                }
            }
        }
    }
    let mut worker = HWND::default();
    loop {
        match FindWindowExW(None, Some(&worker), w!("WorkerW"), PCWSTR::null()) {
            Ok(next) if !next.is_invalid() => {
                worker = next;
                if let Ok(defview) =
                    FindWindowExW(Some(&worker), None, w!("SHELLDLL_DefView"), PCWSTR::null())
                {
                    if !defview.is_invalid() {
                        if let Ok(lv) =
                            FindWindowExW(Some(&defview), None, w!("SysListView32"), PCWSTR::null())
                        {
                            if !lv.is_invalid() {
                                return Some((defview, lv));
                            }
                        }
                    }
                }
            }
            _ => break,
        }
    }
    None
}

/// Safely and idempotently toggles Windows' built-in desktop icons without DLL injection.
/// Only sends `WM_COMMAND 0x7402` when current `SysListView32` visibility differs from `visible`.
pub fn set_native_desktop_icons_visible(visible: bool) {
    unsafe {
        if let Some((defview, listview)) = find_desktop_defview_and_listview() {
            let currently_visible = IsWindowVisible(listview).as_bool();
            if currently_visible != visible {
                let _ = SendMessageW(defview, WM_COMMAND, WPARAM(0x7402), LPARAM(0));
            }
            NATIVE_ICONS_HIDDEN_BY_US.store(!visible, Ordering::SeqCst);
        }
    }
}

/// Emergency/explicit restore of Windows native desktop icons.
pub fn force_restore_native_desktop_icons() {
    set_native_desktop_icons_visible(true);
}

fn is_dark_theme(app: &AppConfig) -> bool {
    match app.appearance.theme {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => false,
    }
}

/// Initializes desktop organizer manager and syncs with `app.desktop_zones`.
pub fn init(owner: HWND, app: &AppConfig) {
    let (user_dir, public_dir) = resolve_desktop_dirs();
    MANAGER.with(|cell| {
        let mut mgr = cell.borrow_mut();
        mgr.owner = Some(owner);
        mgr.user_desktop = user_dir;
        mgr.public_desktop = public_dir;
    });
    sync(app);
}

/// Synchronizes desktop zone windows, directory watcher, and native desktop icon visibility.
pub fn sync(app: &AppConfig) {
    let dark_mode = is_dark_theme(app);
    let low_power = app.performance.low_power;
    let cfg = app.desktop_zones.clone();

    let _ = MANAGER.try_with(|cell| {
        let Ok(mut mgr) = cell.try_borrow_mut() else {
            return;
        };
        let Some(owner) = mgr.owner else {
            return;
        };
        mgr.dark_mode = dark_mode;
        mgr.low_power = low_power;
        mgr.last_cfg = cfg.clone();

        if !cfg.enabled {
            if let Some(mut w) = mgr.watcher.take() {
                w.stop();
            }
            let stale: Vec<HWND> = mgr.windows.drain(..).map(|e| e.hwnd).collect();
            for hwnd in stale {
                unsafe {
                    drag_drop::revoke_file_drop_target(hwnd);
                    let _ = DestroyWindow(hwnd);
                }
            }
            if NATIVE_ICONS_HIDDEN_BY_US.load(Ordering::SeqCst) {
                set_native_desktop_icons_visible(true);
            }
            return;
        }

        // Start zero-polling desktop watcher if not already running.
        if mgr.watcher.is_none() {
            let mut dirs = Vec::new();
            if let Some(ref d) = mgr.user_desktop {
                dirs.push(d.clone());
            }
            if let Some(ref d) = mgr.public_desktop {
                if !dirs.iter().any(|x| x == d) {
                    dirs.push(d.clone());
                }
            }
            mgr.watcher = DesktopDirWatcher::start(owner, dirs);
        }

        // Sync native desktop icon visibility (always safe & idempotent).
        if cfg.hide_native_icons {
            set_native_desktop_icons_visible(false);
        } else if NATIVE_ICONS_HIDDEN_BY_US.load(Ordering::SeqCst) {
            set_native_desktop_icons_visible(true);
        }

        // Scan desktop if we haven't scanned yet.
        if mgr.known_keys.is_none() {
            let scanned = scan_desktop_dirs(
                mgr.user_desktop.as_deref(),
                mgr.public_desktop.as_deref(),
                None,
            );
            mgr.known_keys = Some(scanned.iter().map(|e| e.override_key()).collect());
            mgr.all_entries = scanned;
        }

        let grouped =
            group_entries_by_zone(&mgr.all_entries, &cfg.zones, &cfg.manual_overrides);

        // Remove stale zone windows.
        let keep: Vec<&str> = cfg.zones.iter().map(|z| z.id.as_str()).collect();
        let mut removed = Vec::new();
        mgr.windows.retain(|e| {
            if keep.iter().any(|id| *id == e.id) {
                true
            } else {
                removed.push(e.hwnd);
                false
            }
        });
        for hwnd in removed {
            unsafe {
                drag_drop::revoke_file_drop_target(hwnd);
                let _ = DestroyWindow(hwnd);
            }
        }

        // Create or update each zone window.
        for zone in &cfg.zones {
            let zone_entries = grouped.get(&zone.id).cloned().unwrap_or_default();
            if let Some(existing) = mgr.windows.iter().find(|e| e.id == zone.id) {
                unsafe {
                    if let Some(ctx) = ctx_mut(existing.hwnd) {
                        ctx.apply(
                            zone,
                            zone_entries,
                            dark_mode,
                            low_power,
                            cfg.hover_peek_rolled_up,
                        );
                    }
                }
            } else if let Some(hwnd) = unsafe {
                create_zone_window(
                    zone,
                    zone_entries,
                    dark_mode,
                    low_power,
                    cfg.hover_peek_rolled_up,
                )
            } {
                mgr.windows.push(ZoneEntry {
                    id: zone.id.clone(),
                    hwnd,
                });
            }
        }
    });
}

/// Rescans Desktop & Public Desktop directories (called on `WM_DESKTOP_ZONES_UPDATED` or manual refresh).
pub fn refresh_now() {
    let _ = MANAGER.try_with(|cell| {
        let Ok(mut mgr) = cell.try_borrow_mut() else {
            return;
        };
        if !mgr.last_cfg.enabled {
            return;
        }
        let scanned = scan_desktop_dirs(
            mgr.user_desktop.as_deref(),
            mgr.public_desktop.as_deref(),
            mgr.known_keys.as_ref(),
        );
        // Update known keys to union of previous + current so subsequent edits don't lose track,
        // while newly added items keep their `is_new` highlight on this scan!
        let current_keys: HashSet<String> = scanned.iter().map(|e| e.override_key()).collect();
        mgr.known_keys = Some(current_keys);
        mgr.all_entries = scanned;

        let grouped = group_entries_by_zone(
            &mgr.all_entries,
            &mgr.last_cfg.zones,
            &mgr.last_cfg.manual_overrides,
        );
        let dark_mode = mgr.dark_mode;
        let low_power = mgr.low_power;
        let hover_peek = mgr.last_cfg.hover_peek_rolled_up;

        for entry in &mgr.windows {
            if let Some(zone_cfg) = mgr.last_cfg.zones.iter().find(|z| z.id == entry.id) {
                let items = grouped.get(&entry.id).cloned().unwrap_or_default();
                unsafe {
                    if let Some(ctx) = ctx_mut(entry.hwnd) {
                        ctx.apply(zone_cfg, items, dark_mode, low_power, hover_peek);
                    }
                }
            }
        }
    });
}

/// Gracefully shuts down all desktop organizer windows, stops the watcher, and ALWAYS restores native desktop icons.
pub fn shutdown() {
    if NATIVE_ICONS_HIDDEN_BY_US.load(Ordering::SeqCst) {
        set_native_desktop_icons_visible(true);
    }
    let _ = MANAGER.try_with(|cell| {
        if let Ok(mut mgr) = cell.try_borrow_mut() {
            mgr.owner = None;
            if let Some(mut w) = mgr.watcher.take() {
                w.stop();
            }
            let stale: Vec<HWND> = mgr.windows.drain(..).map(|e| e.hwnd).collect();
            for hwnd in stale {
                unsafe {
                    drag_drop::revoke_file_drop_target(hwnd);
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
    });
}

fn is_path_on_desktop(path: &Path) -> bool {
    let parent = match path.parent() {
        Some(p) => p,
        None => return false,
    };
    MANAGER.with(|cell| {
        let Ok(mgr) = cell.try_borrow() else {
            return false;
        };
        let eq_ci = |a: &Path, b: &Path| {
            a.to_string_lossy()
                .trim_end_matches(['\\', '/'])
                .eq_ignore_ascii_case(b.to_string_lossy().trim_end_matches(['\\', '/']))
        };
        mgr.user_desktop.as_deref().is_some_and(|d| eq_ci(parent, d))
            || mgr
                .public_desktop
                .as_deref()
                .is_some_and(|d| eq_ci(parent, d))
    })
}

fn copy_external_file_to_desktop(src: &Path) -> Option<String> {
    let user_desktop = MANAGER.with(|cell| cell.try_borrow().ok().and_then(|m| m.user_desktop.clone()))?;
    let file_name = src.file_name()?.to_string_lossy().to_string();
    if file_name.is_empty() {
        return None;
    }
    let mut dst = user_desktop.join(&file_name);
    if dst.exists() {
        let stem = src
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| file_name.clone());
        let ext = src.extension().map(|e| e.to_string_lossy().to_string());
        for idx in 1..100 {
            let candidate_name = match &ext {
                Some(e) if !e.is_empty() => format!("{stem} ({idx}).{e}"),
                _ => format!("{stem} ({idx})"),
            };
            let candidate = user_desktop.join(&candidate_name);
            if !candidate.exists() {
                dst = candidate;
                break;
            }
        }
    }
    if src.is_file() {
        std::fs::copy(src, &dst).ok()?;
        dst.file_name().map(|s| s.to_string_lossy().to_string())
    } else {
        None
    }
}

fn handle_zone_drop(zone_id: &str, paths: Vec<PathBuf>) {
    let mut overrides: Vec<(String, String)> = Vec::new();
    for path in paths {
        if is_path_on_desktop(&path) {
            if let Some(name) = path.file_name() {
                overrides.push((name.to_string_lossy().to_ascii_lowercase(), zone_id.to_string()));
            }
        } else if let Some(copied_name) = copy_external_file_to_desktop(&path) {
            overrides.push((copied_name.to_ascii_lowercase(), zone_id.to_string()));
        }
    }
    if !overrides.is_empty() {
        island_window::set_desktop_zone_overrides(overrides);
        refresh_now();
    }
}

fn sibling_zone_rects(exclude_id: &str) -> Vec<(i32, i32, i32, i32)> {
    MANAGER.with(|cell| {
        let Ok(mgr) = cell.try_borrow() else {
            return Vec::new();
        };
        mgr.last_cfg
            .zones
            .iter()
            .filter(|z| z.id != exclude_id)
            .map(|z| {
                let h = if z.rolled_up {
                    ZONE_HEADER_HEIGHT as i32
                } else {
                    z.height
                };
                (z.x, z.y, z.x + z.width, z.y + h)
            })
            .collect()
    })
}

fn snap_zone_position(
    zone_id: &str,
    mut x: i32,
    mut y: i32,
    w_px: i32,
    h_px: i32,
    dpi: f32,
) -> (i32, i32) {
    let snap = (SNAP_THRESHOLD_PX as f32 * dpi).round() as i32;
    let gap = (12.0 * dpi).round() as i32;

    // Snap to monitor work area edges
    unsafe {
        let mon = MonitorFromPoint(POINT { x: x + w_px / 2, y: y + h_px / 2 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            let wa: RECT = mi.rcWork;
            if (x - (wa.left + gap)).abs() <= snap {
                x = wa.left + gap;
            } else if ((x + w_px) - (wa.right - gap)).abs() <= snap {
                x = wa.right - gap - w_px;
            }
            if (y - (wa.top + gap)).abs() <= snap {
                y = wa.top + gap;
            } else if ((y + h_px) - (wa.bottom - gap)).abs() <= snap {
                y = wa.bottom - gap - h_px;
            }
        }
    }

    // Snap to sibling zone edges
    for (sl, st, sr, sb) in sibling_zone_rects(zone_id) {
        let sr_px = sl + ((sr - sl) as f32 * dpi).round() as i32;
        let sb_px = st + ((sb - st) as f32 * dpi).round() as i32;
        if (x - sl).abs() <= snap {
            x = sl;
        } else if (x - (sr_px + gap)).abs() <= snap {
            x = sr_px + gap;
        } else if ((x + w_px) - (sl - gap)).abs() <= snap {
            x = sl - gap - w_px;
        }
        if (y - st).abs() <= snap {
            y = st;
        } else if (y - (sb_px + gap)).abs() <= snap {
            y = sb_px + gap;
        } else if ((y + h_px) - (st - gap)).abs() <= snap {
            y = st - gap - h_px;
        }
    }

    (x, y)
}

unsafe fn ctx_mut(hwnd: HWND) -> Option<&'static mut ZoneCtx> {
    if hwnd.is_invalid() {
        return None;
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ZoneCtx;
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

fn solid(rgba: [f32; 4]) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: rgba[0],
        g: rgba[1],
        b: rgba[2],
        a: rgba[3],
    }
}

/// Extracts a 32-bit premultiplied BGRA bitmap from Windows Shell for any file/shortcut/folder.
fn extract_shell_icon_bgra(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
    let wide: Vec<u16> = OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let mut sfi = SHFILEINFOW::default();
        let ok = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if ok == 0 || sfi.hIcon.is_invalid() {
            return None;
        }
        let mut info = ICONINFO::default();
        let got_info = GetIconInfo(sfi.hIcon, &mut info).is_ok();
        let result = if got_info && !info.hbmColor.is_invalid() {
            let mut bm = BITMAP::default();
            let got_obj = GetObjectW(
                HGDIOBJ(info.hbmColor.0),
                std::mem::size_of::<BITMAP>() as i32,
                Some(&mut bm as *mut BITMAP as *mut c_void),
            );
            if got_obj > 0 && bm.bmWidth > 0 && bm.bmHeight > 0 {
                let w = bm.bmWidth as u32;
                let h = bm.bmHeight as u32;
                let hdc = CreateCompatibleDC(None);
                let mut bgra = vec![0u8; (w * h * 4) as usize];
                let mut bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w as i32,
                        biHeight: -(h as i32), // top-down
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let rows = GetDIBits(
                    hdc,
                    info.hbmColor,
                    0,
                    h,
                    Some(bgra.as_mut_ptr() as *mut c_void),
                    &mut bmi,
                    DIB_RGB_COLORS,
                );
                if rows > 0 {
                    // Handle legacy icons without an alpha channel via the 1-bit mask bitmap.
                    let all_zero_alpha = bgra.chunks_exact(4).all(|px| px[3] == 0);
                    if all_zero_alpha && !info.hbmMask.is_invalid() {
                        let mut mask_bgra = vec![0u8; (w * h * 4) as usize];
                        let mask_rows = GetDIBits(
                            hdc,
                            info.hbmMask,
                            0,
                            h,
                            Some(mask_bgra.as_mut_ptr() as *mut c_void),
                            &mut bmi,
                            DIB_RGB_COLORS,
                        );
                        if mask_rows > 0 {
                            for (dst, m) in bgra.chunks_exact_mut(4).zip(mask_bgra.chunks_exact(4)) {
                                dst[3] = if m[0] == 0 { 255 } else { 0 };
                            }
                        } else {
                            for dst in bgra.chunks_exact_mut(4) {
                                dst[3] = 255;
                            }
                        }
                    }
                    // Premultiply RGB by alpha for Direct2D `D2D1_ALPHA_MODE_PREMULTIPLIED`.
                    for px in bgra.chunks_exact_mut(4) {
                        let a = px[3] as u32;
                        px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
                        px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
                        px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
                    }
                    let _ = DeleteDC(hdc);
                    Some((w, h, bgra))
                } else {
                    let _ = DeleteDC(hdc);
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        if !info.hbmColor.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(info.hbmColor.0));
        }
        if !info.hbmMask.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(info.hbmMask.0));
        }
        let _ = DestroyIcon(sfi.hIcon);
        result
    }
}

impl ZoneCtx {
    fn is_collapsed_visual(&self) -> bool {
        self.cfg.rolled_up && !self.peek_open
    }

    fn effective_height_dip(&self) -> f32 {
        if self.is_collapsed_visual() {
            ZONE_HEADER_HEIGHT
        } else {
            self.cfg.height as f32
        }
    }

    fn surface_dims_px(&self) -> (i32, i32) {
        let card_w = (self.cfg.width as f32 * self.dpi).round() as i32;
        let card_h = (self.effective_height_dip() * self.dpi).round() as i32;
        let pad_x = (SHADOW_PAD_X * self.dpi).round() as i32;
        let pad_y = ((SHADOW_PAD_TOP + SHADOW_PAD_BOTTOM) * self.dpi).round() as i32;
        (card_w + pad_x * 2, card_h + pad_y)
    }

    fn dst_px(&self) -> (i32, i32) {
        let off_x = (SHADOW_PAD_X * self.dpi).round() as i32;
        let off_y = (SHADOW_PAD_TOP * self.dpi).round() as i32;
        (self.cfg.x - off_x, self.cfg.y - off_y)
    }

    fn grid_metrics(&self) -> (usize, usize, f32) {
        let inner_w = (self.cfg.width as f32 - GRID_PAD_X * 2.0).max(CELL_W);
        let cols = (((inner_w + CELL_GAP) / (CELL_W + CELL_GAP)).floor() as usize).max(1);
        let body_h = (self.cfg.height as f32 - GRID_TOP - 10.0).max(CELL_H);
        let vis_rows = (((body_h + CELL_GAP) / (CELL_H + CELL_GAP)).floor() as usize).max(1);
        let used_w = cols as f32 * CELL_W + (cols.saturating_sub(1)) as f32 * CELL_GAP;
        let left_margin = GRID_PAD_X + ((inner_w - used_w) * 0.5).max(0.0);
        (cols, vis_rows, left_margin)
    }

    fn max_scroll_row(&self) -> usize {
        let (cols, vis_rows, _) = self.grid_metrics();
        let total_rows = self.entries.len().div_ceil(cols);
        total_rows.saturating_sub(vis_rows)
    }

    fn clamp_scroll(&mut self) {
        self.scroll_row = self.scroll_row.min(self.max_scroll_row());
    }

    fn ensure_surface(&mut self) {
        if self.surface.is_some() {
            return;
        }
        let (w, h) = self.surface_dims_px();
        let created = (|| -> windows::core::Result<ZoneSurface> {
            let factory: ID2D1Factory =
                unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }?;
            let typo = TypographyContext::shared()?;
            let round_stroke = d2d_icons::create_round_stroke_style(&factory);
            let surface = LayeredD2dSurface::new(&factory, w.max(1), h.max(1))?;
            Ok(ZoneSurface {
                factory,
                typo,
                surface,
                round_stroke,
                last_size: (w.max(1), h.max(1)),
                icon_cache: HashMap::new(),
            })
        })();
        self.surface = created.ok();
    }

    fn apply(
        &mut self,
        cfg: &DesktopZoneConfig,
        entries: Vec<DesktopEntry>,
        dark_mode: bool,
        low_power: bool,
        hover_peek_enabled: bool,
    ) {
        let changed = self.cfg != *cfg
            || self.entries != entries
            || self.dark_mode != dark_mode
            || self.low_power != low_power
            || self.hover_peek_enabled != hover_peek_enabled;
        self.cfg = cfg.clone();
        self.entries = entries;
        self.dark_mode = dark_mode;
        self.low_power = low_power;
        self.hover_peek_enabled = hover_peek_enabled;
        if !self.cfg.rolled_up {
            self.peek_open = false;
        }
        self.clamp_scroll();
        let dpi = scale_of(self.hwnd);
        let dpi_changed = (dpi - self.dpi).abs() > 0.001;
        self.dpi = dpi;

        if changed || dpi_changed || !self.rendered {
            self.render();
        }
        if !self.shown {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            self.shown = true;
            self.zorder_applied = false;
        }
        if !self.zorder_applied {
            self.apply_desktop_zorder();
            self.zorder_applied = true;
        }
        if !self.timer_on {
            unsafe {
                let _ = SetTimer(self.hwnd, TIMER_ZORDER, 2500, None);
            }
            self.timer_on = true;
        }
    }

    fn apply_desktop_zorder(&self) {
        unsafe {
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

    fn zone_icon(&self) -> KubaiIcon {
        match self.cfg.rule {
            ZoneRule::Apps => KubaiIcon::LayoutPanelTop,
            ZoneRule::Docs => KubaiIcon::FileText,
            ZoneRule::Media => KubaiIcon::Image,
            ZoneRule::Other | ZoneRule::Custom { .. } => KubaiIcon::Folder,
        }
    }

    fn hit_test(&self, client_x_px: f32, client_y_px: f32) -> ZoneHover {
        let lx = client_x_px / self.dpi - SHADOW_PAD_X;
        let ly = client_y_px / self.dpi - SHADOW_PAD_TOP;
        let w = self.cfg.width as f32;
        let h = self.effective_height_dip();
        if lx < 0.0 || ly < 0.0 || lx > w || ly > h {
            return ZoneHover::None;
        }
        if ly <= ZONE_HEADER_HEIGHT {
            if lx >= w - 32.0 && lx <= w - 6.0 && ly >= 5.0 && ly <= ZONE_HEADER_HEIGHT - 5.0 {
                return ZoneHover::RollupBtn;
            }
            return ZoneHover::None;
        }
        if !self.is_collapsed_visual() && lx >= w - RESIZE_GRIP && ly >= h - RESIZE_GRIP {
            return ZoneHover::ResizeGrip;
        }
        if self.is_collapsed_visual() {
            return ZoneHover::None;
        }
        let (cols, vis_rows, left_margin) = self.grid_metrics();
        if lx < left_margin || ly < GRID_TOP {
            return ZoneHover::None;
        }
        let col = ((lx - left_margin) / (CELL_W + CELL_GAP)).floor() as usize;
        let row = ((ly - GRID_TOP) / (CELL_H + CELL_GAP)).floor() as usize;
        if col >= cols || row >= vis_rows {
            return ZoneHover::None;
        }
        let cell_x = left_margin + col as f32 * (CELL_W + CELL_GAP);
        let cell_y = GRID_TOP + row as f32 * (CELL_H + CELL_GAP);
        if lx > cell_x + CELL_W || ly > cell_y + CELL_H {
            return ZoneHover::None;
        }
        let idx = (self.scroll_row + row) * cols + col;
        if idx < self.entries.len() {
            ZoneHover::Item(idx)
        } else {
            ZoneHover::None
        }
    }

    fn render(&mut self) {
        self.ensure_surface();
        let dpi = self.dpi;
        let (w_px, h_px) = self.surface_dims_px();
        let card_w = self.cfg.width as f32;
        let card_h = self.effective_height_dip();
        let collapsed = self.is_collapsed_visual();
        let opacity = self.cfg.opacity.clamp(0.45, 1.0);
        let pal = if self.dark_mode {
            ThemePalette::OBSIDIAN
        } else {
            ThemePalette::LIGHT
        };
        let (cols, vis_rows, left_margin) = self.grid_metrics();
        let zone_icon = self.zone_icon();
        let (dst_x, dst_y) = self.dst_px();

        let Some(ref mut zs) = self.surface else {
            return;
        };
        let next_size = (w_px.max(1), h_px.max(1));
        if zs.surface.ensure_size(next_size.0, next_size.1, dpi).is_err() {
            return;
        }
        // Clear cached bitmaps only if surface render target was recreated on size change
        if zs.last_size != next_size {
            zs.last_size = next_size;
            zs.icon_cache.clear();
        }
        let stroke = zs.round_stroke.as_ref();

        let radius = if collapsed {
            UiRadius::CARD
        } else {
            UiRadius::PANEL
        };
        let shadow = if self.low_power {
            [None, None]
        } else {
            [
                Some(ShadowSpec {
                    x: SHADOW_PAD_X,
                    y: SHADOW_PAD_TOP,
                    w: card_w,
                    h: card_h,
                    radius,
                    offset_y: 5.0,
                    sigma: 9.0,
                    max_alpha: (if self.dark_mode { 0.34 } else { 0.16 }) * opacity,
                    cutout_interior: opacity < 0.995,
                }),
                None,
            ]
        };
        zs.surface.prepare_frame_shadows(shadow);
        let rt: ID2D1RenderTarget = zs.surface.rt.clone().into();
        zs.typo.apply_render_target_tuning(&rt, self.dark_mode);

        // Preload native shell icons for currently visible entries
        if !collapsed {
            let start = self.scroll_row * cols;
            let end = (start + vis_rows * cols).min(self.entries.len());
            for entry in &self.entries[start..end] {
                if !zs.icon_cache.contains_key(&entry.path) {
                    let bmp = extract_shell_icon_bgra(&entry.path).and_then(|(iw, ih, bgra)| {
                        let props = D2D1_BITMAP_PROPERTIES {
                            pixelFormat: D2D1_PIXEL_FORMAT {
                                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                            },
                            dpiX: 96.0,
                            dpiY: 96.0,
                        };
                        unsafe {
                            rt.CreateBitmap(
                                D2D_SIZE_U {
                                    width: iw,
                                    height: ih,
                                },
                                Some(bgra.as_ptr() as *const c_void),
                                iw * 4,
                                &props,
                            )
                            .ok()
                        }
                    });
                    zs.icon_cache.insert(entry.path.clone(), bmp);
                }
            }
        }

        let panel_rect = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: SHADOW_PAD_X,
                top: SHADOW_PAD_TOP,
                right: SHADOW_PAD_X + card_w,
                bottom: SHADOW_PAD_TOP + card_h,
            },
            radiusX: radius,
            radiusY: radius,
        };

        let mut bg = pal.island_bg;
        bg[3] = opacity;
        let border = if self.drop_hover {
            pal.accent
        } else {
            pal.island_border
        };

        unsafe {
            rt.BeginDraw();

            if let Ok(b_bg) = rt.CreateSolidColorBrush(&solid(bg), None) {
                rt.FillRoundedRectangle(&panel_rect, &b_bg);
            }
            if let Ok(b_border) = rt.CreateSolidColorBrush(&solid(border), None) {
                rt.DrawRoundedRectangle(
                    &panel_rect,
                    &b_border,
                    if self.drop_hover { 1.8 } else { 1.0 },
                    None,
                );
            }

            // Header bar
            let hx = SHADOW_PAD_X;
            let hy = SHADOW_PAD_TOP;
            let icon_rect = D2D_RECT_F {
                left: hx + 12.0,
                top: hy + 10.0,
                right: hx + 28.0,
                bottom: hy + 26.0,
            };
            draw_kubai_rect(&rt, zone_icon, icon_rect, pal.accent, stroke);

            let count_str = format!("{}", self.entries.len());
            if let Ok(fmt_title) = zs
                .typo
                .create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 12.5)
            {
                let _ = fmt_title.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let _ = fmt_title.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                let _ = fmt_title.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                attach_ellipsis(&zs.typo, &fmt_title);
                if let Ok(b_ink) = rt.CreateSolidColorBrush(&solid(pal.ink_primary), None) {
                    let title_rect = D2D_RECT_F {
                        left: hx + 34.0,
                        top: hy + 2.0,
                        right: hx + card_w - 68.0,
                        bottom: hy + ZONE_HEADER_HEIGHT - 2.0,
                    };
                    draw_text_trimmed(&rt, &fmt_title, &self.cfg.title, title_rect, &b_ink);
                }
            }

            // Count pill badge
            let badge_w = if self.entries.len() >= 100 { 30.0 } else { 24.0 };
            let badge_rect = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: hx + card_w - 36.0 - badge_w,
                    top: hy + 9.0,
                    right: hx + card_w - 36.0,
                    bottom: hy + 27.0,
                },
                radiusX: UiRadius::CONTROL,
                radiusY: UiRadius::CONTROL,
            };
            if let Ok(b_pill) = rt.CreateSolidColorBrush(&solid(pal.row_hover), None) {
                rt.FillRoundedRectangle(&badge_rect, &b_pill);
            }
            if let Ok(fmt_cnt) = zs.typo.create_ui_format(DWRITE_FONT_WEIGHT_MEDIUM, 10.5) {
                let _ = fmt_cnt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let _ = fmt_cnt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = fmt_cnt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                if let Ok(b_sub) = rt.CreateSolidColorBrush(&solid(pal.ink_secondary), None) {
                    draw_text_trimmed(&rt, &fmt_cnt, &count_str, badge_rect.rect, &b_sub);
                }
            }

            // Roll-up chevron toggle button
            let roll_rect = D2D_RECT_F {
                left: hx + card_w - 30.0,
                top: hy + 6.0,
                right: hx + card_w - 6.0,
                bottom: hy + 30.0,
            };
            if self.hover == ZoneHover::RollupBtn {
                if let Ok(b_hov) = rt.CreateSolidColorBrush(&solid(pal.btn_hover), None) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: roll_rect,
                            radiusX: UiRadius::CONTROL,
                            radiusY: UiRadius::CONTROL,
                        },
                        &b_hov,
                    );
                }
            }
            let chev_rect = D2D_RECT_F {
                left: roll_rect.left + 5.0,
                top: roll_rect.top + 5.0,
                right: roll_rect.right - 5.0,
                bottom: roll_rect.bottom - 5.0,
            };
            let chev_icon = if collapsed {
                KubaiIcon::ChevronDown
            } else {
                KubaiIcon::ChevronUp
            };
            draw_kubai_rect(
                &rt,
                chev_icon,
                chev_rect,
                if self.cfg.rolled_up {
                    pal.accent
                } else {
                    pal.ink_secondary
                },
                stroke,
            );

            if !collapsed {
                // Header divider
                if let Ok(b_line) = rt.CreateSolidColorBrush(&solid(pal.hairline), None) {
                    rt.DrawLine(
                        D2D_POINT_2F {
                            x: hx + 10.0,
                            y: hy + ZONE_HEADER_HEIGHT,
                        },
                        D2D_POINT_2F {
                            x: hx + card_w - 10.0,
                            y: hy + ZONE_HEADER_HEIGHT,
                        },
                        &b_line,
                        1.0,
                        None,
                    );
                }

                if self.entries.is_empty() {
                    if let Ok(fmt_empty) =
                        zs.typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 11.5)
                    {
                        let _ = fmt_empty.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
                        let _ = fmt_empty.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                        let _ = fmt_empty.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                        if let Ok(b_muted) = rt.CreateSolidColorBrush(&solid(pal.ink_muted), None) {
                            let empty_rect = D2D_RECT_F {
                                left: hx + 16.0,
                                top: hy + ZONE_HEADER_HEIGHT + 8.0,
                                right: hx + card_w - 16.0,
                                bottom: hy + card_h - 16.0,
                            };
                            draw_text_trimmed(
                                &rt,
                                &fmt_empty,
                                "暂无文件 · 拖入文件即可收纳至此",
                                empty_rect,
                                &b_muted,
                            );
                        }
                    }
                } else {
                    let clip_rect = D2D_RECT_F {
                        left: hx + 4.0,
                        top: hy + ZONE_HEADER_HEIGHT + 2.0,
                        right: hx + card_w - 4.0,
                        bottom: hy + card_h - 6.0,
                    };
                    rt.PushAxisAlignedClip(&clip_rect, windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

                    let fmt_lbl = zs
                        .typo
                        .create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 11.0)
                        .ok();
                    if let Some(ref f) = fmt_lbl {
                        let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
                        let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                        let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                        attach_ellipsis(&zs.typo, f);
                    }
                    let b_ink = rt.CreateSolidColorBrush(&solid(pal.ink_primary), None).ok();
                    let b_hov = rt.CreateSolidColorBrush(&solid(pal.row_hover), None).ok();
                    let b_new = rt.CreateSolidColorBrush(&solid(pal.accent_soft), None).ok();
                    let b_dot = rt.CreateSolidColorBrush(&solid(pal.accent), None).ok();

                    let start = self.scroll_row * cols;
                    let end = (start + vis_rows * cols).min(self.entries.len());
                    for (local_i, entry) in self.entries[start..end].iter().enumerate() {
                        let abs_idx = start + local_i;
                        let r = local_i / cols;
                        let c = local_i % cols;
                        let cx = hx + left_margin + c as f32 * (CELL_W + CELL_GAP);
                        let cy = hy + GRID_TOP + r as f32 * (CELL_H + CELL_GAP);
                        let cell_rect = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: cx,
                                top: cy,
                                right: cx + CELL_W,
                                bottom: cy + CELL_H,
                            },
                            radiusX: UiRadius::ITEM,
                            radiusY: UiRadius::ITEM,
                        };
                        if self.hover == ZoneHover::Item(abs_idx) {
                            if let Some(ref b) = b_hov {
                                rt.FillRoundedRectangle(&cell_rect, b);
                            }
                        } else if entry.is_new {
                            if let Some(ref b) = b_new {
                                rt.FillRoundedRectangle(&cell_rect, b);
                            }
                        }

                        // Native 32x32 icon (or Kubai fallback)
                        let ico_rect = D2D_RECT_F {
                            left: cx + (CELL_W - 32.0) * 0.5,
                            top: cy + 8.0,
                            right: cx + (CELL_W + 32.0) * 0.5,
                            bottom: cy + 40.0,
                        };
                        if let Some(Some(bmp)) = zs.icon_cache.get(&entry.path) {
                            rt.DrawBitmap(
                                bmp,
                                Some(&ico_rect),
                                1.0,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                None,
                            );
                        } else {
                            let fallback = if entry.is_dir {
                                KubaiIcon::Folder
                            } else {
                                zone_icon
                            };
                            draw_kubai_rect(&rt, fallback, ico_rect, pal.accent, stroke);
                        }

                        // Subtle blue indicator dot for newly auto-collected desktop files
                        if entry.is_new {
                            if let Some(ref b) = b_dot {
                                let dot = D2D1_ROUNDED_RECT {
                                    rect: D2D_RECT_F {
                                        left: cx + CELL_W - 11.0,
                                        top: cy + 6.0,
                                        right: cx + CELL_W - 5.0,
                                        bottom: cy + 12.0,
                                    },
                                    radiusX: 3.0,
                                    radiusY: 3.0,
                                };
                                rt.FillRoundedRectangle(&dot, b);
                            }
                        }

                        // 2-line trimmed label
                        if let (Some(ref fmt), Some(ref b)) = (&fmt_lbl, &b_ink) {
                            let lbl_rect = D2D_RECT_F {
                                left: cx + 3.0,
                                top: cy + 44.0,
                                right: cx + CELL_W - 3.0,
                                bottom: cy + CELL_H - 3.0,
                            };
                            draw_text_trimmed(&rt, fmt, &entry.display_name, lbl_rect, b);
                        }
                    }

                    rt.PopAxisAlignedClip();
                }

                // Drop-in visual highlight ring
                if self.drop_hover {
                    let drop_rect = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: hx + 6.0,
                            top: hy + ZONE_HEADER_HEIGHT + 4.0,
                            right: hx + card_w - 6.0,
                            bottom: hy + card_h - 6.0,
                        },
                        radiusX: UiRadius::ITEM,
                        radiusY: UiRadius::ITEM,
                    };
                    if let Ok(b_fill) = rt.CreateSolidColorBrush(&solid(pal.accent_soft), None) {
                        rt.FillRoundedRectangle(&drop_rect, &b_fill);
                    }
                    let stroke = zs
                        .factory
                        .CreateStrokeStyle(
                            &D2D1_STROKE_STYLE_PROPERTIES {
                                dashStyle: D2D1_DASH_STYLE_DASH,
                                ..Default::default()
                            },
                            None,
                        )
                        .ok();
                    if let Ok(b_stroke) = rt.CreateSolidColorBrush(&solid(pal.accent), None) {
                        rt.DrawRoundedRectangle(&drop_rect, &b_stroke, 1.5, stroke.as_ref());
                    }
                }

                // Subtle bottom-right resize grip ticks
                if let Ok(b_grip) = rt.CreateSolidColorBrush(&solid(pal.ink_muted), None) {
                    let gx = hx + card_w - 6.0;
                    let gy = hy + card_h - 6.0;
                    rt.DrawLine(
                        D2D_POINT_2F { x: gx - 7.0, y: gy },
                        D2D_POINT_2F { x: gx, y: gy - 7.0 },
                        &b_grip,
                        1.1,
                        None,
                    );
                    rt.DrawLine(
                        D2D_POINT_2F { x: gx - 3.5, y: gy },
                        D2D_POINT_2F { x: gx, y: gy - 3.5 },
                        &b_grip,
                        1.1,
                        None,
                    );
                }
            }

            let _ = rt.EndDraw(None, None);
        }

        zs.surface.present(self.hwnd, dst_x, dst_y);
        self.rendered = true;
    }

    fn show_context_menu(&mut self, screen_pt: POINT, hit: ZoneHover) {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            let add_item = |id: usize, label: &str| {
                let w: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
                let _ = AppendMenuW(menu, MF_STRING, id, PCWSTR(w.as_ptr()));
            };

            let all_zones: Vec<(String, String)> = MANAGER.with(|cell| {
                cell.try_borrow()
                    .map(|m| {
                        m.last_cfg
                            .zones
                            .iter()
                            .filter(|z| z.id != self.id)
                            .map(|z| (z.id.clone(), z.title.clone()))
                            .collect()
                    })
                    .unwrap_or_default()
            });

            if let ZoneHover::Item(idx) = hit {
                if let Some(entry) = self.entries.get(idx).cloned() {
                    add_item(MENU_ITEM_OPEN, "打开");
                    add_item(MENU_ITEM_SEND_SHELF, "放入顶部文件中转站");
                    add_item(MENU_ITEM_REVEAL, "在资源管理器中显示");
                    if !all_zones.is_empty() {
                        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                        for (zi, (_, title)) in all_zones.iter().enumerate() {
                            add_item(MENU_MOVE_ZONE_BASE + zi, &format!("移至分区：{title}"));
                        }
                        add_item(MENU_ITEM_CLEAR_OVERRIDE, "恢复自动分类");
                    }
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    add_item(MENU_ITEM_RECYCLE, "移入回收站");

                    let _ = SetForegroundWindow(self.hwnd);
                    let cmd = TrackPopupMenu(
                        menu,
                        TPM_RIGHTBUTTON | TPM_RETURNCMD,
                        screen_pt.x,
                        screen_pt.y,
                        0,
                        self.hwnd,
                        None,
                    );
                    let _ = DestroyMenu(menu);
                    let id = cmd.0 as usize;
                    match id {
                        MENU_ITEM_OPEN => {
                            let _ = drag_drop::open_shell_path(&entry.path);
                        }
                        MENU_ITEM_SEND_SHELF => {
                            island_window::add_files_to_shelf_from_external(vec![entry.path]);
                        }
                        MENU_ITEM_REVEAL => {
                            let _ = drag_drop::reveal_in_explorer(&entry.path);
                        }
                        MENU_ITEM_RECYCLE => {
                            if drag_drop::recycle_path(&entry.path) {
                                refresh_now();
                            }
                        }
                        MENU_ITEM_CLEAR_OVERRIDE => {
                            island_window::clear_desktop_zone_override(&entry.override_key());
                            refresh_now();
                        }
                        x if x >= MENU_MOVE_ZONE_BASE => {
                            let zi = x - MENU_MOVE_ZONE_BASE;
                            if let Some((target_id, _)) = all_zones.get(zi) {
                                island_window::set_desktop_zone_overrides(vec![(
                                    entry.override_key(),
                                    target_id.clone(),
                                )]);
                                refresh_now();
                            }
                        }
                        _ => {}
                    }
                    return;
                }
            }

            add_item(
                MENU_ZONE_TOGGLE_ROLLUP,
                if self.cfg.rolled_up {
                    "展开此分区"
                } else {
                    "卷帘折叠此分区"
                },
            );
            add_item(MENU_ZONE_REFRESH, "立即刷新桌面文件");
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            add_item(MENU_ZONE_RESET_LAYOUT, "重置默认 4 分区布局");
            add_item(MENU_ZONE_RESTORE_ICONS, "恢复系统原生桌面图标");
            add_item(MENU_ZONE_SETTINGS, "桌面整理设置...");

            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_RETURNCMD,
                screen_pt.x,
                screen_pt.y,
                0,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);

            match cmd.0 as usize {
                MENU_ZONE_TOGGLE_ROLLUP => {
                    self.cfg.rolled_up = !self.cfg.rolled_up;
                    self.peek_open = false;
                    island_window::update_desktop_zone_config(self.cfg.clone());
                    self.render();
                }
                MENU_ZONE_REFRESH => refresh_now(),
                MENU_ZONE_RESET_LAYOUT => island_window::reset_desktop_zones_layout(),
                MENU_ZONE_RESTORE_ICONS => {
                    force_restore_native_desktop_icons();
                    island_window::disable_hide_native_desktop_icons();
                }
                MENU_ZONE_SETTINGS => island_window::open_desktop_zones_settings(),
                _ => {}
            }
        }
    }
}

unsafe fn desktop_anchor() -> HWND {
    if let Ok(progman) = FindWindowW(w!("Progman"), PCWSTR::null()) {
        if FindWindowExW(Some(&progman), None, w!("SHELLDLL_DefView"), PCWSTR::null()).is_ok() {
            return progman;
        }
        let mut worker = HWND::default();
        loop {
            match FindWindowExW(None, Some(&worker), w!("WorkerW"), PCWSTR::null()) {
                Ok(next) if !next.is_invalid() => {
                    worker = next;
                    if FindWindowExW(Some(&worker), None, w!("SHELLDLL_DefView"), PCWSTR::null())
                        .is_ok()
                    {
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

unsafe fn create_zone_window(
    cfg: &DesktopZoneConfig,
    entries: Vec<DesktopEntry>,
    dark_mode: bool,
    low_power: bool,
    hover_peek_enabled: bool,
) -> Option<HWND> {
    let hinstance = GetModuleHandleW(None).ok()?;
    let wc = WNDCLASSW {
        style: CS_DBLCLKS,
        lpfnWndProc: Some(zone_wnd_proc),
        hInstance: hinstance.into(),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        hIcon: LoadIconW(None, windows::Win32::UI::WindowsAndMessaging::IDI_APPLICATION)
            .unwrap_or_default(),
        lpszClassName: ZONE_CLASS,
        ..Default::default()
    };
    let _ = RegisterClassW(&wc);

    let hwnd = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        ZONE_CLASS,
        w!("ClipIsland Desktop Zone"),
        WS_POPUP,
        cfg.x,
        cfg.y,
        cfg.width,
        cfg.height,
        None,
        None,
        hinstance,
        None,
    )
    .ok()?;

    let dpi = scale_of(hwnd);
    let ctx = Box::new(ZoneCtx {
        id: cfg.id.clone(),
        hwnd,
        cfg: cfg.clone(),
        entries,
        dark_mode,
        low_power,
        hover_peek_enabled,
        dpi,
        surface: None,
        drag: None,
        hover: ZoneHover::None,
        scroll_row: 0,
        peek_open: false,
        mouse_tracked: false,
        drop_hover: false,
        rendered: false,
        shown: false,
        zorder_applied: false,
        timer_on: false,
    });
    let ptr = Box::into_raw(ctx);
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);

    // Register native OLE FileDropTarget for cross-zone & external file drops
    let hwnd_raw = hwnd.0 as usize;
    let zone_id = cfg.id.clone();
    drag_drop::register_file_drop_target(hwnd, move |ev| {
        let target_hwnd = HWND(hwnd_raw as *mut c_void);
        match ev {
            DropEvent::DragEnter => {
                if let Some(ctx) = ctx_mut(target_hwnd) {
                    ctx.drop_hover = true;
                    if ctx.cfg.rolled_up {
                        ctx.peek_open = true;
                    }
                    ctx.render();
                }
            }
            DropEvent::DragLeave => {
                if let Some(ctx) = ctx_mut(target_hwnd) {
                    ctx.drop_hover = false;
                    if ctx.cfg.rolled_up {
                        ctx.peek_open = false;
                    }
                    ctx.render();
                }
            }
            DropEvent::Drop(paths) => {
                if let Some(ctx) = ctx_mut(target_hwnd) {
                    ctx.drop_hover = false;
                    if ctx.cfg.rolled_up {
                        ctx.peek_open = false;
                    }
                    ctx.render();
                }
                handle_zone_drop(&zone_id, paths);
            }
        }
    });

    if let Some(ctx) = ctx_mut(hwnd) {
        let cfg_clone = ctx.cfg.clone();
        let entries_clone = ctx.entries.clone();
        ctx.apply(
            &cfg_clone,
            entries_clone,
            dark_mode,
            low_power,
            hover_peek_enabled,
        );
    }
    Some(hwnd)
}

unsafe extern "system" fn zone_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER => {
            if wparam.0 == TIMER_ZORDER {
                if let Some(ctx) = ctx_mut(hwnd) {
                    ctx.apply_desktop_zorder();
                }
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if let Some(ctx) = ctx_mut(hwnd) {
                ctx.dpi = scale_of(hwnd);
                ctx.render();
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if let Some(ctx) = ctx_mut(hwnd) {
                let mut pt = POINT::default();
                if GetCursorPos(&mut pt).is_ok() {
                    let _ = ScreenToClient(hwnd, &mut pt);
                    let hit = ctx.hit_test(pt.x as f32, pt.y as f32);
                    let ly = pt.y as f32 / ctx.dpi - SHADOW_PAD_TOP;
                    let idc = match hit {
                        ZoneHover::ResizeGrip => IDC_SIZENWSE,
                        ZoneHover::RollupBtn | ZoneHover::Item(_) => IDC_HAND,
                        ZoneHover::None if ly >= 0.0 && ly <= ZONE_HEADER_HEIGHT => IDC_SIZEALL,
                        ZoneHover::None => IDC_ARROW,
                    };
                    if let Ok(cur) = LoadCursorW(None, idc) {
                        SetCursor(cur);
                        return LRESULT(1);
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONDBLCLK => {
            if let Some(ctx) = ctx_mut(hwnd) {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let hit = ctx.hit_test(x, y);
                let ly = y / ctx.dpi - SHADOW_PAD_TOP;
                match hit {
                    ZoneHover::Item(idx) => {
                        if let Some(entry) = ctx.entries.get(idx) {
                            drag_drop::open_shell_path(&entry.path);
                        }
                    }
                    _ if ly >= 0.0 && ly <= ZONE_HEADER_HEIGHT => {
                        ctx.cfg.rolled_up = !ctx.cfg.rolled_up;
                        ctx.peek_open = false;
                        island_window::update_desktop_zone_config(ctx.cfg.clone());
                        ctx.render();
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if let Some(ctx) = ctx_mut(hwnd) {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let hit = ctx.hit_test(x, y);
                let mut cursor = POINT::default();
                let _ = GetCursorPos(&mut cursor);

                match hit {
                    ZoneHover::RollupBtn => {
                        ctx.cfg.rolled_up = !ctx.cfg.rolled_up;
                        ctx.peek_open = false;
                        island_window::update_desktop_zone_config(ctx.cfg.clone());
                        ctx.render();
                    }
                    ZoneHover::ResizeGrip => {
                        ctx.drag = Some(ZoneDragState {
                            kind: ZoneDragKind::Resize,
                            start_cursor: cursor,
                            start_cfg: ctx.cfg.clone(),
                        });
                        let _ = SetCapture(hwnd);
                    }
                    ZoneHover::Item(idx) => {
                        ctx.drag = Some(ZoneDragState {
                            kind: ZoneDragKind::ItemDrag {
                                item_idx: idx,
                                start_x: x,
                                start_y: y,
                            },
                            start_cursor: cursor,
                            start_cfg: ctx.cfg.clone(),
                        });
                        let _ = SetCapture(hwnd);
                    }
                    ZoneHover::None => {
                        let ly = y / ctx.dpi - SHADOW_PAD_TOP;
                        if ly >= 0.0 && ly <= ZONE_HEADER_HEIGHT {
                            ctx.drag = Some(ZoneDragState {
                                kind: ZoneDragKind::Move,
                                start_cursor: cursor,
                                start_cfg: ctx.cfg.clone(),
                            });
                            let _ = SetCapture(hwnd);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some(ctx) = ctx_mut(hwnd) {
                if !ctx.mouse_tracked {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                    ctx.mouse_tracked = true;
                }

                // Hover-peek when rolled up
                if ctx.cfg.rolled_up && ctx.hover_peek_enabled && !ctx.peek_open && ctx.drag.is_none()
                {
                    ctx.peek_open = true;
                    ctx.render();
                }

                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;

                if let Some(drag) = ctx.drag.as_ref() {
                    let kind = drag.kind;
                    let start_cursor = drag.start_cursor;
                    let start_cfg = drag.start_cfg.clone();
                    match kind {
                        ZoneDragKind::Move => {
                            let mut cur = POINT::default();
                            if GetCursorPos(&mut cur).is_ok() {
                                let raw_x = start_cfg.x + (cur.x - start_cursor.x);
                                let raw_y = start_cfg.y + (cur.y - start_cursor.y);
                                let w_px = (ctx.cfg.width as f32 * ctx.dpi).round() as i32;
                                let h_px = (ctx.effective_height_dip() * ctx.dpi).round() as i32;
                                let (sx, sy) =
                                    snap_zone_position(&ctx.id, raw_x, raw_y, w_px, h_px, ctx.dpi);
                                if sx != ctx.cfg.x || sy != ctx.cfg.y {
                                    ctx.cfg.x = sx;
                                    ctx.cfg.y = sy;
                                    ctx.render();
                                }
                            }
                        }
                        ZoneDragKind::Resize => {
                            let mut cur = POINT::default();
                            if GetCursorPos(&mut cur).is_ok() {
                                let dx_dip = ((cur.x - start_cursor.x) as f32 / ctx.dpi).round() as i32;
                                let dy_dip = ((cur.y - start_cursor.y) as f32 / ctx.dpi).round() as i32;
                                let nw = (start_cfg.width + dx_dip)
                                    .clamp(ZONE_MIN_WIDTH, ZONE_MAX_WIDTH);
                                let nh = (start_cfg.height + dy_dip)
                                    .clamp(ZONE_MIN_HEIGHT, ZONE_MAX_HEIGHT);
                                if nw != ctx.cfg.width || nh != ctx.cfg.height {
                                    ctx.cfg.width = nw;
                                    ctx.cfg.height = nh;
                                    ctx.clamp_scroll();
                                    ctx.render();
                                }
                            }
                        }
                        ZoneDragKind::ItemDrag {
                            item_idx,
                            start_x,
                            start_y,
                        } => {
                            let dist = (x - start_x).hypot(y - start_y);
                            if dist >= 6.0 * ctx.dpi {
                                ctx.drag = None;
                                let _ = ReleaseCapture();
                                if let Some(entry) = ctx.entries.get(item_idx) {
                                    let _ = drag_drop::start_ole_drag(DragPayload::Files(vec![
                                        entry.path.clone(),
                                    ]));
                                }
                            }
                        }
                    }
                    return LRESULT(0);
                }

                let new_hover = ctx.hit_test(x, y);
                if new_hover != ctx.hover {
                    ctx.hover = new_hover;
                    ctx.render();
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if let Some(ctx) = ctx_mut(hwnd) {
                ctx.mouse_tracked = false;
                let mut need_render = false;
                if ctx.hover != ZoneHover::None {
                    ctx.hover = ZoneHover::None;
                    need_render = true;
                }
                if ctx.peek_open && !ctx.drop_hover && ctx.drag.is_none() {
                    ctx.peek_open = false;
                    need_render = true;
                }
                if need_render {
                    ctx.render();
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => {
            if let Some(ctx) = ctx_mut(hwnd) {
                if let Some(drag) = ctx.drag.take() {
                    let _ = ReleaseCapture();
                    if matches!(drag.kind, ZoneDragKind::Move | ZoneDragKind::Resize) {
                        island_window::update_desktop_zone_config(ctx.cfg.clone());
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            if let Some(ctx) = ctx_mut(hwnd) {
                if !ctx.is_collapsed_visual() {
                    let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
                    let step: isize = if delta > 0 { -1 } else { 1 };
                    let max_r = ctx.max_scroll_row();
                    let next = (ctx.scroll_row as isize + step).clamp(0, max_r as isize) as usize;
                    if next != ctx.scroll_row {
                        ctx.scroll_row = next;
                        ctx.render();
                    }
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            if let Some(ctx) = ctx_mut(hwnd) {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let hit = ctx.hit_test(x, y);
                let mut screen_pt = POINT::default();
                if GetCursorPos(&mut screen_pt).is_ok() {
                    ctx.show_context_menu(screen_pt, hit);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            if let Some(ctx) = ctx_mut(hwnd) {
                if ctx.timer_on {
                    let _ = KillTimer(hwnd, TIMER_ZORDER);
                    ctx.timer_on = false;
                }
            }
            drag_drop::revoke_file_drop_target(hwnd);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ZoneCtx;
            if !ptr.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
