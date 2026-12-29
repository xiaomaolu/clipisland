//! Desktop Smart Organizer Zones ("桌面智能分区") — Win32 + Direct2D desktop-layer organizer.
//!
//! Architecture & Performance:
//! - Zero-injection virtual organizer: monitors `FOLDERID_Desktop` (OneDrive-compatible) and
//!   `FOLDERID_PublicDesktop` via overlapped `ReadDirectoryChangesW` (zero polling, 0% idle CPU).
//! - Zero periodic Z-order timers: pins zones permanently on the desktop layer via
//!   `WM_WINDOWPOSCHANGING` instead of 2.5s timers.
//! - Zero per-frame Direct2D allocations: caches all brushes, DirectWrite text formats, stroke
//!   styles, and asynchronous shared Windows Shell icons (`shell_icons.rs`) inside `ZoneSurface`.
//! - Smooth 160ms roll-up ("卷帘折叠") & hover-peek animations, 12px magnetic snap with 1.5px blue
//!   guide lines, marquee multi-select, zone sorting, per-zone opacity & minimal wallpaper-blend
//!   mode, inline rename dialog, custom zone creation/deletion, OLE drag-out/drop-in, and
//!   guaranteed auto-restore of native Windows desktop icons on disable or exit.

use crate::kubai_icons::KubaiIcon;
use crate::platform_win::d2d_kit::{self, CachedAlign, CachedFontKind};
use crate::platform_win::d2d_menu::{self, MenuChip, MenuEntry};
use crate::platform_win::drag_drop::{self, DragPayload, DropEvent};
use crate::platform_win::dwm;
use crate::platform_win::edge_trigger::{VsyncPacer, WM_ANIM_VSYNC};
use crate::platform_win::icons as d2d_icons;
use crate::platform_win::island_window;
use crate::platform_win::layered_surface::{LayeredD2dSurface, ShadowSpec};
use crate::platform_win::shell_icons::{self, WM_SHELL_ICON_READY};
use crate::platform_win::typography::{with_wide_scratch, TypographyContext};
use crate::ui_model::{lerp, ThemePalette, UiRadius};
use clipisland_core::config::{AppConfig, ThemeMode};
use clipisland_core::desktop_zones::{
    group_entries_by_zone, scan_desktop_dirs, DesktopEntry, DesktopZoneConfig, DesktopZonesConfig,
    ZoneRule, ZoneSortOrder, ZONE_HEADER_HEIGHT, ZONE_MAX_HEIGHT, ZONE_MAX_WIDTH, ZONE_MIN_HEIGHT,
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
    CloseHandle, BOOL, COLORREF, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
    ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_DASH_STYLE_DASH, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, GetMonitorInfoW,
    InvalidateRect, MonitorFromPoint, ScreenToClient, SetBkColor, SetTextColor, HBRUSH, HDC,
    HFONT, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED,
    FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, INFINITE,
};
use windows::Win32::UI::Controls::{SetWindowTheme, EM_SETSEL, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE,
    TRACKMOUSEEVENT, VK_CONTROL, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_PublicDesktop, SHGetKnownFolderPath, KF_FLAG_DEFAULT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    EnumWindows, FindWindowExW, FindWindowW, GetClientRect, GetCursorPos, GetMessageW,
    GetWindowLongPtrW, HMENU, HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, IDC_HAND,
    IDC_SIZEALL, IDC_SIZENWSE, IsWindowVisible, LoadCursorW, LoadIconW, MA_ACTIVATE,
    MA_NOACTIVATE, PostMessageW, RegisterClassW, SendMessageW, SetCursor, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, CS_DBLCLKS, ES_AUTOHSCROLL,
    GWLP_USERDATA, GWLP_WNDPROC, MSG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, WA_INACTIVE, WINDOWPOS, WINDOW_STYLE, WM_ACTIVATE,
    WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT, WM_DESTROY, WM_DPICHANGED,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_NULL, WM_PAINT, WM_QUIT, WM_RBUTTONUP,
    WM_SETCURSOR, WM_SETFONT, WM_WINDOWPOSCHANGING, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_TABSTOP,
    WS_VISIBLE,
};

pub use crate::platform_win::messages::WM_DESKTOP_ZONES_UPDATED;

const ZONE_CLASS: PCWSTR = w!("ClipIslandDesktopZoneClass");
const RENAME_CLASS: PCWSTR = w!("ClipIslandZoneRenameClass");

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
const MENU_ZONE_SORT_NAME: usize = 0x225;
const MENU_ZONE_SORT_MODIFIED: usize = 0x226;
const MENU_ZONE_SORT_SIZE: usize = 0x227;
const MENU_ZONE_OPACITY_70: usize = 0x228;
const MENU_ZONE_OPACITY_85: usize = 0x229;
const MENU_ZONE_OPACITY_92: usize = 0x22A;
const MENU_ZONE_OPACITY_100: usize = 0x22B;
const MENU_ZONE_TOGGLE_MINIMAL: usize = 0x22C;
const MENU_ZONE_RENAME: usize = 0x22D;
const MENU_ZONE_ADD_CUSTOM: usize = 0x22E;
const MENU_ZONE_DELETE: usize = 0x22F;
const MENU_ZONE_ROLLUP_ALL: usize = 0x230;
const MENU_ZONE_EXPAND_ALL: usize = 0x231;
const MENU_ZONE_HIDE: usize = 0x232;

static NATIVE_ICONS_HIDDEN_BY_US: AtomicBool = AtomicBool::new(false);

struct ZoneBrushes {
    dark_mode: bool,
    opacity_key: u8,
    bg: ID2D1SolidColorBrush,
    border: ID2D1SolidColorBrush,
    ink1: ID2D1SolidColorBrush,
    ink2: ID2D1SolidColorBrush,
    ink3: ID2D1SolidColorBrush,
    hair: ID2D1SolidColorBrush,
    row_hover: ID2D1SolidColorBrush,
    row_sel: ID2D1SolidColorBrush,
    btn_hover: ID2D1SolidColorBrush,
    accent: ID2D1SolidColorBrush,
    accent_soft: ID2D1SolidColorBrush,
    marquee_fill: ID2D1SolidColorBrush,
}

impl ZoneBrushes {
    unsafe fn create(rt: &ID2D1RenderTarget, dark_mode: bool, opacity: f32) -> Option<Self> {
        let pal = if dark_mode {
            ThemePalette::OBSIDIAN
        } else {
            ThemePalette::LIGHT
        };
        let mut bg = pal.island_bg;
        bg[3] = opacity;
        let mut marquee = pal.accent;
        marquee[3] = 0.16;
        Some(Self {
            dark_mode,
            opacity_key: (opacity * 100.0).round() as u8,
            bg: rt.CreateSolidColorBrush(&solid(bg), None).ok()?,
            border: rt.CreateSolidColorBrush(&solid(pal.island_border), None).ok()?,
            ink1: rt.CreateSolidColorBrush(&solid(pal.ink_primary), None).ok()?,
            ink2: rt.CreateSolidColorBrush(&solid(pal.ink_secondary), None).ok()?,
            ink3: rt.CreateSolidColorBrush(&solid(pal.ink_muted), None).ok()?,
            hair: rt.CreateSolidColorBrush(&solid(pal.hairline), None).ok()?,
            row_hover: rt.CreateSolidColorBrush(&solid(pal.row_hover), None).ok()?,
            row_sel: rt.CreateSolidColorBrush(&solid(pal.row_selected), None).ok()?,
            btn_hover: rt.CreateSolidColorBrush(&solid(pal.btn_hover), None).ok()?,
            accent: rt.CreateSolidColorBrush(&solid(pal.accent), None).ok()?,
            accent_soft: rt.CreateSolidColorBrush(&solid(pal.accent_soft), None).ok()?,
            marquee_fill: rt.CreateSolidColorBrush(&solid(marquee), None).ok()?,
        })
    }
}

struct ZoneSurface {
    _factory: ID2D1Factory,
    typo: TypographyContext,
    surface: LayeredD2dSurface,
    round_stroke: Option<ID2D1StrokeStyle>,
    dash_stroke: Option<ID2D1StrokeStyle>,
    fmt_title: IDWriteTextFormat,
    fmt_cnt: IDWriteTextFormat,
    fmt_empty: IDWriteTextFormat,
    fmt_lbl: IDWriteTextFormat,
    brushes: Option<ZoneBrushes>,
    icon_bitmaps: HashMap<PathBuf, ID2D1Bitmap>,
}

impl ZoneSurface {
    unsafe fn cached_brushes(&mut self, dark_mode: bool, opacity: f32) -> Option<&ZoneBrushes> {
        let op_key = (opacity * 100.0).round() as u8;
        let rebuild = match &self.brushes {
            Some(b) => b.dark_mode != dark_mode || b.opacity_key != op_key,
            None => true,
        };
        if rebuild {
            let rt: ID2D1RenderTarget = self.surface.rt.clone().into();
            self.brushes = ZoneBrushes::create(&rt, dark_mode, opacity);
        }
        self.brushes.as_ref()
    }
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

#[derive(Clone, Copy)]
enum ZoneDragKind {
    Move,
    Resize,
    ItemDrag {
        item_idx: usize,
        start_x: f32,
        start_y: f32,
    },
    Marquee {
        start_lx: f32,
        start_ly: f32,
        cur_lx: f32,
        cur_ly: f32,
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
    selected: HashSet<usize>,
    scroll_row: usize,
    peek_open: bool,
    mouse_tracked: bool,
    pointer_inside: bool,
    drop_hover: bool,
    rollup_t: f32,
    rollup_vel: f32,
    rollup_target: f32,
    last_anim: Instant,
    anim_timer_on: bool,
    vsync: VsyncPacer,
    snap_guides: (bool, bool, bool, bool),
    rendered: bool,
    shown: bool,
    zorder_applied: bool,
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
    .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Desktop")));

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

unsafe fn child_defview_listview(parent: HWND) -> Option<(HWND, HWND)> {
    if let Ok(defview) = FindWindowExW(Some(&parent), None, w!("SHELLDLL_DefView"), PCWSTR::null()) {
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
    None
}

unsafe extern "system" fn enum_find_desktop_defview(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let slot = &mut *(lparam.0 as *mut Option<(HWND, HWND)>);
    if let Some(found) = child_defview_listview(hwnd) {
        *slot = Some(found);
        return BOOL(0);
    }
    BOOL(1)
}

unsafe fn find_desktop_defview_and_listview() -> Option<(HWND, HWND)> {
    if let Ok(progman) = FindWindowW(w!("Progman"), PCWSTR::null()) {
        if let Some(found) = child_defview_listview(progman) {
            return Some(found);
        }
    }
    let mut found: Option<(HWND, HWND)> = None;
    let _ = EnumWindows(
        Some(enum_find_desktop_defview),
        LPARAM(&mut found as *mut _ as isize),
    );
    found
}

/// Safely and idempotently toggles Windows' built-in desktop icons without DLL injection.
/// First uses Explorer's native toggle command (`0x7402`), then verifies `IsWindowVisible`
/// and applies `ShowWindow(SW_HIDE / SW_SHOW)` fallback on Windows 11 builds where the
/// command alone does not update the ListView visibility immediately.
pub fn set_native_desktop_icons_visible(visible: bool) {
    unsafe {
        if let Some((defview, listview)) = find_desktop_defview_and_listview() {
            let currently_visible = IsWindowVisible(listview).as_bool();
            if currently_visible != visible {
                let _ = SendMessageW(defview, WM_COMMAND, WPARAM(0x7402), LPARAM(0));
                // Verify visibility actually changed (some Win11 23H2/24H2 builds ignore 0x7402
                // when Progman/WorkerW is split or when invoked from non-Explorer processes).
                if IsWindowVisible(listview).as_bool() != visible {
                    let _ = ShowWindow(listview, if visible { SW_SHOW } else { SW_HIDE });
                    let _ = InvalidateRect(defview, None, true);
                }
            }
            NATIVE_ICONS_HIDDEN_BY_US.store(!visible, Ordering::SeqCst);
        }
    }
}

/// Returns the primary monitor work area `(left, top, right, bottom)` in logical screen pixels.
pub fn primary_work_area() -> (i32, i32, i32, i32) {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            let r = mi.rcWork;
            return (r.left, r.top, r.right, r.bottom);
        }
    }
    (0, 0, 1920, 1040)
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

        if cfg.hide_native_icons {
            set_native_desktop_icons_visible(false);
        } else if NATIVE_ICONS_HIDDEN_BY_US.load(Ordering::SeqCst) {
            set_native_desktop_icons_visible(true);
        }

        if mgr.known_keys.is_none() {
            let scanned = scan_desktop_dirs(
                mgr.user_desktop.as_deref(),
                mgr.public_desktop.as_deref(),
                None,
            );
            mgr.known_keys = Some(scanned.iter().map(|e| e.override_key()).collect());
            mgr.all_entries = scanned;
        }

        let grouped = group_entries_by_zone(&mgr.all_entries, &cfg.zones, &cfg.manual_overrides);

        let keep: Vec<&str> = cfg.zones.iter().filter(|z| z.visible).map(|z| z.id.as_str()).collect();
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

        for zone in cfg.zones.iter().filter(|z| z.visible) {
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
    let user_desktop = MANAGER.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|m| m.user_desktop.clone())
    })?;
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
                overrides.push((
                    name.to_string_lossy().to_ascii_lowercase(),
                    zone_id.to_string(),
                ));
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
            .filter(|z| z.visible && z.id != exclude_id)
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

/// Returns `(snapped_x, snapped_y, (snap_left, snap_top, snap_right, snap_bottom))`.
fn snap_zone_position(
    zone_id: &str,
    mut x: i32,
    mut y: i32,
    w_px: i32,
    h_px: i32,
    dpi: f32,
) -> (i32, i32, (bool, bool, bool, bool)) {
    let snap = (SNAP_THRESHOLD_PX as f32 * dpi).round() as i32;
    let gap = (12.0 * dpi).round() as i32;
    let (mut sl_g, mut st_g, mut sr_g, mut sb_g) = (false, false, false, false);

    unsafe {
        let mon = MonitorFromPoint(
            POINT {
                x: x + w_px / 2,
                y: y + h_px / 2,
            },
            MONITOR_DEFAULTTOPRIMARY,
        );
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            let wa: RECT = mi.rcWork;
            if (x - (wa.left + gap)).abs() <= snap {
                x = wa.left + gap;
                sl_g = true;
            } else if ((x + w_px) - (wa.right - gap)).abs() <= snap {
                x = wa.right - gap - w_px;
                sr_g = true;
            }
            if (y - (wa.top + gap)).abs() <= snap {
                y = wa.top + gap;
                st_g = true;
            } else if ((y + h_px) - (wa.bottom - gap)).abs() <= snap {
                y = wa.bottom - gap - h_px;
                sb_g = true;
            }
        }
    }

    for (sl, st, sr, sb) in sibling_zone_rects(zone_id) {
        let sr_px = sl + ((sr - sl) as f32 * dpi).round() as i32;
        let sb_px = st + ((sb - st) as f32 * dpi).round() as i32;
        if (x - sl).abs() <= snap {
            x = sl;
            sl_g = true;
        } else if (x - (sr_px + gap)).abs() <= snap {
            x = sr_px + gap;
            sl_g = true;
        } else if ((x + w_px) - (sl - gap)).abs() <= snap {
            x = sl - gap - w_px;
            sr_g = true;
        }
        if (y - st).abs() <= snap {
            y = st;
            st_g = true;
        } else if (y - (sb_px + gap)).abs() <= snap {
            y = sb_px + gap;
            st_g = true;
        } else if ((y + h_px) - (st - gap)).abs() <= snap {
            y = st - gap - h_px;
            sb_g = true;
        }
    }

    (x, y, (sl_g, st_g, sr_g, sb_g))
}

/// Theme-aware, DPI-scaled Direct2D rounded rename popover for Desktop Smart Zones.
fn prompt_rename_zone(owner: HWND, current: &str) -> Option<String> {
    const DLG_W_DIP: f32 = 296.0;
    const DLG_H_DIP: f32 = 128.0;
    const ID_EDIT: isize = 1001;
    const ID_OK: isize = 1002;
    const ID_CANCEL: isize = 1003;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum HoverBtn {
        None,
        Cancel,
        Save,
    }

    struct RenameState {
        dlg_hwnd: HWND,
        edit_hwnd: HWND,
        old_edit_proc: isize,
        dpi: f32,
        dark: bool,
        rt: Option<ID2D1HwndRenderTarget>,
        typo: Option<TypographyContext>,
        round_stroke: Option<ID2D1StrokeStyle>,
        edit_brush: HBRUSH,
        edit_bg: COLORREF,
        edit_fg: COLORREF,
        hover: HoverBtn,
        tracking_mouse: bool,
        opening: bool,
        result: Option<String>,
        done: bool,
    }

    fn rgba_colorref(rgba: [f32; 4]) -> COLORREF {
        let r = (rgba[0].clamp(0.0, 1.0) * 255.0).round() as u32;
        let g = (rgba[1].clamp(0.0, 1.0) * 255.0).round() as u32;
        let b = (rgba[2].clamp(0.0, 1.0) * 255.0).round() as u32;
        COLORREF(r | (g << 8) | (b << 16))
    }

    fn blend_over_bg(bg: [f32; 4], fg: [f32; 4]) -> COLORREF {
        let a = fg[3].clamp(0.0, 1.0);
        rgba_colorref([
            bg[0] * (1.0 - a) + fg[0] * a,
            bg[1] * (1.0 - a) + fg[1] * a,
            bg[2] * (1.0 - a) + fg[2] * a,
            1.0,
        ])
    }

    fn cancel_rect() -> D2D_RECT_F {
        D2D_RECT_F {
            left: 148.0,
            top: 86.0,
            right: 210.0,
            bottom: 114.0,
        }
    }

    fn save_rect() -> D2D_RECT_F {
        D2D_RECT_F {
            left: 218.0,
            top: 86.0,
            right: 280.0,
            bottom: 114.0,
        }
    }

    fn field_rect() -> D2D_RECT_F {
        D2D_RECT_F {
            left: 16.0,
            top: 42.0,
            right: 280.0,
            bottom: 76.0,
        }
    }

    fn hit_rect(r: D2D_RECT_F, x: f32, y: f32) -> bool {
        x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
    }

    unsafe fn read_edit_text(edit: HWND) -> String {
        let len = SendMessageW(edit, 0x000E, WPARAM(0), LPARAM(0)).0.max(0) as usize;
        if len == 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len + 1];
        let copied = SendMessageW(
            edit,
            0x000D,
            WPARAM(len + 1),
            LPARAM(buf.as_mut_ptr() as isize),
        )
        .0
        .max(0) as usize;
        String::from_utf16_lossy(&buf[..copied.min(len)])
    }

    unsafe fn paint_popover(st: &RenameState) {
        let (Some(rt), Some(typo)) = (st.rt.as_ref(), st.typo.as_ref()) else {
            return;
        };
        let base: ID2D1RenderTarget = rt.clone().into();
        let pal = if st.dark {
            ThemePalette::DARK
        } else {
            ThemePalette::LIGHT
        };
        let field_bg = if st.dark {
            [0.116, 0.124, 0.144, 1.0]
        } else {
            [0.95, 0.96, 0.98, 1.0]
        };

        base.BeginDraw();
        base.Clear(Some(&D2D1_COLOR_F {
            r: pal.island_bg[0],
            g: pal.island_bg[1],
            b: pal.island_bg[2],
            a: 1.0,
        }));

        // Fallback crisp 1px outer frame for Windows 10 (Win11 also gets rounded DWM border).
        if let Some(border_b) = d2d_kit::cached_brush(&base, pal.island_border) {
            base.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 0.5,
                        top: 0.5,
                        right: DLG_W_DIP - 0.5,
                        bottom: DLG_H_DIP - 0.5,
                    },
                    radiusX: UiRadius::CARD,
                    radiusY: UiRadius::CARD,
                },
                &border_b,
                1.0,
                None,
            );
        }

        // Header icon + title + shortcut hint
        if let Some(accent_b) = d2d_kit::cached_brush(&base, pal.accent) {
            d2d_icons::draw_kubai_icon(
                &base,
                KubaiIcon::Folder,
                16.0,
                15.0,
                15.0,
                &accent_b,
                st.round_stroke.as_ref(),
                false,
            );
        }
        if let (Some(fmt), Some(fg_b)) = (
            d2d_kit::cached_text_format(
                typo,
                CachedFontKind::UiSemiBold,
                13.5,
                CachedAlign::Leading,
                false,
            ),
            d2d_kit::cached_brush(&base, pal.ink_primary),
        ) {
            d2d_kit::draw_text_clipped(
                &base,
                &fmt,
                "重命名分区",
                D2D_RECT_F {
                    left: 36.0,
                    top: 13.0,
                    right: 176.0,
                    bottom: 33.0,
                },
                &fg_b,
            );
        }
        if let (Some(fmt), Some(muted_b)) = (
            d2d_kit::cached_text_format(
                typo,
                CachedFontKind::UiNormal,
                11.0,
                CachedAlign::Trailing,
                false,
            ),
            d2d_kit::cached_brush(&base, pal.ink_muted),
        ) {
            d2d_kit::draw_text_clipped(
                &base,
                &fmt,
                "Enter 保存 · Esc 取消",
                D2D_RECT_F {
                    left: 170.0,
                    top: 14.0,
                    right: 280.0,
                    bottom: 33.0,
                },
                &muted_b,
            );
        }

        // Rounded input container + accent focus ring
        let f_rc = field_rect();
        if let Some(fb) = d2d_kit::cached_brush(&base, field_bg) {
            base.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: f_rc,
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                },
                &fb,
            );
        }
        if let Some(ring_b) = d2d_kit::cached_brush(&base, pal.accent) {
            base.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: f_rc,
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                },
                &ring_b,
                1.25,
                None,
            );
        }

        // Cancel button
        let c_rc = cancel_rect();
        let c_bg = if st.hover == HoverBtn::Cancel {
            pal.btn_hover
        } else {
            pal.row_selected
        };
        if let Some(cb) = d2d_kit::cached_brush(&base, c_bg) {
            base.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: c_rc,
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                },
                &cb,
            );
        }
        if let Some(cb_border) = d2d_kit::cached_brush(&base, pal.hairline) {
            base.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: c_rc,
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                },
                &cb_border,
                1.0,
                None,
            );
        }
        if let (Some(fmt), Some(tb)) = (
            d2d_kit::cached_text_format(
                typo,
                CachedFontKind::UiMedium,
                12.5,
                CachedAlign::CenterMiddle,
                false,
            ),
            d2d_kit::cached_brush(&base, pal.ink_secondary),
        ) {
            d2d_kit::draw_text_clipped(&base, &fmt, "取消", c_rc, &tb);
        }

        // Primary Save button
        let s_rc = save_rect();
        let s_bg = if st.hover == HoverBtn::Save {
            [
                (pal.accent[0] + 0.07).min(1.0),
                (pal.accent[1] + 0.07).min(1.0),
                (pal.accent[2] + 0.07).min(1.0),
                1.0,
            ]
        } else {
            pal.accent
        };
        if let Some(sb) = d2d_kit::cached_brush(&base, s_bg) {
            base.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: s_rc,
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                },
                &sb,
            );
        }
        if let (Some(fmt), Some(wb)) = (
            d2d_kit::cached_text_format(
                typo,
                CachedFontKind::UiSemiBold,
                12.5,
                CachedAlign::CenterMiddle,
                false,
            ),
            d2d_kit::cached_brush(&base, [1.0, 1.0, 1.0, 1.0]),
        ) {
            d2d_kit::draw_text_clipped(&base, &fmt, "保存", s_rc, &wb);
        }

        let _ = base.EndDraw(None, None);
    }

    unsafe extern "system" fn edit_sub_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut RenameState;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let st = &*ptr;
        match msg {
            WM_KEYDOWN => {
                if wparam.0 == VK_RETURN.0 as usize {
                    let _ = PostMessageW(st.dlg_hwnd, WM_COMMAND, WPARAM(ID_OK as usize), LPARAM(0));
                    return LRESULT(0);
                }
                if wparam.0 == VK_ESCAPE.0 as usize {
                    let _ =
                        PostMessageW(st.dlg_hwnd, WM_COMMAND, WPARAM(ID_CANCEL as usize), LPARAM(0));
                    return LRESULT(0);
                }
            }
            WM_CHAR => {
                if wparam.0 == 0x0D || wparam.0 == 0x1B {
                    return LRESULT(0);
                }
            }
            _ => {}
        }
        let prev: Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT> =
            if st.old_edit_proc != 0 {
                Some(std::mem::transmute(st.old_edit_proc))
            } else {
                None
            };
        CallWindowProcW(prev, hwnd, msg, wparam, lparam)
    }

    unsafe extern "system" fn rename_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut RenameState;
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_ACTIVATE as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                if !ptr.is_null() {
                    paint_popover(&*ptr);
                }
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_CTLCOLOREDIT => {
                if !ptr.is_null() {
                    let st = &*ptr;
                    let hdc = HDC(wparam.0 as *mut c_void);
                    let _ = SetBkColor(hdc, st.edit_bg);
                    let _ = SetTextColor(hdc, st.edit_fg);
                    return LRESULT(st.edit_brush.0 as isize);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_SETCURSOR => {
                if !ptr.is_null() && (*ptr).hover != HoverBtn::None {
                    if let Ok(cur) = LoadCursorW(None, IDC_HAND) {
                        SetCursor(cur);
                        return LRESULT(1);
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_MOUSEMOVE => {
                if !ptr.is_null() {
                    let st = &mut *ptr;
                    if !st.tracking_mouse {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                        st.tracking_mouse = true;
                    }
                    let lx = (lparam.0 & 0xFFFF) as i16 as f32 / st.dpi;
                    let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / st.dpi;
                    let next = if hit_rect(save_rect(), lx, ly) {
                        HoverBtn::Save
                    } else if hit_rect(cancel_rect(), lx, ly) {
                        HoverBtn::Cancel
                    } else {
                        HoverBtn::None
                    };
                    if next != st.hover {
                        st.hover = next;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                if !ptr.is_null() {
                    let st = &mut *ptr;
                    st.tracking_mouse = false;
                    if st.hover != HoverBtn::None {
                        st.hover = HoverBtn::None;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                if !ptr.is_null() {
                    let st = &*ptr;
                    let lx = (lparam.0 & 0xFFFF) as i16 as f32 / st.dpi;
                    let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / st.dpi;
                    if hit_rect(save_rect(), lx, ly) {
                        let _ = PostMessageW(hwnd, WM_COMMAND, WPARAM(ID_OK as usize), LPARAM(0));
                    } else if hit_rect(cancel_rect(), lx, ly) {
                        let _ =
                            PostMessageW(hwnd, WM_COMMAND, WPARAM(ID_CANCEL as usize), LPARAM(0));
                    } else {
                        let _ = SetFocus(st.edit_hwnd);
                    }
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                if wparam.0 == VK_RETURN.0 as usize {
                    let _ = PostMessageW(hwnd, WM_COMMAND, WPARAM(ID_OK as usize), LPARAM(0));
                    return LRESULT(0);
                } else if wparam.0 == VK_ESCAPE.0 as usize {
                    let _ = PostMessageW(hwnd, WM_COMMAND, WPARAM(ID_CANCEL as usize), LPARAM(0));
                    return LRESULT(0);
                }
                LRESULT(0)
            }
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE && !ptr.is_null() {
                    let st = &mut *ptr;
                    if !st.opening && !st.done {
                        st.done = true;
                        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
                    }
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as isize;
                if !ptr.is_null() {
                    let st = &mut *ptr;
                    if id == ID_OK {
                        let txt = read_edit_text(st.edit_hwnd).trim().to_string();
                        if !txt.is_empty() {
                            st.result = Some(txt);
                        }
                        st.done = true;
                        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
                        return LRESULT(0);
                    } else if id == ID_CANCEL {
                        st.done = true;
                        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
                        return LRESULT(0);
                    }
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                if !ptr.is_null() {
                    (*ptr).done = true;
                    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(rename_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: RENAME_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let dpi = if !owner.is_invalid() {
            GetDpiForWindow(owner).max(96) as f32 / 96.0
        } else {
            1.0
        };
        let dark = island_window::current_ui_dark_mode();
        let pal = if dark {
            ThemePalette::DARK
        } else {
            ThemePalette::LIGHT
        };
        let field_bg = if dark {
            [0.116, 0.124, 0.144, 1.0]
        } else {
            [0.95, 0.96, 0.98, 1.0]
        };

        let w_px = (DLG_W_DIP * dpi).round() as i32;
        let h_px = (DLG_H_DIP * dpi).round() as i32;
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mut pos_x = pt.x - w_px / 2;
        let mut pos_y = pt.y - (20.0 * dpi).round() as i32;
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let margin = (8.0 * dpi).round() as i32;
            let min_x = mi.rcWork.left + margin;
            let max_x = (mi.rcWork.right - w_px - margin).max(min_x);
            let min_y = mi.rcWork.top + margin;
            let max_y = (mi.rcWork.bottom - h_px - margin).max(min_y);
            pos_x = pos_x.clamp(min_x, max_x);
            pos_y = pos_y.clamp(min_y, max_y);
        }

        let font: HFONT = CreateFontW(
            -((13.5 * dpi).round().max(12.0) as i32),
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
        if font.0.is_null() {
            return None;
        }
        let edit_bg = rgba_colorref(field_bg);
        let edit_fg = rgba_colorref(pal.ink_primary);
        let edit_brush = CreateSolidBrush(edit_bg);
        if edit_brush.0.is_null() {
            let _ = DeleteObject(font);
            return None;
        }

        let dlg = match CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            RENAME_CLASS,
            w!("重命名桌面分区"),
            WS_POPUP | WS_CLIPCHILDREN,
            pos_x,
            pos_y,
            w_px,
            h_px,
            owner,
            None,
            hinst,
            None,
        ) {
            Ok(h) if !h.is_invalid() => h,
            _ => {
                let _ = DeleteObject(edit_brush);
                let _ = DeleteObject(font);
                return None;
            }
        };

        dwm::apply_window_material(dlg, dark, false);
        dwm::apply_window_border_color(dlg, blend_over_bg(pal.island_bg, pal.island_border));

        let d2d_factory: ID2D1Factory =
            match D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) {
                Ok(f) => f,
                Err(_) => {
                    let _ = DestroyWindow(dlg);
                    let _ = DeleteObject(edit_brush);
                    let _ = DeleteObject(font);
                    return None;
                }
            };
        let mut crc = RECT::default();
        let _ = GetClientRect(dlg, &mut crc);
        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            dpiX: 96.0 * dpi,
            dpiY: 96.0 * dpi,
            ..Default::default()
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: dlg,
            pixelSize: D2D_SIZE_U {
                width: (crc.right - crc.left).max(1) as u32,
                height: (crc.bottom - crc.top).max(1) as u32,
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let rt = d2d_factory
            .CreateHwndRenderTarget(&rt_props, &hwnd_props)
            .ok();
        let typo = TypographyContext::shared().ok();
        let round_stroke = d2d_icons::create_round_stroke_style(&d2d_factory);

        let cur_w: Vec<u16> = current.encode_utf16().chain(std::iter::once(0)).collect();
        let edit_style = WINDOW_STYLE(
            WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32,
        );
        let edit = match CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            PCWSTR(cur_w.as_ptr()),
            edit_style,
            (24.0 * dpi).round() as i32,
            (50.0 * dpi).round() as i32,
            (248.0 * dpi).round() as i32,
            (20.0 * dpi).round() as i32,
            dlg,
            HMENU(ID_EDIT as *mut c_void),
            hinst,
            None,
        ) {
            Ok(h) if !h.is_invalid() => h,
            _ => {
                if let Some(ref r) = rt {
                    let base: ID2D1RenderTarget = r.clone().into();
                    d2d_kit::release_render_target_brushes(&base);
                }
                d2d_icons::release_factory_cache(&d2d_factory);
                let _ = DestroyWindow(dlg);
                let _ = DeleteObject(edit_brush);
                let _ = DeleteObject(font);
                return None;
            }
        };
        let _ = SendMessageW(edit, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
        let _ = SetWindowTheme(
            edit,
            if dark {
                w!("DarkMode_Explorer")
            } else {
                w!("Explorer")
            },
            PCWSTR::null(),
        );

        let old_edit_proc = GetWindowLongPtrW(edit, GWLP_WNDPROC);
        let mut st = Box::new(RenameState {
            dlg_hwnd: dlg,
            edit_hwnd: edit,
            old_edit_proc,
            dpi,
            dark,
            rt,
            typo,
            round_stroke,
            edit_brush,
            edit_bg,
            edit_fg,
            hover: HoverBtn::None,
            tracking_mouse: false,
            opening: true,
            result: None,
            done: false,
        });
        let raw_ptr = st.as_mut() as *mut RenameState as isize;
        SetWindowLongPtrW(dlg, GWLP_USERDATA, raw_ptr);
        SetWindowLongPtrW(edit, GWLP_USERDATA, raw_ptr);
        let sub_fn: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT = edit_sub_proc;
        let _ = SetWindowLongPtrW(edit, GWLP_WNDPROC, sub_fn as usize as isize);

        let _ = ShowWindow(dlg, SW_SHOW);
        let _ = SetWindowPos(
            dlg,
            HWND_TOPMOST,
            pos_x,
            pos_y,
            w_px,
            h_px,
            SWP_NOACTIVATE,
        );
        let _ = SetForegroundWindow(dlg);
        let _ = SetFocus(edit);
        let _ = SendMessageW(edit, EM_SETSEL, WPARAM(0), LPARAM(-1));
        st.opening = false;

        let mut quit_code: Option<i32> = None;
        let mut msg = MSG::default();
        while !st.done {
            let gm = GetMessageW(&mut msg, None, 0, 0);
            if gm.0 <= 0 {
                if msg.message == WM_QUIT {
                    quit_code = Some(msg.wParam.0 as i32);
                }
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = SetWindowLongPtrW(edit, GWLP_WNDPROC, old_edit_proc);
        SetWindowLongPtrW(edit, GWLP_USERDATA, 0);
        SetWindowLongPtrW(dlg, GWLP_USERDATA, 0);
        if let Some(r) = st.rt.take() {
            let base: ID2D1RenderTarget = r.into();
            d2d_kit::release_render_target_brushes(&base);
        }
        d2d_icons::release_factory_cache(&d2d_factory);
        let _ = DestroyWindow(dlg);
        let _ = DeleteObject(edit_brush);
        let _ = DeleteObject(font);
        if let Some(code) = quit_code {
            windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(code);
        }
        st.result.take()
    }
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

impl ZoneCtx {
    fn want_expanded(&self) -> bool {
        !self.cfg.rolled_up || self.peek_open || self.drop_hover
    }

    #[inline]
    fn rollup_spring_active(&self) -> bool {
        (self.rollup_t - self.rollup_target).abs() > 0.0005 || self.rollup_vel.abs() > 0.004
    }

    fn set_rollup_target(&mut self, expanded: bool) {
        let next = if expanded { 1.0 } else { 0.0 };
        self.rollup_target = next;
        if self.low_power {
            self.rollup_t = next;
            self.rollup_vel = 0.0;
            self.stop_anim_timer();
            self.render();
            return;
        }
        if self.rollup_spring_active() {
            self.ensure_anim_timer();
        }
    }

    fn ensure_anim_timer(&mut self) {
        if !self.anim_timer_on {
            self.last_anim = Instant::now();
            self.vsync.set_active(true);
            self.anim_timer_on = true;
        }
    }

    fn stop_anim_timer(&mut self) {
        if self.anim_timer_on {
            self.vsync.set_active(false);
            self.anim_timer_on = false;
        }
    }

    fn step_rollup_anim(&mut self) {
        self.vsync.consume_frame();
        let now = Instant::now();
        let dt = (now - self.last_anim).as_secs_f32().clamp(0.001, 0.05);
        self.last_anim = now;
        let target = self.rollup_target;
        let offset = self.rollup_t - target;
        let omega = if target > 0.5 { 26.0 } else { 30.0 };
        // Critically-damped spring: drop outward velocity immediately on direction reversal.
        let velocity = if offset * self.rollup_vel > 0.0 {
            0.0
        } else {
            self.rollup_vel
        };
        let slope = velocity + omega * offset;
        let decay = (-omega * dt).exp();
        self.rollup_t = (target + (offset + slope * dt) * decay).clamp(0.0, 1.0);
        self.rollup_vel = (velocity - omega * slope * dt) * decay;
        if !self.rollup_spring_active() {
            self.rollup_t = target;
            self.rollup_vel = 0.0;
            self.stop_anim_timer();
        }
        self.render();
    }

    fn is_collapsed_visual(&self) -> bool {
        self.rollup_t <= 0.01
    }

    fn effective_height_dip(&self) -> f32 {
        lerp(ZONE_HEADER_HEIGHT, self.cfg.height as f32, self.rollup_t.clamp(0.0, 1.0))
    }

    fn surface_dims_px(&self) -> (i32, i32) {
        let card_w = (self.cfg.width as f32 * self.dpi).round() as i32;
        // Lock layered HWND height to full expanded envelope throughout unroll/roll-up morphing
        // so DWM never reallocates the zone composition surface mid-animation.
        let env_h_dip = if self.rollup_target > 0.5 || self.rollup_t > 0.002 {
            self.cfg.height as f32
        } else {
            ZONE_HEADER_HEIGHT
        };
        let card_h = (env_h_dip * self.dpi).round() as i32;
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
            let dash_stroke = unsafe {
                factory
                    .CreateStrokeStyle(
                        &D2D1_STROKE_STYLE_PROPERTIES {
                            dashStyle: D2D1_DASH_STYLE_DASH,
                            ..Default::default()
                        },
                        None,
                    )
                    .ok()
            };
            let surface = LayeredD2dSurface::new(&factory, w.max(1), h.max(1))?;

            let fmt_title = typo.create_ui_format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 12.5)?;
            let fmt_cnt = typo.create_ui_format(DWRITE_FONT_WEIGHT_MEDIUM, 10.5)?;
            let fmt_empty = typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 11.5)?;
            let fmt_lbl = typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 11.0)?;
            unsafe {
                let _ = fmt_title.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let _ = fmt_title.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                let _ = fmt_title.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                attach_ellipsis(&typo, &fmt_title);

                let _ = fmt_cnt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let _ = fmt_cnt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = fmt_cnt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

                let _ = fmt_empty.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
                let _ = fmt_empty.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = fmt_empty.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

                let _ = fmt_lbl.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
                let _ = fmt_lbl.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = fmt_lbl.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                attach_ellipsis(&typo, &fmt_lbl);
            }

            Ok(ZoneSurface {
                _factory: factory,
                typo,
                surface,
                round_stroke,
                dash_stroke,
                fmt_title,
                fmt_cnt,
                fmt_empty,
                fmt_lbl,
                brushes: None,
                icon_bitmaps: HashMap::new(),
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
        let old_rolled = self.cfg.rolled_up;
        let changed = self.cfg != *cfg
            || self.entries != entries
            || self.dark_mode != dark_mode
            || self.low_power != low_power
            || self.hover_peek_enabled != hover_peek_enabled;
        self.cfg = cfg.clone();
        self.entries = entries;
        self.selected.retain(|&i| i < self.entries.len());
        self.dark_mode = dark_mode;
        self.low_power = low_power;
        self.hover_peek_enabled = hover_peek_enabled;
        if !self.cfg.rolled_up {
            self.peek_open = false;
        }
        if !self.rendered {
            let init_t = if self.want_expanded() { 1.0 } else { 0.0 };
            self.rollup_t = init_t;
            self.rollup_vel = 0.0;
            self.rollup_target = init_t;
        } else if old_rolled != self.cfg.rolled_up {
            self.set_rollup_target(self.want_expanded());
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
            ZoneRule::Media | ZoneRule::Images | ZoneRule::Videos => KubaiIcon::Image,
            ZoneRule::Audio => KubaiIcon::Activity,
            ZoneRule::Archives | ZoneRule::Folders | ZoneRule::Other | ZoneRule::Custom { .. } => {
                KubaiIcon::Folder
            }
            ZoneRule::Code => KubaiIcon::FileText,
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
        if self.rollup_t > 0.85 && lx >= w - RESIZE_GRIP && ly >= h - RESIZE_GRIP {
            return ZoneHover::ResizeGrip;
        }
        if self.rollup_t < 0.5 {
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

    fn update_marquee_selection(&mut self, x1: f32, y1: f32, x2: f32, y2: f32) {
        let ml = x1.min(x2);
        let mr = x1.max(x2);
        let mt = y1.min(y2);
        let mb = y1.max(y2);
        let (cols, vis_rows, left_margin) = self.grid_metrics();
        self.selected.clear();
        let start = self.scroll_row * cols;
        let end = (start + vis_rows * cols).min(self.entries.len());
        for local_i in 0..(end - start) {
            let r = local_i / cols;
            let c = local_i % cols;
            let cx = left_margin + c as f32 * (CELL_W + CELL_GAP);
            let cy = GRID_TOP + r as f32 * (CELL_H + CELL_GAP);
            if cx + CELL_W >= ml && cx <= mr && cy + CELL_H >= mt && cy <= mb {
                self.selected.insert(start + local_i);
            }
        }
    }

    fn render(&mut self) {
        self.ensure_surface();
        let dpi = self.dpi;
        let (w_px, h_px) = self.surface_dims_px();
        let card_w = self.cfg.width as f32;
        let card_h = self.effective_height_dip();
        let collapsed = self.is_collapsed_visual();
        let minimal_idle = self.cfg.minimal_bg
            && !self.pointer_inside
            && !self.drop_hover
            && self.drag.is_none()
            && !self.cfg.rolled_up;
        let opacity = if minimal_idle {
            0.0
        } else {
            self.cfg.opacity.clamp(0.45, 1.0)
        };
        let (cols, vis_rows, left_margin) = self.grid_metrics();
        let zone_icon = self.zone_icon();
        let (dst_x, dst_y) = self.dst_px();
        let hwnd = self.hwnd;

        let Some(ref mut zs) = self.surface else {
            return;
        };
        if zs.surface.ensure_size(w_px.max(1), h_px.max(1), dpi).is_err() {
            return;
        }

        let radius = if collapsed {
            UiRadius::CARD
        } else {
            UiRadius::PANEL
        };
        let shadow = if self.low_power || minimal_idle {
            [None, None]
        } else {
            [
                Some(ShadowSpec {
                    x: SHADOW_PAD_X,
                    y: SHADOW_PAD_TOP,
                    w: card_w,
                    h: card_h,
                    radius: UiRadius::PANEL,
                    offset_y: 5.0,
                    sigma: 9.0,
                    max_alpha: (if self.dark_mode { 0.34 } else { 0.16 }) * opacity,
                    contact: true,
                    cutout_interior: opacity < 0.995,
                }),
                None,
            ]
        };
        let rt: ID2D1RenderTarget = zs.surface.rt.clone().into();
        let zs_factory = zs._factory.clone();
        zs.typo.apply_render_target_tuning(&rt, self.dark_mode);

        // Non-blocking async shell icon lookup (zero UI thread disk I/O!)
        if !collapsed {
            let start = self.scroll_row * cols;
            let end = (start + vis_rows * cols).min(self.entries.len());
            for entry in &self.entries[start..end] {
                if !zs.icon_bitmaps.contains_key(&entry.path) {
                    if let Some(rgba) = shell_icons::get_or_request(&entry.path, hwnd, false) {
                        if let Some(bmp) = unsafe { shell_icons::create_d2d_bitmap(&rt, &rgba) } {
                            zs.icon_bitmaps.insert(entry.path.clone(), bmp);
                        }
                    }
                }
            }
        }

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F::default()));
            zs.surface.draw_d2d_shadows(&zs_factory, shadow);
        }

        let Some(brushes) = (unsafe { zs.cached_brushes(self.dark_mode, opacity) }) else {
            unsafe {
                let _ = rt.EndDraw(None, None);
            }
            return;
        };
        let b_bg = brushes.bg.clone();
        let b_border = brushes.border.clone();
        let b_ink1 = brushes.ink1.clone();
        let b_ink2 = brushes.ink2.clone();
        let b_ink3 = brushes.ink3.clone();
        let b_hair = brushes.hair.clone();
        let b_row_hov = brushes.row_hover.clone();
        let b_row_sel = brushes.row_sel.clone();
        let b_btn_hov = brushes.btn_hover.clone();
        let b_accent = brushes.accent.clone();
        let b_accent_soft = brushes.accent_soft.clone();
        let b_marquee = brushes.marquee_fill.clone();
        let stroke = zs.round_stroke.as_ref();
        let dash_stroke = zs.dash_stroke.as_ref();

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

        unsafe {
            if !minimal_idle {
                rt.FillRoundedRectangle(&panel_rect, &b_bg);
                rt.DrawRoundedRectangle(
                    &panel_rect,
                    if self.drop_hover { &b_accent } else { &b_border },
                    if self.drop_hover { 1.8 } else { 1.0 },
                    None,
                );
            }

            // Header bar (in minimal_idle mode, only show subtle title; full chrome on hover)
            let hx = SHADOW_PAD_X;
            let hy = SHADOW_PAD_TOP;
            d2d_icons::draw_kubai_icon(
                &rt,
                zone_icon,
                hx + 12.0,
                hy + 10.0,
                16.0,
                &b_accent,
                stroke,
                false,
            );

            let title_rect = D2D_RECT_F {
                left: hx + 34.0,
                top: hy + 2.0,
                right: hx + card_w - 68.0,
                bottom: hy + ZONE_HEADER_HEIGHT - 2.0,
            };
            draw_text_trimmed(&rt, &zs.fmt_title, &self.cfg.title, title_rect, &b_ink1);

            if !minimal_idle {
                let count_str = format!("{}", self.entries.len());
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
                rt.FillRoundedRectangle(&badge_rect, &b_row_hov);
                draw_text_trimmed(&rt, &zs.fmt_cnt, &count_str, badge_rect.rect, &b_ink2);

                let roll_rect = D2D_RECT_F {
                    left: hx + card_w - 30.0,
                    top: hy + 6.0,
                    right: hx + card_w - 6.0,
                    bottom: hy + 30.0,
                };
                if self.hover == ZoneHover::RollupBtn {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: roll_rect,
                            radiusX: UiRadius::CONTROL,
                            radiusY: UiRadius::CONTROL,
                        },
                        &b_btn_hov,
                    );
                }
                let chev_icon = if self.rollup_target < 0.5 {
                    KubaiIcon::ChevronDown
                } else {
                    KubaiIcon::ChevronUp
                };
                d2d_icons::draw_kubai_icon(
                    &rt,
                    chev_icon,
                    roll_rect.left + 5.0,
                    roll_rect.top + 5.0,
                    14.0,
                    if self.cfg.rolled_up { &b_accent } else { &b_ink2 },
                    stroke,
                    false,
                );
            }

            if !collapsed && card_h > ZONE_HEADER_HEIGHT + 4.0 {
                if !minimal_idle {
                    rt.DrawLine(
                        D2D_POINT_2F {
                            x: hx + 10.0,
                            y: hy + ZONE_HEADER_HEIGHT,
                        },
                        D2D_POINT_2F {
                            x: hx + card_w - 10.0,
                            y: hy + ZONE_HEADER_HEIGHT,
                        },
                        &b_hair,
                        1.0,
                        None,
                    );
                }

                let clip_rect = D2D_RECT_F {
                    left: hx + 4.0,
                    top: hy + ZONE_HEADER_HEIGHT + 2.0,
                    right: hx + card_w - 4.0,
                    bottom: hy + card_h - 6.0,
                };
                rt.PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

                if self.entries.is_empty() {
                    let empty_rect = D2D_RECT_F {
                        left: hx + 16.0,
                        top: hy + ZONE_HEADER_HEIGHT + 8.0,
                        right: hx + card_w - 16.0,
                        bottom: hy + card_h - 16.0,
                    };
                    draw_text_trimmed(
                        &rt,
                        &zs.fmt_empty,
                        "暂无文件 · 拖入文件即可收纳至此",
                        empty_rect,
                        &b_ink3,
                    );
                } else {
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
                        let is_selected = self.selected.contains(&abs_idx);
                        if is_selected {
                            rt.FillRoundedRectangle(&cell_rect, &b_row_sel);
                            rt.DrawRoundedRectangle(&cell_rect, &b_accent, 1.1, None);
                        } else if self.hover == ZoneHover::Item(abs_idx) {
                            rt.FillRoundedRectangle(&cell_rect, &b_row_hov);
                        } else if entry.is_new {
                            rt.FillRoundedRectangle(&cell_rect, &b_accent_soft);
                        }

                        let ico_rect = D2D_RECT_F {
                            left: cx + (CELL_W - 32.0) * 0.5,
                            top: cy + 8.0,
                            right: cx + (CELL_W + 32.0) * 0.5,
                            bottom: cy + 40.0,
                        };
                        if let Some(bmp) = zs.icon_bitmaps.get(&entry.path) {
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
                            d2d_icons::draw_kubai_icon(
                                &rt,
                                fallback,
                                ico_rect.left + 4.0,
                                ico_rect.top + 4.0,
                                24.0,
                                &b_accent,
                                stroke,
                                false,
                            );
                        }

                        if entry.is_new {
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
                            rt.FillRoundedRectangle(&dot, &b_accent);
                        }

                        let lbl_rect = D2D_RECT_F {
                            left: cx + 3.0,
                            top: cy + 44.0,
                            right: cx + CELL_W - 3.0,
                            bottom: cy + CELL_H - 3.0,
                        };
                        draw_text_trimmed(&rt, &zs.fmt_lbl, &entry.display_name, lbl_rect, &b_ink1);
                    }
                }

                // Marquee multi-select translucent rectangle
                if let Some(ZoneDragState {
                    kind:
                        ZoneDragKind::Marquee {
                            start_lx,
                            start_ly,
                            cur_lx,
                            cur_ly,
                        },
                    ..
                }) = &self.drag
                {
                    let m_rect = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: hx + start_lx.min(*cur_lx),
                            top: hy + start_ly.min(*cur_ly),
                            right: hx + start_lx.max(*cur_lx),
                            bottom: hy + start_ly.max(*cur_ly),
                        },
                        radiusX: UiRadius::CONTROL_INNER,
                        radiusY: UiRadius::CONTROL_INNER,
                    };
                    rt.FillRoundedRectangle(&m_rect, &b_marquee);
                    rt.DrawRoundedRectangle(&m_rect, &b_accent, 1.0, None);
                }

                rt.PopAxisAlignedClip();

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
                    rt.FillRoundedRectangle(&drop_rect, &b_accent_soft);
                    rt.DrawRoundedRectangle(&drop_rect, &b_accent, 1.5, dash_stroke);
                }

                if !minimal_idle && self.rollup_t > 0.9 {
                    let gx = hx + card_w - 6.0;
                    let gy = hy + card_h - 6.0;
                    rt.DrawLine(
                        D2D_POINT_2F { x: gx - 7.0, y: gy },
                        D2D_POINT_2F { x: gx, y: gy - 7.0 },
                        &b_ink3,
                        1.1,
                        None,
                    );
                    rt.DrawLine(
                        D2D_POINT_2F { x: gx - 3.5, y: gy },
                        D2D_POINT_2F { x: gx, y: gy - 3.5 },
                        &b_ink3,
                        1.1,
                        None,
                    );
                }
            }

            // 1.5px blue magnetic snap guide highlights while dragging & snapped
            let (sl_g, st_g, sr_g, sb_g) = self.snap_guides;
            if sl_g {
                rt.DrawLine(
                    D2D_POINT_2F { x: hx + 1.0, y: hy + 8.0 },
                    D2D_POINT_2F { x: hx + 1.0, y: hy + card_h - 8.0 },
                    &b_accent,
                    1.8,
                    None,
                );
            }
            if sr_g {
                rt.DrawLine(
                    D2D_POINT_2F { x: hx + card_w - 1.0, y: hy + 8.0 },
                    D2D_POINT_2F { x: hx + card_w - 1.0, y: hy + card_h - 8.0 },
                    &b_accent,
                    1.8,
                    None,
                );
            }
            if st_g {
                rt.DrawLine(
                    D2D_POINT_2F { x: hx + 8.0, y: hy + 1.0 },
                    D2D_POINT_2F { x: hx + card_w - 8.0, y: hy + 1.0 },
                    &b_accent,
                    1.8,
                    None,
                );
            }
            if sb_g {
                rt.DrawLine(
                    D2D_POINT_2F { x: hx + 8.0, y: hy + card_h - 1.0 },
                    D2D_POINT_2F { x: hx + card_w - 8.0, y: hy + card_h - 1.0 },
                    &b_accent,
                    1.8,
                    None,
                );
            }

            let _ = rt.EndDraw(None, None);
        }

        zs.surface.present(self.hwnd, dst_x, dst_y);
        self.rendered = true;
    }

    fn selected_or_single_entries(&self, hit_idx: usize) -> Vec<DesktopEntry> {
        if self.selected.contains(&hit_idx) && self.selected.len() > 1 {
            let mut idxs: Vec<usize> = self.selected.iter().copied().collect();
            idxs.sort_unstable();
            idxs.into_iter()
                .filter_map(|i| self.entries.get(i).cloned())
                .collect()
        } else {
            self.entries.get(hit_idx).cloned().into_iter().collect()
        }
    }

}

fn show_zone_context_menu(hwnd: HWND, screen_pt: POINT, hit: ZoneHover) {
    let snapshot = unsafe { ctx_mut(hwnd) }.map(|ctx| {
        let targets = if let ZoneHover::Item(idx) = hit {
            ctx.selected_or_single_entries(idx)
        } else {
            Vec::new()
        };
        (
            ctx.id.clone(),
            targets,
            ctx.cfg.rolled_up,
            ctx.cfg.title.clone(),
            ctx.cfg.sort_order,
            ctx.cfg.opacity,
            ctx.cfg.minimal_bg,
        )
    });
    let Some((zone_id, targets, rolled_up, cur_title, sort_order, opacity, minimal_bg)) = snapshot
    else {
        return;
    };

    let all_zones: Vec<(String, String)> = MANAGER.with(|cell| {
        cell.try_borrow()
            .map(|m| {
                m.last_cfg
                    .zones
                    .iter()
                    .filter(|z| z.visible && z.id != zone_id)
                    .map(|z| (z.id.clone(), z.title.clone()))
                    .collect()
            })
            .unwrap_or_default()
    });
    let dark = island_window::current_ui_dark_mode();

    if !targets.is_empty() {
        let multi = targets.len() > 1;
        let count_meta = if multi {
            format!("{} 项", targets.len())
        } else {
            String::new()
        };
        let move_labels: Vec<String> = all_zones
            .iter()
            .map(|(_, title)| format!("移至「{title}」"))
            .collect();

        let mut entries = Vec::with_capacity(8 + move_labels.len());
        if !multi {
            entries.push(
                MenuEntry::action(MENU_ITEM_OPEN, "打开")
                    .with_icon(KubaiIcon::Play)
                    .with_meta("双击"),
            );
        }
        entries.push(
            MenuEntry::action(MENU_ITEM_SEND_SHELF, "放入顶部文件中转站")
                .with_icon(KubaiIcon::Inbox)
                .with_meta(&count_meta),
        );
        if !multi {
            entries.push(
                MenuEntry::action(MENU_ITEM_REVEAL, "在资源管理器中显示")
                    .with_icon(KubaiIcon::Folder),
            );
        }
        if !move_labels.is_empty() {
            entries.push(MenuEntry::Separator);
            for (zi, label) in move_labels.iter().enumerate() {
                entries.push(
                    MenuEntry::action(MENU_MOVE_ZONE_BASE + zi, label)
                        .with_icon(KubaiIcon::Folder)
                        .with_meta(&count_meta),
                );
            }
            entries.push(
                MenuEntry::action(MENU_ITEM_CLEAR_OVERRIDE, "恢复自动分类")
                    .with_icon(KubaiIcon::RotateCw),
            );
        }
        entries.push(MenuEntry::Separator);
        entries.push(
            MenuEntry::action(MENU_ITEM_RECYCLE, "移入回收站")
                .with_icon(KubaiIcon::Trash)
                .with_meta(&count_meta)
                .danger()
                .with_confirm("再次点击移入回收站"),
        );

        let cmd = d2d_menu::show_popup_menu(hwnd, Some(screen_pt), dark, false, &entries);
        if cmd != 0 {
            match cmd {
                MENU_ITEM_OPEN => {
                    if let Some(first) = targets.first() {
                        let _ = drag_drop::open_shell_path(&first.path);
                    }
                }
                MENU_ITEM_SEND_SHELF => {
                    let paths: Vec<PathBuf> = targets.into_iter().map(|e| e.path).collect();
                    island_window::add_files_to_shelf_from_external(paths);
                }
                MENU_ITEM_REVEAL => {
                    if let Some(first) = targets.first() {
                        let _ = drag_drop::reveal_in_explorer(&first.path);
                    }
                }
                MENU_ITEM_RECYCLE => {
                    let mut any = false;
                    for e in &targets {
                        any |= drag_drop::recycle_path(&e.path);
                    }
                    if any {
                        if let Some(ctx) = unsafe { ctx_mut(hwnd) } {
                            ctx.selected.clear();
                        }
                        refresh_now();
                    }
                }
                MENU_ITEM_CLEAR_OVERRIDE => {
                    for e in &targets {
                        island_window::clear_desktop_zone_override(&e.override_key());
                    }
                    refresh_now();
                }
                x if x >= MENU_MOVE_ZONE_BASE => {
                    let zi = x - MENU_MOVE_ZONE_BASE;
                    if let Some((target_id, _)) = all_zones.get(zi) {
                        let pairs = targets
                            .iter()
                            .map(|e| (e.override_key(), target_id.clone()))
                            .collect();
                        island_window::set_desktop_zone_overrides(pairs);
                        if let Some(ctx) = unsafe { ctx_mut(hwnd) } {
                            ctx.selected.clear();
                        }
                        refresh_now();
                    }
                }
                _ => {}
            }
        }
        return;
    }

    let zone_count = all_zones.len() + 1;
    let sort_chips = [
        MenuChip {
            id: MENU_ZONE_SORT_NAME,
            label: "名称",
            active: sort_order == ZoneSortOrder::Name,
        },
        MenuChip {
            id: MENU_ZONE_SORT_MODIFIED,
            label: "时间",
            active: sort_order == ZoneSortOrder::ModifiedDesc,
        },
        MenuChip {
            id: MENU_ZONE_SORT_SIZE,
            label: "大小",
            active: sort_order == ZoneSortOrder::SizeDesc,
        },
    ];
    let op_pct = (opacity * 100.0).round() as i32;
    let opacity_chips = [
        MenuChip {
            id: MENU_ZONE_OPACITY_70,
            label: "70%",
            active: (op_pct - 70).abs() <= 4,
        },
        MenuChip {
            id: MENU_ZONE_OPACITY_85,
            label: "85%",
            active: (op_pct - 85).abs() <= 4,
        },
        MenuChip {
            id: MENU_ZONE_OPACITY_92,
            label: "92%",
            active: (op_pct - 92).abs() <= 4,
        },
        MenuChip {
            id: MENU_ZONE_OPACITY_100,
            label: "100%",
            active: op_pct >= 98,
        },
    ];
    let fold_all_chips = [
        MenuChip {
            id: MENU_ZONE_ROLLUP_ALL,
            label: "全部折叠",
            active: false,
        },
        MenuChip {
            id: MENU_ZONE_EXPAND_ALL,
            label: "全部展开",
            active: false,
        },
    ];

    let mut entries = Vec::with_capacity(18);
    entries.push(
        MenuEntry::action(
            MENU_ZONE_TOGGLE_ROLLUP,
            if rolled_up {
                "展开此分区"
            } else {
                "卷帘折叠此分区"
            },
        )
        .with_icon(if rolled_up {
            KubaiIcon::ChevronDown
        } else {
            KubaiIcon::ChevronUp
        })
        .with_meta("双击标题栏"),
    );
    entries.push(
        MenuEntry::action(MENU_ZONE_RENAME, "重命名此分区…").with_icon(KubaiIcon::FileText),
    );
    entries.push(MenuEntry::action(MENU_ZONE_HIDE, "隐藏此分区").with_icon(KubaiIcon::Eye));
    entries.push(
        MenuEntry::action(MENU_ZONE_ADD_CUSTOM, "新建自定义分区").with_icon(KubaiIcon::Folder),
    );
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::chips("排序", &sort_chips));
    entries.push(MenuEntry::chips("不透明度", &opacity_chips));
    entries.push(
        MenuEntry::action(MENU_ZONE_TOGGLE_MINIMAL, "极简隐藏背景（悬停显形）")
            .with_icon(KubaiIcon::Palette)
            .with_checked(minimal_bg),
    );
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::chips("全部分区", &fold_all_chips));
    entries.push(
        MenuEntry::action(MENU_ZONE_REFRESH, "立即刷新桌面文件").with_icon(KubaiIcon::RotateCw),
    );
    entries.push(
        MenuEntry::action(MENU_ZONE_RESET_LAYOUT, "重置默认 4 分区布局")
            .with_icon(KubaiIcon::LayoutPanelTop),
    );
    entries.push(
        MenuEntry::action(MENU_ZONE_RESTORE_ICONS, "恢复系统原生桌面图标")
            .with_icon(KubaiIcon::HardDrive),
    );
    entries.push(
        MenuEntry::action(MENU_ZONE_SETTINGS, "分区与规则设置…").with_icon(KubaiIcon::Settings),
    );
    if zone_count > 1 {
        entries.push(MenuEntry::Separator);
        entries.push(
            MenuEntry::action(MENU_ZONE_DELETE, "删除此分区")
                .with_icon(KubaiIcon::Trash)
                .danger()
                .with_confirm("再次点击确认删除"),
        );
    }

    let cmd = d2d_menu::show_popup_menu(hwnd, Some(screen_pt), dark, false, &entries);
    if cmd == 0 {
        return;
    }

    match cmd {
        MENU_ZONE_TOGGLE_ROLLUP => {
            if let Some(ctx) = unsafe { ctx_mut(hwnd) } {
                ctx.cfg.rolled_up = !ctx.cfg.rolled_up;
                ctx.peek_open = false;
                ctx.set_rollup_target(ctx.want_expanded());
                island_window::update_desktop_zone_config(ctx.cfg.clone());
            }
        }
        MENU_ZONE_ROLLUP_ALL => island_window::set_all_desktop_zones_rolled_up(true),
        MENU_ZONE_EXPAND_ALL => island_window::set_all_desktop_zones_rolled_up(false),
        MENU_ZONE_RENAME => {
            if let Some(new_title) = prompt_rename_zone(hwnd, &cur_title) {
                if let Some(ctx) = unsafe { ctx_mut(hwnd) } {
                    ctx.cfg.title = new_title;
                    island_window::update_desktop_zone_config(ctx.cfg.clone());
                    ctx.render();
                }
            }
        }
        MENU_ZONE_HIDE => {
            if let Some(ctx) = unsafe { ctx_mut(hwnd) } {
                ctx.cfg.visible = false;
                island_window::update_desktop_zone_config(ctx.cfg.clone());
            }
        }
        MENU_ZONE_ADD_CUSTOM => {
            island_window::add_custom_desktop_zone("自定义分区".into());
        }
        MENU_ZONE_DELETE => {
            island_window::remove_desktop_zone(&zone_id);
        }
        MENU_ZONE_SORT_NAME => {
            if let Some(ctx) = unsafe { ctx_mut(hwnd) } {
                ctx.cfg.sort_order = ZoneSortOrder::Name;
                island_window::update_desktop_zone_config(ctx.cfg.clone());
            }
            refresh_now();
        }
        MENU_ZONE_SORT_MODIFIED => {
            if let Some(ctx) = unsafe { ctx_mut(hwnd) } {
                ctx.cfg.sort_order = ZoneSortOrder::ModifiedDesc;
                island_window::update_desktop_zone_config(ctx.cfg.clone());
            }
            refresh_now();
        }
        MENU_ZONE_SORT_SIZE => {
            if let Some(ctx) = unsafe { ctx_mut(hwnd) } {
                ctx.cfg.sort_order = ZoneSortOrder::SizeDesc;
                island_window::update_desktop_zone_config(ctx.cfg.clone());
            }
            refresh_now();
        }
        MENU_ZONE_OPACITY_70 => {
            if let Some(ctx) = unsafe { ctx_mut(hwnd) } {
                ctx.cfg.opacity = 0.70;
                island_window::update_desktop_zone_config(ctx.cfg.clone());
                ctx.render();
            }
        }
        MENU_ZONE_OPACITY_85 => {
            if let Some(ctx) = unsafe { ctx_mut(hwnd) } {
                ctx.cfg.opacity = 0.85;
                island_window::update_desktop_zone_config(ctx.cfg.clone());
                ctx.render();
            }
        }
        MENU_ZONE_OPACITY_92 => {
            if let Some(ctx) = unsafe { ctx_mut(hwnd) } {
                ctx.cfg.opacity = 0.92;
                island_window::update_desktop_zone_config(ctx.cfg.clone());
                ctx.render();
            }
        }
        MENU_ZONE_OPACITY_100 => {
            if let Some(ctx) = unsafe { ctx_mut(hwnd) } {
                ctx.cfg.opacity = 1.00;
                island_window::update_desktop_zone_config(ctx.cfg.clone());
                ctx.render();
            }
        }
        MENU_ZONE_TOGGLE_MINIMAL => {
            if let Some(ctx) = unsafe { ctx_mut(hwnd) } {
                ctx.cfg.minimal_bg = !ctx.cfg.minimal_bg;
                island_window::update_desktop_zone_config(ctx.cfg.clone());
                ctx.render();
            }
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
    let init_t = if cfg.rolled_up { 0.0 } else { 1.0 };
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
        selected: HashSet::new(),
        scroll_row: 0,
        peek_open: false,
        mouse_tracked: false,
        pointer_inside: false,
        drop_hover: false,
        rollup_t: init_t,
        rollup_vel: 0.0,
        rollup_target: init_t,
        last_anim: Instant::now(),
        anim_timer_on: false,
        vsync: VsyncPacer::start(hwnd),
        snap_guides: (false, false, false, false),
        rendered: false,
        shown: false,
        zorder_applied: false,
    });
    let ptr = Box::into_raw(ctx);
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);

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
                        ctx.set_rollup_target(true);
                    }
                    ctx.render();
                }
            }
            DropEvent::DragLeave => {
                if let Some(ctx) = ctx_mut(target_hwnd) {
                    ctx.drop_hover = false;
                    if ctx.cfg.rolled_up {
                        ctx.peek_open = false;
                        ctx.set_rollup_target(false);
                    }
                    ctx.render();
                }
            }
            DropEvent::Drop(paths) => {
                if let Some(ctx) = ctx_mut(target_hwnd) {
                    ctx.drop_hover = false;
                    if ctx.cfg.rolled_up {
                        ctx.peek_open = false;
                        ctx.set_rollup_target(false);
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
        // Event-driven desktop Z-order pinning: zero periodic 2.5s timers!
        WM_WINDOWPOSCHANGING => {
            if lparam.0 != 0 {
                let wp = &mut *(lparam.0 as *mut WINDOWPOS);
                if (wp.flags & SWP_NOZORDER).0 == 0 {
                    wp.hwndInsertAfter = desktop_anchor();
                }
            }
            LRESULT(0)
        }
        WM_SHELL_ICON_READY => {
            if let Some(ctx) = ctx_mut(hwnd) {
                ctx.render();
            }
            LRESULT(0)
        }
        WM_ANIM_VSYNC => {
            if let Some(ctx) = ctx_mut(hwnd) {
                ctx.step_rollup_anim();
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
                            let _ = drag_drop::open_shell_path(&entry.path);
                        }
                    }
                    _ if ly >= 0.0 && ly <= ZONE_HEADER_HEIGHT => {
                        ctx.cfg.rolled_up = !ctx.cfg.rolled_up;
                        ctx.peek_open = false;
                        ctx.set_rollup_target(ctx.want_expanded());
                        island_window::update_desktop_zone_config(ctx.cfg.clone());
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
                let lx = x / ctx.dpi - SHADOW_PAD_X;
                let ly = y / ctx.dpi - SHADOW_PAD_TOP;
                let hit = ctx.hit_test(x, y);
                let mut cursor = POINT::default();
                let _ = GetCursorPos(&mut cursor);
                let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;

                match hit {
                    ZoneHover::RollupBtn => {
                        ctx.cfg.rolled_up = !ctx.cfg.rolled_up;
                        ctx.peek_open = false;
                        ctx.set_rollup_target(ctx.want_expanded());
                        island_window::update_desktop_zone_config(ctx.cfg.clone());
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
                        if ctrl {
                            if !ctx.selected.remove(&idx) {
                                ctx.selected.insert(idx);
                            }
                        } else if !ctx.selected.contains(&idx) {
                            ctx.selected.clear();
                            ctx.selected.insert(idx);
                        }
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
                        ctx.render();
                    }
                    ZoneHover::None => {
                        if ly >= 0.0 && ly <= ZONE_HEADER_HEIGHT {
                            ctx.drag = Some(ZoneDragState {
                                kind: ZoneDragKind::Move,
                                start_cursor: cursor,
                                start_cfg: ctx.cfg.clone(),
                            });
                            let _ = SetCapture(hwnd);
                        } else if !ctx.is_collapsed_visual()
                            && lx >= 0.0
                            && lx <= ctx.cfg.width as f32
                            && ly > ZONE_HEADER_HEIGHT
                            && ly <= ctx.effective_height_dip()
                        {
                            ctx.selected.clear();
                            ctx.drag = Some(ZoneDragState {
                                kind: ZoneDragKind::Marquee {
                                    start_lx: lx,
                                    start_ly: ly,
                                    cur_lx: lx,
                                    cur_ly: ly,
                                },
                                start_cursor: cursor,
                                start_cfg: ctx.cfg.clone(),
                            });
                            let _ = SetCapture(hwnd);
                            ctx.render();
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
                let entered_minimal = !ctx.pointer_inside && ctx.cfg.minimal_bg;
                ctx.pointer_inside = true;

                if ctx.cfg.rolled_up
                    && ctx.hover_peek_enabled
                    && !ctx.peek_open
                    && ctx.drag.is_none()
                {
                    ctx.peek_open = true;
                    ctx.set_rollup_target(true);
                }

                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;

                if let Some(mut drag) = ctx.drag.take() {
                    let start_cursor = drag.start_cursor;
                    let start_cfg = drag.start_cfg.clone();
                    let mut keep_drag = true;
                    let mut should_render = false;
                    match &mut drag.kind {
                        ZoneDragKind::Move => {
                            let mut cur = POINT::default();
                            if GetCursorPos(&mut cur).is_ok() {
                                let raw_x = start_cfg.x + (cur.x - start_cursor.x);
                                let raw_y = start_cfg.y + (cur.y - start_cursor.y);
                                let w_px = (ctx.cfg.width as f32 * ctx.dpi).round() as i32;
                                let h_px = (ctx.effective_height_dip() * ctx.dpi).round() as i32;
                                let (sx, sy, guides) =
                                    snap_zone_position(&ctx.id, raw_x, raw_y, w_px, h_px, ctx.dpi);
                                if sx != ctx.cfg.x || sy != ctx.cfg.y || guides != ctx.snap_guides {
                                    ctx.cfg.x = sx;
                                    ctx.cfg.y = sy;
                                    ctx.snap_guides = guides;
                                    should_render = true;
                                }
                            }
                        }
                        ZoneDragKind::Resize => {
                            let mut cur = POINT::default();
                            if GetCursorPos(&mut cur).is_ok() {
                                let dx_dip =
                                    ((cur.x - start_cursor.x) as f32 / ctx.dpi).round() as i32;
                                let dy_dip =
                                    ((cur.y - start_cursor.y) as f32 / ctx.dpi).round() as i32;
                                let nw = (start_cfg.width + dx_dip)
                                    .clamp(ZONE_MIN_WIDTH, ZONE_MAX_WIDTH);
                                let nh = (start_cfg.height + dy_dip)
                                    .clamp(ZONE_MIN_HEIGHT, ZONE_MAX_HEIGHT);
                                if nw != ctx.cfg.width || nh != ctx.cfg.height {
                                    ctx.cfg.width = nw;
                                    ctx.cfg.height = nh;
                                    ctx.clamp_scroll();
                                    should_render = true;
                                }
                            }
                        }
                        ZoneDragKind::Marquee {
                            start_lx,
                            start_ly,
                            cur_lx,
                            cur_ly,
                        } => {
                            let lx = (x / ctx.dpi - SHADOW_PAD_X).clamp(0.0, ctx.cfg.width as f32);
                            let ly = (y / ctx.dpi - SHADOW_PAD_TOP)
                                .clamp(ZONE_HEADER_HEIGHT, ctx.effective_height_dip());
                            *cur_lx = lx;
                            *cur_ly = ly;
                            let (sx, sy) = (*start_lx, *start_ly);
                            ctx.update_marquee_selection(sx, sy, lx, ly);
                            should_render = true;
                        }
                        ZoneDragKind::ItemDrag {
                            item_idx,
                            start_x,
                            start_y,
                        } => {
                            let dist = (x - *start_x).hypot(y - *start_y);
                            if dist >= 6.0 * ctx.dpi {
                                let idx = *item_idx;
                                keep_drag = false;
                                let _ = ReleaseCapture();
                                let paths: Vec<PathBuf> = ctx
                                    .selected_or_single_entries(idx)
                                    .into_iter()
                                    .map(|e| e.path)
                                    .collect();
                                if !paths.is_empty() {
                                    let _ = drag_drop::start_ole_drag(DragPayload::Files(paths));
                                }
                            }
                        }
                    }
                    if keep_drag {
                        ctx.drag = Some(drag);
                    }
                    if should_render {
                        ctx.render();
                    }
                    return LRESULT(0);
                }

                let new_hover = ctx.hit_test(x, y);
                if new_hover != ctx.hover || entered_minimal {
                    ctx.hover = new_hover;
                    ctx.render();
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if let Some(ctx) = ctx_mut(hwnd) {
                ctx.mouse_tracked = false;
                let left_minimal = ctx.pointer_inside && ctx.cfg.minimal_bg;
                ctx.pointer_inside = false;
                let mut need_render = left_minimal;
                if ctx.hover != ZoneHover::None {
                    ctx.hover = ZoneHover::None;
                    need_render = true;
                }
                if ctx.peek_open && !ctx.drop_hover && ctx.drag.is_none() {
                    ctx.peek_open = false;
                    ctx.set_rollup_target(false);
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
                    ctx.snap_guides = (false, false, false, false);
                    match drag.kind {
                        ZoneDragKind::Move | ZoneDragKind::Resize => {
                            island_window::update_desktop_zone_config(ctx.cfg.clone());
                            ctx.render();
                        }
                        ZoneDragKind::Marquee { .. } => {
                            ctx.render();
                        }
                        ZoneDragKind::ItemDrag { .. } => {}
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
            let hit_and_pt = ctx_mut(hwnd).and_then(|ctx| {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let hit = ctx.hit_test(x, y);
                let mut screen_pt = POINT::default();
                GetCursorPos(&mut screen_pt).ok().map(|_| (screen_pt, hit))
            });
            if let Some((screen_pt, hit)) = hit_and_pt {
                show_zone_context_menu(hwnd, screen_pt, hit);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            if let Some(ctx) = ctx_mut(hwnd) {
                ctx.stop_anim_timer();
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
