use clipisland_core::notifications::{
    read_wpn_notifications, resolve_app_display_name, NotificationListenerStatus,
    SystemNotification,
};
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    BOOL, CloseHandle, HANDLE, HWND, LPARAM, RECT, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_ACTION, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_NOTIFY_INFORMATION,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, GetCurrentThreadId, OpenProcess,
    QueryFullProcessImageNameW, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
    PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTreeWalker, SetWinEventHook,
    UnhookWinEvent, HWINEVENTHOOK, UIA_TextControlTypeId,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, DeregisterShellHookWindow, DispatchMessageW, EnumWindows, GetClassNameW,
    GetForegroundWindow, GetMessageW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    IsIconic, IsWindow, IsWindowVisible, PeekMessageW, PostMessageW, PostThreadMessageW,
    RegisterShellHookWindow, RegisterWindowMessageW, SetForegroundWindow, ShowWindow,
    TranslateMessage, EVENT_OBJECT_SHOW, MSG, OBJID_WINDOW, PM_NOREMOVE, SW_RESTORE, SW_SHOW,
    SW_SHOWNORMAL, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_QUIT,
};

pub use crate::platform_win::messages::WM_NOTIFICATIONS_UPDATED;

/// Win32 ShellHook codes delivered to top-level windows registered via `RegisterShellHookWindow`.
pub const HSHELL_WINDOWACTIVATED: u32 = 0x0004;
pub const HSHELL_RUDEAPPACTIVATED: u32 = 0x8004;
/// Taskbar attention flash (`HSHELL_REDRAW | HSHELL_HIGHBIT`), emitted when apps like WeChat PC,
/// QQ, DingTalk, Feishu, or Telegram call `FlashWindow` / `FlashWindowEx`.
pub const HSHELL_FLASH: u32 = 0x8006;

const WM_UIA_INSPECT_POPUP: u32 = WM_APP + 91;
const POPUP_KIND_SYSTEM_TOAST: isize = 1;
const POPUP_KIND_IM_ALERT: isize = 2;

thread_local! {
    static UIA_THREAD_ID_LOCAL: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

pub enum NotificationWorkerEvent {
    Snapshot {
        items: Vec<SystemNotification>,
        status: NotificationListenerStatus,
    },
    LiveToast {
        app_id: String,
        app_name: String,
        title: String,
        body: String,
        arrived_at_ms: i64,
        source_hwnd: isize,
        source_pid: u32,
        source_exe: Option<String>,
    },
    Status(NotificationListenerStatus),
}

#[derive(Debug, Clone)]
pub struct WindowOriginInfo {
    pub hwnd_raw: isize,
    pub pid: u32,
    pub exe_path: String,
    pub window_title: String,
    pub is_foreground: bool,
}

/// Registers `hwnd` to receive native Win32 ShellHook notifications (`HSHELL_FLASH`,
/// `HSHELL_WINDOWACTIVATED`) and returns the dynamic `SHELLHOOK` window message ID.
pub fn install_shell_hook(hwnd: HWND) -> Option<u32> {
    if hwnd.is_invalid() {
        return None;
    }
    unsafe {
        let msg = RegisterWindowMessageW(w!("SHELLHOOK"));
        if msg == 0 {
            return None;
        }
        if RegisterShellHookWindow(hwnd).as_bool() {
            Some(msg)
        } else {
            None
        }
    }
}

/// Unregisters `hwnd` from Win32 ShellHook notifications on shutdown.
pub fn uninstall_shell_hook(hwnd: HWND) {
    if !hwnd.is_invalid() {
        unsafe {
            let _ = DeregisterShellHookWindow(hwnd);
        }
    }
}

fn query_pid_exe_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let proc_h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 520];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            proc_h,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(proc_h);
        if ok && size > 0 {
            Some(String::from_utf16_lossy(&buf[..size as usize]))
        } else {
            None
        }
    }
}

fn read_hwnd_title(hwnd: HWND) -> String {
    unsafe {
        let mut buf = [0u16; 256];
        let len = GetWindowTextW(hwnd, &mut buf);
        if len > 0 {
            String::from_utf16_lossy(&buf[..len as usize])
        } else {
            String::new()
        }
    }
}

/// Exact compare of a UTF-16 buffer against an ASCII literal (no allocation).
#[inline]
fn wide_eq_ascii(buf: &[u16], s: &str) -> bool {
    buf.len() == s.len() && buf.iter().zip(s.bytes()).all(|(&w, b)| w == b as u16)
}

fn read_hwnd_class(hwnd: HWND) -> String {
    unsafe {
        let mut buf = [0u16; 128];
        let len = GetClassNameW(hwnd, &mut buf);
        if len > 0 {
            String::from_utf16_lossy(&buf[..len as usize])
        } else {
            String::new()
        }
    }
}

/// Inspects a window handle reported by `HSHELL_FLASH` or `HSHELL_WINDOWACTIVATED`.
/// Returns `None` for invalid handles or ClipIsland's own process.
pub fn inspect_window_origin(hwnd: HWND) -> Option<WindowOriginInfo> {
    if hwnd.is_invalid() {
        return None;
    }
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return None;
        }
        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == GetCurrentProcessId() {
            return None;
        }
        let fg = GetForegroundWindow();
        let mut fg_pid: u32 = 0;
        if !fg.is_invalid() {
            let _ = GetWindowThreadProcessId(fg, Some(&mut fg_pid));
        }
        let is_foreground = fg == hwnd || fg_pid == pid;
        let exe_path = query_pid_exe_path(pid).unwrap_or_default();
        let window_title = read_hwnd_title(hwnd);
        Some(WindowOriginInfo {
            hwnd_raw: hwnd.0 as isize,
            pid,
            exe_path,
            window_title,
            is_foreground,
        })
    }
}

fn is_wechat_exe_leaf(path: &str) -> bool {
    let leaf = path
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase();
    matches!(leaf.as_str(), "weixin.exe" | "wechat.exe")
}

/// Brings the originating application window of `notif` to the foreground safely.
///
/// For desktop WeChat (`Weixin.exe` / `WeChat.exe`), avoids directly forcing `SW_SHOW` on a
/// tray-hidden Qt window (which causes blank white rendering in WeChat 4.x) by invoking the
/// client's registered `weixin://` protocol handler when hidden to tray, while directly
/// restoring visible/minimized or multi-instance windows.
pub fn activate_notification_window(notif: &SystemNotification) -> bool {
    unsafe {
        if notif.is_wechat_family() {
            struct WeChatScan {
                target_pid: u32,
                all_main_hwnds: Vec<(HWND, u32)>,
            }
            unsafe extern "system" fn enum_wechat_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
                let scan = &mut *(lparam.0 as *mut WeChatScan);
                let mut rc = RECT::default();
                if GetWindowRect(hwnd, &mut rc).is_ok() {
                    let w = rc.right - rc.left;
                    let h = rc.bottom - rc.top;
                    // Skip tiny login / helper / tooltip windows
                    if (w >= 420 && h >= 320) || IsIconic(hwnd).as_bool() {
                        let mut pid: u32 = 0;
                        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
                        if pid != 0 {
                            if let Some(exe) = query_pid_exe_path(pid) {
                                if is_wechat_exe_leaf(&exe) {
                                    scan.all_main_hwnds.push((hwnd, pid));
                                }
                            }
                        }
                    }
                }
                let _ = scan.target_pid;
                BOOL(1)
            }

            let mut scan = WeChatScan {
                target_pid: notif.source_pid,
                all_main_hwnds: Vec::new(),
            };
            let _ = EnumWindows(
                Some(enum_wechat_cb),
                LPARAM(&mut scan as *mut WeChatScan as isize),
            );

            let multi_instance = {
                let mut pids: Vec<u32> = scan.all_main_hwnds.iter().map(|(_, p)| *p).collect();
                pids.sort_unstable();
                pids.dedup();
                pids.len() > 1
            };

            let candidate = if notif.source_hwnd != 0 {
                let h = HWND(notif.source_hwnd as *mut core::ffi::c_void);
                if IsWindow(h).as_bool() {
                    Some(h)
                } else {
                    None
                }
            } else {
                None
            }
            .or_else(|| {
                if notif.source_pid != 0 {
                    scan.all_main_hwnds
                        .iter()
                        .find(|(_, p)| *p == notif.source_pid)
                        .map(|(h, _)| *h)
                } else {
                    None
                }
            })
            .or_else(|| {
                scan.all_main_hwnds
                    .iter()
                    .find(|(h, _)| IsWindowVisible(*h).as_bool() || IsIconic(*h).as_bool())
                    .or_else(|| scan.all_main_hwnds.first())
                    .map(|(h, _)| *h)
            });

            if let Some(h) = candidate {
                let visible_or_minimized = IsWindowVisible(h).as_bool() || IsIconic(h).as_bool();
                if visible_or_minimized {
                    if IsIconic(h).as_bool() {
                        let _ = ShowWindow(h, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(h);
                    let _ = BringWindowToTop(h);
                    return true;
                }
                if multi_instance {
                    // Multi-account hidden tray fallback: try protocol first
                    let res = ShellExecuteW(
                        HWND::default(),
                        w!("open"),
                        w!("weixin://"),
                        PCWSTR::null(),
                        PCWSTR::null(),
                        SW_SHOWNORMAL,
                    );
                    if (res.0 as isize) > 32 {
                        return true;
                    }
                }
            }

            // Standard single-instance or tray-hidden WeChat: invoke `weixin://` so WeChat itself
            // restores and repaints its Qt surface cleanly without white-screening.
            let res = ShellExecuteW(
                HWND::default(),
                w!("open"),
                w!("weixin://"),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
            if (res.0 as isize) > 32 {
                return true;
            }
        }

        // General desktop application activation by HWND or PID
        let target = if notif.source_hwnd != 0 {
            let h = HWND(notif.source_hwnd as *mut core::ffi::c_void);
            if IsWindow(h).as_bool() {
                Some(h)
            } else {
                None
            }
        } else {
            None
        }
        .or_else(|| find_main_window_by_pid(notif.source_pid));

        if let Some(h) = target {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            } else if !IsWindowVisible(h).as_bool() {
                let _ = ShowWindow(h, SW_SHOW);
            }
            let _ = SetForegroundWindow(h);
            let _ = BringWindowToTop(h);
            return true;
        }
        false
    }
}

unsafe fn find_main_window_by_pid(target_pid: u32) -> Option<HWND> {
    if target_pid == 0 {
        return None;
    }
    struct PidSearch {
        pid: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let s = &mut *(lparam.0 as *mut PidSearch);
        if IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            let mut p: u32 = 0;
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut p));
            if p == s.pid {
                let mut rc = RECT::default();
                if GetWindowRect(hwnd, &mut rc).is_ok()
                    && ((rc.right - rc.left) >= 160 || IsIconic(hwnd).as_bool())
                {
                    s.found = Some(hwnd);
                    return BOOL(0);
                }
            }
        }
        BOOL(1)
    }
    let mut s = PidSearch {
        pid: target_pid,
        found: None,
    };
    let _ = EnumWindows(Some(cb), LPARAM(&mut s as *mut PidSearch as isize));
    s.found
}

/// Multi-channel Windows notification watcher:
/// 1. Event-driven + WAL-index-aware `wpndatabase.db` reader (`WpnToast`)
/// 2. Real-time WinEvent + UI Automation ephemeral Toast & IM call/alert popup watcher (`LiveToast`)
/// (Combined with `island_window`'s `RegisterShellHookWindow` `HSHELL_FLASH` channel).
pub struct NotificationWatcher {
    stop_event: isize,
    uia_thread_id: Arc<AtomicU32>,
    uia_active: Arc<AtomicBool>,
    events: Arc<Mutex<VecDeque<NotificationWorkerEvent>>>,
    status: Arc<Mutex<NotificationListenerStatus>>,
    worker: Option<JoinHandle<()>>,
    uia_worker: Option<JoinHandle<()>>,
}

impl NotificationWatcher {
    pub fn start(target_hwnd: HWND, limit: usize, shell_hook_active: bool) -> Self {
        let hwnd_raw = target_hwnd.0 as isize;
        let events = Arc::new(Mutex::new(VecDeque::new()));
        let initial_status = NotificationListenerStatus {
            watching: true,
            db_found: false,
            shell_hook_active,
            live_uia_active: false,
            total_synced: 0,
            last_error: None,
        };
        let status = Arc::new(Mutex::new(initial_status));
        let stop_handle = unsafe { CreateEventW(None, true, false, None).unwrap_or_default() };
        let stop_raw = stop_handle.0 as isize;

        let uia_thread_id = Arc::new(AtomicU32::new(0));
        let uia_active = Arc::new(AtomicBool::new(false));

        let events_uia = Arc::clone(&events);
        let tid_uia = Arc::clone(&uia_thread_id);
        let active_uia = Arc::clone(&uia_active);
        let uia_worker = thread::Builder::new()
            .name("clipisland-uia-toast".into())
            .spawn(move || {
                run_live_uia_toast_loop(hwnd_raw, tid_uia, active_uia, events_uia);
            })
            .ok();

        let events_bg = Arc::clone(&events);
        let status_bg = Arc::clone(&status);
        let active_bg = Arc::clone(&uia_active);
        let worker = thread::Builder::new()
            .name("clipisland-wpn-watch".into())
            .spawn(move || {
                run_watcher_loop(
                    hwnd_raw,
                    stop_raw,
                    limit.clamp(20, 200),
                    shell_hook_active,
                    active_bg,
                    events_bg,
                    status_bg,
                );
            })
            .ok();

        Self {
            stop_event: stop_raw,
            uia_thread_id,
            uia_active,
            events,
            status,
            worker,
            uia_worker,
        }
    }

    pub fn drain_events(&self) -> Vec<NotificationWorkerEvent> {
        let mut out = Vec::new();
        if let Ok(mut q) = self.events.lock() {
            while let Some(ev) = q.pop_front() {
                out.push(ev);
            }
        }
        out
    }

    pub fn current_status(&self) -> NotificationListenerStatus {
        self.status
            .lock()
            .map(|mut s| {
                s.live_uia_active = self.uia_active.load(Ordering::Acquire);
                s.clone()
            })
            .unwrap_or_default()
    }
}

impl Drop for NotificationWatcher {
    fn drop(&mut self) {
        if self.stop_event != 0 {
            unsafe {
                let _ = SetEvent(HANDLE(self.stop_event as *mut core::ffi::c_void));
            }
        }
        let uia_tid = self.uia_thread_id.swap(0, Ordering::AcqRel);
        if uia_tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(uia_tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.uia_worker.take() {
            let _ = handle.join();
        }
        if self.stop_event != 0 {
            unsafe {
                let _ = CloseHandle(HANDLE(self.stop_event as *mut core::ffi::c_void));
            }
            self.stop_event = 0;
        }
    }
}

fn resolve_wpn_dir() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(
        PathBuf::from(local)
            .join("Microsoft")
            .join("Windows")
            .join("Notifications"),
    )
}

fn push_event(
    hwnd_raw: isize,
    events: &Arc<Mutex<VecDeque<NotificationWorkerEvent>>>,
    status_slot: &Arc<Mutex<NotificationListenerStatus>>,
    status: NotificationListenerStatus,
    items: Option<Vec<SystemNotification>>,
) {
    if let Ok(mut st) = status_slot.lock() {
        *st = status.clone();
    }
    if let Ok(mut q) = events.lock() {
        match items {
            Some(list) => q.push_back(NotificationWorkerEvent::Snapshot { items: list, status }),
            None => q.push_back(NotificationWorkerEvent::Status(status)),
        }
    }
    unsafe {
        let _ = PostMessageW(
            HWND(hwnd_raw as *mut core::ffi::c_void),
            WM_NOTIFICATIONS_UPDATED,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

/// Reads the 96-byte SQLite WAL-index header (`wpndatabase.db-shm` `WalIndexHdr` containing
/// `iChange` & `mxFrame`, updated on EVERY committed transaction even when NTFS delays directory
/// metadata updates on `wpndatabase.db-wal`) plus `.db` / `-wal` byte lengths.
struct WpnPaths {
    db: PathBuf,
    wal: PathBuf,
    shm: PathBuf,
}

impl WpnPaths {
    fn new(db: PathBuf) -> Self {
        let wal = db.with_file_name("wpndatabase.db-wal");
        let shm = db.with_file_name("wpndatabase.db-shm");
        Self { db, wal, shm }
    }
}

/// Paths are precomputed once so the periodic header check performs no heap allocation.
fn compute_wpn_wal_signature(paths: &WpnPaths) -> (u64, u64, [u8; 96]) {
    let (db_path, wal_path, shm_path) = (&paths.db, &paths.wal, &paths.shm);
    let db_len = fs::metadata(db_path).map(|m| m.len()).unwrap_or(0);
    let wal_len = fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
    let mut header = [0u8; 96];

    let share_all = (FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0;
    if let Ok(mut f) = OpenOptions::new()
        .read(true)
        .share_mode(share_all)
        .open(shm_path)
    {
        let _ = f.read(&mut header);
    } else if let Ok(mut f) = OpenOptions::new()
        .read(true)
        .share_mode(share_all)
        .open(wal_path)
    {
        let _ = f.read(&mut header[..32]);
    }
    (db_len, wal_len, header)
}

/// Reads `wpndatabase.db` preferring an isolated private copy of `db + db-wal` whenever an active
/// non-empty WAL exists so uncommitted-to-main-db WAL frames are always visible without clashing
/// with `WpnUserService`'s shared-memory locks.
fn read_wpn_with_snapshot_fallback(
    db_path: &Path,
    limit: usize,
) -> Result<Vec<SystemNotification>, String> {
    let src_wal = db_path.with_file_name("wpndatabase.db-wal");
    let wal_non_empty = fs::metadata(&src_wal)
        .map(|m| m.len() > 32)
        .unwrap_or(false);

    let try_private_snapshot = || -> Result<Vec<SystemNotification>, String> {
        let snap_dir =
            std::env::temp_dir().join(format!("clipisland-wpn-snap-{}", std::process::id()));
        fs::create_dir_all(&snap_dir).map_err(|e| format!("创建通知快照目录失败: {e}"))?;
        let dst_db = snap_dir.join("wpndatabase.db");
        let dst_wal = snap_dir.join("wpndatabase.db-wal");
        let dst_shm = snap_dir.join("wpndatabase.db-shm");

        // Remove any old -shm so SQLite reconstructs a clean WAL index directly from dst_wal.
        let _ = fs::remove_file(&dst_shm);
        fs::copy(db_path, &dst_db).map_err(|e| format!("复制通知库快照失败: {e}"))?;
        if src_wal.exists() {
            let _ = fs::copy(&src_wal, &dst_wal);
        } else {
            let _ = fs::remove_file(&dst_wal);
        }
        read_wpn_notifications(&dst_db, limit)
    };

    if wal_non_empty {
        if let Ok(list) = try_private_snapshot() {
            return Ok(list);
        }
    }
    match read_wpn_notifications(db_path, limit) {
        Ok(list) => Ok(list),
        Err(direct_err) => try_private_snapshot().map_err(|_| direct_err),
    }
}

fn run_watcher_loop(
    hwnd_raw: isize,
    stop_raw: isize,
    limit: usize,
    shell_hook_active: bool,
    uia_active: Arc<AtomicBool>,
    events: Arc<Mutex<VecDeque<NotificationWorkerEvent>>>,
    status_slot: Arc<Mutex<NotificationListenerStatus>>,
) {
    let stop_handle = HANDLE(stop_raw as *mut core::ffi::c_void);
    let Some(wpn_dir) = resolve_wpn_dir() else {
        push_event(
            hwnd_raw,
            &events,
            &status_slot,
            NotificationListenerStatus {
                watching: false,
                db_found: false,
                shell_hook_active,
                live_uia_active: uia_active.load(Ordering::Acquire),
                total_synced: 0,
                last_error: Some("无法定位 %LOCALAPPDATA% 通知目录".into()),
            },
            None,
        );
        return;
    };
    let wpn_paths = WpnPaths::new(wpn_dir.join("wpndatabase.db"));
    let db_path = wpn_paths.db.clone();
    let mut last_sig = compute_wpn_wal_signature(&wpn_paths);

    // 1. Initial quiet hydration read
    let mut last_status = match read_wpn_with_snapshot_fallback(&db_path, limit) {
        Ok(list) => {
            let st = NotificationListenerStatus {
                watching: true,
                db_found: true,
                shell_hook_active,
                live_uia_active: uia_active.load(Ordering::Acquire),
                total_synced: list.len(),
                last_error: None,
            };
            push_event(hwnd_raw, &events, &status_slot, st.clone(), Some(list));
            st
        }
        Err(err) => {
            let st = NotificationListenerStatus {
                watching: true,
                db_found: db_path.exists(),
                shell_hook_active,
                live_uia_active: uia_active.load(Ordering::Acquire),
                total_synced: 0,
                last_error: Some(err),
            };
            push_event(hwnd_raw, &events, &status_slot, st.clone(), None);
            st
        }
    };

    // 2. Open Notifications folder for overlapped ReadDirectoryChangesW + fast 1.5s shm-header check
    let dir_wide: Vec<u16> = OsStr::new(wpn_dir.as_os_str())
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dir_handle = unsafe {
        CreateFileW(
            PCWSTR(dir_wide.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            None,
        )
    };
    let Ok(dir_handle) = dir_handle else {
        last_status.watching = false;
        last_status.live_uia_active = uia_active.load(Ordering::Acquire);
        last_status.last_error = Some("无法监听 Windows 通知目录".into());
        push_event(hwnd_raw, &events, &status_slot, last_status, None);
        return;
    };

    let io_event = unsafe { CreateEventW(None, true, false, None).unwrap_or_default() };
    if io_event.is_invalid() {
        unsafe {
            let _ = CloseHandle(dir_handle);
        }
        return;
    }

    let mut buf = vec![0u8; 16 * 1024];
    let filter = FILE_NOTIFY_CHANGE_LAST_WRITE
        | FILE_NOTIFY_CHANGE_SIZE
        | FILE_NOTIFY_CHANGE_FILE_NAME;

    let mut issued = false;
    let mut overlapped = OVERLAPPED::default();

    loop {
        if !issued {
            unsafe {
                let _ = ResetEvent(io_event);
            }
            overlapped = OVERLAPPED {
                hEvent: io_event,
                ..Default::default()
            };
            issued = unsafe {
                ReadDirectoryChangesW(
                    dir_handle,
                    buf.as_mut_ptr() as *mut core::ffi::c_void,
                    buf.len() as u32,
                    false,
                    filter,
                    None,
                    Some(&mut overlapped),
                    None,
                )
                .is_ok()
            };
            if !issued {
                let wait = unsafe { WaitForSingleObject(stop_handle, 3_000) };
                if wait == WAIT_OBJECT_0 {
                    break;
                }
                continue;
            }
        }

        // Wake immediately on directory change OR check 96-byte WAL-index header every 1.5s
        // without canceling the pending overlapped ReadDirectoryChangesW I/O request!
        let handles = [stop_handle, io_event];
        let wait = unsafe { WaitForMultipleObjects(&handles, false, 1_500) };
        if wait == WAIT_OBJECT_0 {
            unsafe {
                let _ = CancelIoEx(dir_handle, Some(&overlapped));
            }
            break;
        }

        let mut should_read = false;
        if wait.0 == WAIT_OBJECT_0.0 + 1 {
            issued = false;
            let mut bytes_returned: u32 = 0;
            let ok = unsafe {
                GetOverlappedResult(dir_handle, &overlapped, &mut bytes_returned, false).is_ok()
            };
            if ok && bytes_returned > 0 {
                should_read = buffer_mentions_wpn_db(&buf[..bytes_returned as usize]);
            } else {
                should_read = true;
            }
        } else if wait == WAIT_TIMEOUT {
            let cur_sig = compute_wpn_wal_signature(&wpn_paths);
            if cur_sig != last_sig {
                last_sig = cur_sig;
                should_read = true;
            } else {
                // Propagate live_uia_active flip once if UIA finished initializing after first read
                let cur_uia = uia_active.load(Ordering::Acquire);
                if cur_uia != last_status.live_uia_active {
                    last_status.live_uia_active = cur_uia;
                    push_event(hwnd_raw, &events, &status_slot, last_status.clone(), None);
                }
            }
        }

        if !should_read {
            continue;
        }

        // 120ms debounce so SQLite WAL frames flush cleanly before our snapshot read.
        let deb = unsafe { WaitForSingleObject(stop_handle, 120) };
        if deb == WAIT_OBJECT_0 {
            unsafe {
                if issued {
                    let _ = CancelIoEx(dir_handle, Some(&overlapped));
                }
            }
            break;
        }
        last_sig = compute_wpn_wal_signature(&wpn_paths);

        match read_wpn_with_snapshot_fallback(&db_path, limit) {
            Ok(list) => {
                last_status = NotificationListenerStatus {
                    watching: true,
                    db_found: true,
                    shell_hook_active,
                    live_uia_active: uia_active.load(Ordering::Acquire),
                    total_synced: list.len(),
                    last_error: None,
                };
                push_event(hwnd_raw, &events, &status_slot, last_status.clone(), Some(list));
            }
            Err(err) => {
                last_status = NotificationListenerStatus {
                    watching: true,
                    db_found: db_path.exists(),
                    shell_hook_active,
                    live_uia_active: uia_active.load(Ordering::Acquire),
                    total_synced: last_status.total_synced,
                    last_error: Some(err),
                };
                push_event(hwnd_raw, &events, &status_slot, last_status.clone(), None);
            }
        }
    }

    unsafe {
        let _ = CloseHandle(io_event);
        let _ = CloseHandle(dir_handle);
    }
}

fn buffer_mentions_wpn_db(buf: &[u8]) -> bool {
    let mut offset = 0usize;
    let hdr_size = std::mem::size_of::<FILE_NOTIFY_INFORMATION>();
    while offset + hdr_size <= buf.len() {
        let info = unsafe { &*(buf.as_ptr().add(offset) as *const FILE_NOTIFY_INFORMATION) };
        let _action: FILE_ACTION = info.Action;
        let name_bytes = info.FileNameLength as usize;
        let name_start = offset + std::mem::offset_of!(FILE_NOTIFY_INFORMATION, FileName);
        if name_start + name_bytes <= buf.len() && name_bytes >= 2 {
            let units = name_bytes / 2;
            let slice = unsafe {
                std::slice::from_raw_parts(buf.as_ptr().add(name_start) as *const u16, units)
            };
            let name = String::from_utf16_lossy(slice).to_ascii_lowercase();
            if name.starts_with("wpndatabase.db") {
                return true;
            }
        }
        if info.NextEntryOffset == 0 {
            break;
        }
        offset = offset.saturating_add(info.NextEntryOffset as usize);
    }
    false
}

// ============================================================================
// Channel 3: Real-Time Ephemeral Toast Banner & IM Alert Popup UIA Listener
// ============================================================================

unsafe extern "system" fn toast_winevent_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    if event != EVENT_OBJECT_SHOW || id_object != OBJID_WINDOW.0 || id_child != 0 || hwnd.is_invalid()
    {
        return;
    }

    // Stack buffer + ASCII compare: this hook fires for every window shown system-wide, so the
    // common (non-matching) path stays allocation-free.
    let mut cls_buf = [0u16; 64];
    let cls_len = GetClassNameW(hwnd, &mut cls_buf);
    if cls_len <= 0 {
        return;
    }
    let cls = &cls_buf[..cls_len as usize];

    let kind = if wide_eq_ascii(cls, "Windows.UI.Core.CoreWindow")
        || wide_eq_ascii(cls, "XamlExplorerHostIslandWindow")
    {
        let mut rc = RECT::default();
        if GetWindowRect(hwnd, &mut rc).is_err() {
            return;
        }
        let w = rc.right - rc.left;
        let h = rc.bottom - rc.top;
        // Toast popups are compact horizontal cards (~364x108 at 100% DPI up to ~740x480 at 200% DPI);
        // reject full-screen Start Menu, Search, or Action Center sidebars.
        if !(180..=780).contains(&w) || !(42..=500).contains(&h) {
            return;
        }
        POPUP_KIND_SYSTEM_TOAST
    } else if [
        "AudioWnd",
        "VideoVoipWnd",
        "VoipTrayWnd",
        "WeChatNotifyWnd",
        "ChatMsgWnd",
        "AlertWindow",
    ]
    .iter()
    .any(|name| wide_eq_ascii(cls, name))
    {
        POPUP_KIND_IM_ALERT
    } else {
        return;
    };

    let tid = UIA_THREAD_ID_LOCAL.with(|c| c.get());
    if tid != 0 {
        let _ = PostThreadMessageW(
            tid,
            WM_UIA_INSPECT_POPUP,
            WPARAM(hwnd.0 as usize),
            LPARAM(kind),
        );
    }
}

fn is_toast_chrome_label(s: &str) -> bool {
    matches!(
        s.trim(),
        ""
            | "关闭"
            | "Close"
            | "消除"
            | "Dismiss"
            | "设置"
            | "Settings"
            | "所有设置"
            | "通知设置"
            | "更多选项"
            | "More options"
            | "Snooze"
            | "推迟"
    )
}

unsafe fn collect_uia_text_nodes(
    walker: &IUIAutomationTreeWalker,
    el: &IUIAutomationElement,
    depth: usize,
    visited: &mut usize,
    out: &mut Vec<String>,
) {
    if depth > 8 || *visited >= 72 || out.len() >= 10 {
        return;
    }
    *visited += 1;

    if let Ok(ct) = el.CurrentControlType() {
        if ct == UIA_TextControlTypeId {
            if let Ok(bstr) = el.CurrentName() {
                let text = bstr.to_string();
                let trimmed = text.trim();
                if !is_toast_chrome_label(trimmed) && out.last().map(String::as_str) != Some(trimmed)
                {
                    out.push(trimmed.to_string());
                }
            }
        }
    }

    let Ok(mut child) = walker.GetFirstChildElement(el) else {
        return;
    };
    loop {
        collect_uia_text_nodes(walker, &child, depth + 1, visited, out);
        if *visited >= 72 || out.len() >= 10 {
            break;
        }
        match walker.GetNextSiblingElement(&child) {
            Ok(next) => child = next,
            Err(_) => break,
        }
    }
}

fn parse_live_system_toast_texts(texts: &[String]) -> Option<(String, String, String)> {
    match texts.len() {
        0 => None,
        1 => Some(("系统通知".to_string(), texts[0].clone(), String::new())),
        2 => {
            let app = resolve_app_display_name(&texts[0], None);
            Some((app, texts[1].clone(), String::new()))
        }
        _ => {
            let app = resolve_app_display_name(&texts[0], None);
            let title = texts[1].clone();
            let body = texts[2..].join("\n");
            Some((app, title, body))
        }
    }
}

fn run_live_uia_toast_loop(
    island_hwnd_raw: isize,
    tid_slot: Arc<AtomicU32>,
    active_flag: Arc<AtomicBool>,
    events: Arc<Mutex<VecDeque<NotificationWorkerEvent>>>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        // Ensure thread message queue exists before publishing our thread ID
        let mut init_msg = MSG::default();
        let _ = PeekMessageW(&mut init_msg, None, 0, 0, PM_NOREMOVE);
        let my_tid = GetCurrentThreadId();
        UIA_THREAD_ID_LOCAL.with(|c| c.set(my_tid));
        tid_slot.store(my_tid, Ordering::Release);

        let uia: Option<IUIAutomation> =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok();
        let hook = SetWinEventHook(
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_SHOW,
            None,
            Some(toast_winevent_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );

        if uia.is_some() && !hook.is_invalid() {
            active_flag.store(true, Ordering::Release);
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if msg.message == WM_UIA_INSPECT_POPUP {
                let popup_hwnd = HWND(msg.wParam.0 as *mut core::ffi::c_void);
                let kind = msg.lParam.0;
                // Brief 85ms settle so XAML / popup text controls finish binding
                thread::sleep(Duration::from_millis(85));
                if !IsWindow(popup_hwnd).as_bool() || !IsWindowVisible(popup_hwnd).as_bool() {
                    continue;
                }
                let mut pid: u32 = 0;
                let _ = GetWindowThreadProcessId(popup_hwnd, Some(&mut pid));
                if pid == 0 || pid == GetCurrentProcessId() {
                    continue;
                }
                let exe_path = query_pid_exe_path(pid).unwrap_or_default();
                let exe_leaf = exe_path
                    .rsplit(['\\', '/'])
                    .next()
                    .unwrap_or(&exe_path)
                    .to_ascii_lowercase();

                if kind == POPUP_KIND_SYSTEM_TOAST {
                    // Only read actual Windows Toast host windows (`ShellExperienceHost.exe`)
                    if exe_leaf != "shellexperiencehost.exe" {
                        continue;
                    }
                    let Some(ref uia_ref) = uia else {
                        continue;
                    };
                    let (Ok(root), Ok(walker)) =
                        (uia_ref.ElementFromHandle(popup_hwnd), uia_ref.ControlViewWalker())
                    else {
                        continue;
                    };
                    let mut texts = Vec::new();
                    let mut visited = 0usize;
                    collect_uia_text_nodes(&walker, &root, 0, &mut visited, &mut texts);
                    if let Some((app_name, title, body)) = parse_live_system_toast_texts(&texts) {
                        let now_ms = chrono::Utc::now().timestamp_millis();
                        if let Ok(mut q) = events.lock() {
                            q.push_back(NotificationWorkerEvent::LiveToast {
                                app_id: app_name.clone(),
                                app_name,
                                title,
                                body,
                                arrived_at_ms: now_ms,
                                source_hwnd: 0,
                                source_pid: 0,
                                source_exe: None,
                            });
                        }
                        let _ = PostMessageW(
                            HWND(island_hwnd_raw as *mut core::ffi::c_void),
                            WM_NOTIFICATIONS_UPDATED,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                } else if kind == POPUP_KIND_IM_ALERT {
                    let cls = read_hwnd_class(popup_hwnd);
                    let app_name = resolve_app_display_name(&exe_path, None);
                    let mut texts = Vec::new();
                    if let Some(ref uia_ref) = uia {
                        if let (Ok(root), Ok(walker)) =
                            (uia_ref.ElementFromHandle(popup_hwnd), uia_ref.ControlViewWalker())
                        {
                            let mut visited = 0usize;
                            collect_uia_text_nodes(&walker, &root, 0, &mut visited, &mut texts);
                        }
                    }
                    let (title, body) = if !texts.is_empty() {
                        let t = texts[0].clone();
                        let b = if texts.len() > 1 {
                            texts[1..].join(" · ")
                        } else {
                            format!("点击直接打开{app_name}")
                        };
                        (t, b)
                    } else if matches!(cls.as_str(), "AudioWnd" | "VideoVoipWnd" | "VoipTrayWnd") {
                        (
                            "语音 / 视频通话提醒".to_string(),
                            format!("点击直接打开{app_name}接听"),
                        )
                    } else {
                        let wt = read_hwnd_title(popup_hwnd);
                        if !wt.is_empty() && !wt.eq_ignore_ascii_case(&app_name) {
                            (wt, format!("点击直接打开{app_name}"))
                        } else {
                            ("收到新消息弹窗提醒".to_string(), format!("点击直接打开{app_name}"))
                        }
                    };
                    let now_ms = chrono::Utc::now().timestamp_millis();
                    if let Ok(mut q) = events.lock() {
                        q.push_back(NotificationWorkerEvent::LiveToast {
                            app_id: exe_path.clone(),
                            app_name,
                            title,
                            body,
                            arrived_at_ms: now_ms,
                            source_hwnd: popup_hwnd.0 as isize,
                            source_pid: pid,
                            source_exe: if exe_path.is_empty() {
                                None
                            } else {
                                Some(exe_path)
                            },
                        });
                    }
                    let _ = PostMessageW(
                        HWND(island_hwnd_raw as *mut core::ffi::c_void),
                        WM_NOTIFICATIONS_UPDATED,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        active_flag.store(false, Ordering::Release);
        UIA_THREAD_ID_LOCAL.with(|c| c.set(0));
        if !hook.is_invalid() {
            let _ = UnhookWinEvent(hook);
        }
        drop(uia);
        CoUninitialize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_toast_text_hierarchy_parses_app_title_and_body() {
        assert_eq!(parse_live_system_toast_texts(&[]), None);
        let one = parse_live_system_toast_texts(&["截图已保存到剪贴板".into()]).unwrap();
        assert_eq!(one, ("系统通知".into(), "截图已保存到剪贴板".into(), String::new()));

        let three = parse_live_system_toast_texts(&[
            "WeChat".into(),
            "研发群".into(),
            "下午三点评审".into(),
            "会议室 A".into(),
        ])
        .unwrap();
        assert_eq!(three.0, "微信");
        assert_eq!(three.1, "研发群");
        assert_eq!(three.2, "下午三点评审\n会议室 A");
    }

    #[test]
    fn toast_chrome_filter_strips_control_buttons() {
        assert!(is_toast_chrome_label("关闭"));
        assert!(is_toast_chrome_label("Dismiss"));
        assert!(is_toast_chrome_label("Settings"));
        assert!(!is_toast_chrome_label("收到一条新消息"));
    }
}
