//! Built-in lightweight Windows NTFS MFT/USN file search service & Named Pipe client.
//!
//! Single-binary dual-role design:
//! - `clipisland.exe --search-service` runs as the `ClipIslandSearch` Windows service (LocalSystem),
//!   initializing ONLY the compact NTFS MFT/USN index and `\\.\pipe\ClipIslandSearch` (zero UI/D2D/SQLite).
//! - `clipisland.exe --install-search-service` / `--uninstall-search-service` are invoked once via
//!   UAC (`ShellExecuteW("runas")`) when the user opts into or disables full-disk search.
//! - The unprivileged main UI process talks to the service over the Named Pipe using a zero-polling
//!   `Condvar`-parked background client thread (`FileSearchClient`).

use crate::platform_win::messages::WM_FILE_SEARCH_READY;
use clipisland_core::file_search::{
    CompactFileIndex, FileSearchHit, FileSearchRequest, FileSearchResponse, FileSearchStatus,
    VolumeIndex, SEARCH_PIPE_NAME, SEARCH_SERVICE_DISPLAY_NAME, SEARCH_SERVICE_NAME,
};
use std::collections::{HashSet, VecDeque};
use std::ffi::c_void;
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_HANDLE_EOF, ERROR_PIPE_CONNECTED,
    GENERIC_READ, HANDLE, HLOCAL, HWND, INVALID_HANDLE_VALUE, LPARAM, WPARAM,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, GetDriveTypeW, GetFileInformationByHandle, GetLogicalDrives,
    GetVolumeInformationW, ReadFile, WriteFile, BY_HANDLE_FILE_INFORMATION,
    FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Ioctl::{
    FSCTL_ENUM_USN_DATA, FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_USN_JOURNAL, MFT_ENUM_DATA_V0,
    READ_USN_JOURNAL_DATA_V0, USN_JOURNAL_DATA_V0, USN_REASON_CLOSE, USN_REASON_FILE_CREATE,
    USN_REASON_FILE_DELETE, USN_REASON_RENAME_NEW_NAME, USN_RECORD_V2,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::Services::{
    ChangeServiceConfigW, CloseServiceHandle, ControlService, CreateServiceW, DeleteService,
    OpenSCManagerW, OpenServiceW, QueryServiceStatus, RegisterServiceCtrlHandlerExW,
    SetServiceStatus, StartServiceCtrlDispatcherW, StartServiceW, SC_MANAGER_ALL_ACCESS,
    SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_AUTO_START, SERVICE_CONTROL_INTERROGATE,
    SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_ERROR_NORMAL, SERVICE_RUNNING,
    SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE,
    SERVICE_STOPPED, SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_HIDE};

const DRIVE_REMOVABLE_TYPE: u32 = 2;
const DRIVE_FIXED_TYPE: u32 = 3;
const NON_NTFS_SCAN_CAP: usize = 500_000;
const PIPE_BUF_BYTES: u32 = 65_536;
const SERVICE_ALL_ACCESS_MASK: u32 = 0x000F_01FF;
const SC_MANAGER_CONNECT_MASK: u32 = 0x0001;
const SERVICE_QUERY_STATUS_MASK: u32 = 0x0004;
const ERROR_JOURNAL_ENTRY_DELETED_CODE: u32 = 1181;
const ERROR_JOURNAL_NOT_ACTIVE_CODE: u32 = 1179;

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Checks process arguments for service lifecycle flags before any UI/SQLite initialization.
/// Returns `true` if a service command was handled and `main()` should exit immediately.
pub fn handle_cli_args() -> bool {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--search-service") {
        run_windows_service();
        return true;
    }
    if args.iter().any(|a| a == "--search-service-console") {
        run_service_core(Arc::new(AtomicBool::new(false)));
        return true;
    }
    if args.iter().any(|a| a == "--install-search-service") {
        let _ = install_and_start_service();
        return true;
    }
    if args.iter().any(|a| a == "--uninstall-search-service") {
        let _ = stop_and_uninstall_service();
        return true;
    }
    if args.iter().any(|a| a == "--restart-search-service") {
        let _ = restart_installed_service();
        return true;
    }
    false
}

/// Unprivileged check for whether `ClipIslandSearch` is currently registered with SCM.
pub fn is_service_installed() -> bool {
    let svc_name_w = to_wide_null(SEARCH_SERVICE_NAME);
    unsafe {
        let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT_MASK) else {
            return false;
        };
        let found = OpenServiceW(scm, PCWSTR(svc_name_w.as_ptr()), SERVICE_QUERY_STATUS_MASK);
        let installed = match found {
            Ok(svc) => {
                let _ = CloseServiceHandle(svc);
                true
            }
            Err(_) => false,
        };
        let _ = CloseServiceHandle(scm);
        installed
    }
}

/// Triggers a one-time UAC prompt to register and start `ClipIslandSearch` pointing at the
/// current executable.
pub fn request_install_service_elevated() -> bool {
    launch_self_elevated("--install-search-service")
}

/// Triggers a one-time UAC prompt to stop and unregister `ClipIslandSearch`.
pub fn request_uninstall_service_elevated() -> bool {
    launch_self_elevated("--uninstall-search-service")
}

/// Triggers a UAC prompt after a hot self-update to restart `ClipIslandSearch` on the new binary.
pub fn request_restart_service_elevated() -> bool {
    launch_self_elevated("--restart-search-service")
}

fn launch_self_elevated(flag: &str) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let exe_w = to_wide_null(&exe.to_string_lossy());
    let arg_w = to_wide_null(flag);
    unsafe {
        let res = ShellExecuteW(
            HWND::default(),
            w!("runas"),
            PCWSTR(exe_w.as_ptr()),
            PCWSTR(arg_w.as_ptr()),
            PCWSTR::null(),
            SW_HIDE,
        );
        (res.0 as isize) > 32
    }
}

fn install_and_start_service() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let bin_path = format!("\"{}\" --search-service", exe.to_string_lossy());
    let svc_name_w = to_wide_null(SEARCH_SERVICE_NAME);
    let disp_name_w = to_wide_null(SEARCH_SERVICE_DISPLAY_NAME);
    let bin_path_w = to_wide_null(&bin_path);

    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS)
            .map_err(|e| format!("OpenSCManagerW: {e}"))?;
        let svc = match OpenServiceW(scm, PCWSTR(svc_name_w.as_ptr()), SERVICE_ALL_ACCESS_MASK) {
            Ok(existing) => {
                let _ = ChangeServiceConfigW(
                    existing,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    PCWSTR(bin_path_w.as_ptr()),
                    PCWSTR::null(),
                    None,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    PCWSTR(disp_name_w.as_ptr()),
                );
                existing
            }
            Err(_) => {
                let created = CreateServiceW(
                    scm,
                    PCWSTR(svc_name_w.as_ptr()),
                    PCWSTR(disp_name_w.as_ptr()),
                    SERVICE_ALL_ACCESS_MASK,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    PCWSTR(bin_path_w.as_ptr()),
                    PCWSTR::null(),
                    None,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    PCWSTR::null(),
                );
                match created {
                    Ok(h) => h,
                    Err(e) => {
                        let _ = CloseServiceHandle(scm);
                        return Err(format!("CreateServiceW: {e}"));
                    }
                }
            }
        };
        let _ = StartServiceW(svc, None);
        let _ = CloseServiceHandle(svc);
        let _ = CloseServiceHandle(scm);
    }
    Ok(())
}

fn stop_and_uninstall_service() -> Result<(), String> {
    let svc_name_w = to_wide_null(SEARCH_SERVICE_NAME);
    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS)
            .map_err(|e| format!("OpenSCManagerW: {e}"))?;
        if let Ok(svc) = OpenServiceW(scm, PCWSTR(svc_name_w.as_ptr()), SERVICE_ALL_ACCESS_MASK) {
            let mut st = SERVICE_STATUS::default();
            let _ = ControlService(svc, SERVICE_CONTROL_STOP, &mut st);
            for _ in 0..20 {
                thread::sleep(Duration::from_millis(100));
                if st.dwCurrentState == SERVICE_STOPPED {
                    break;
                }
            }
            let _ = DeleteService(svc);
            let _ = CloseServiceHandle(svc);
        }
        let _ = CloseServiceHandle(scm);
    }
    Ok(())
}

/// Stops an existing `ClipIslandSearch` service, updates its binary path to the current
/// executable, and restarts it cleanly (used right after hot self-updates).
fn restart_installed_service() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let bin_path = format!("\"{}\" --search-service", exe.to_string_lossy());
    let svc_name_w = to_wide_null(SEARCH_SERVICE_NAME);
    let disp_name_w = to_wide_null(SEARCH_SERVICE_DISPLAY_NAME);
    let bin_path_w = to_wide_null(&bin_path);

    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS)
            .map_err(|e| format!("OpenSCManagerW: {e}"))?;
        if let Ok(svc) = OpenServiceW(scm, PCWSTR(svc_name_w.as_ptr()), SERVICE_ALL_ACCESS_MASK) {
            let mut st = SERVICE_STATUS::default();
            let _ = ControlService(svc, SERVICE_CONTROL_STOP, &mut st);
            for _ in 0..30 {
                if QueryServiceStatus(svc, &mut st).is_ok()
                    && st.dwCurrentState == SERVICE_STOPPED
                {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
            let _ = ChangeServiceConfigW(
                svc,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                PCWSTR(bin_path_w.as_ptr()),
                PCWSTR::null(),
                None,
                PCWSTR::null(),
                PCWSTR::null(),
                PCWSTR::null(),
                PCWSTR(disp_name_w.as_ptr()),
            );
            let _ = StartServiceW(svc, None);
            let _ = CloseServiceHandle(svc);
        }
        let _ = CloseServiceHandle(scm);
    }
    Ok(())
}

// ============================================================================
// Windows Service Control Manager (SCM) lifecycle
// ============================================================================

struct ServiceControlState {
    status_handle: isize,
    stop_flag: Arc<AtomicBool>,
}

static SVC_CTRL: OnceLock<Mutex<Option<ServiceControlState>>> = OnceLock::new();

fn report_service_status(state: SERVICE_STATUS_CURRENT_STATE, check_point: u32) {
    let handle_raw = SVC_CTRL
        .get()
        .and_then(|m| m.lock().ok().and_then(|g| g.as_ref().map(|s| s.status_handle)))
        .unwrap_or(0);
    if handle_raw == 0 {
        return;
    }
    let controls = if state == SERVICE_RUNNING {
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
    } else {
        0
    };
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: controls,
        dwWin32ExitCode: 0,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: check_point,
        dwWaitHint: if state == SERVICE_START_PENDING || state == SERVICE_STOP_PENDING {
            3_000
        } else {
            0
        },
    };
    unsafe {
        let _ = SetServiceStatus(SERVICE_STATUS_HANDLE(handle_raw as *mut c_void), &status);
    }
}

unsafe extern "system" fn service_ctrl_handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            report_service_status(SERVICE_STOP_PENDING, 1);
            if let Some(m) = SVC_CTRL.get() {
                if let Ok(g) = m.lock() {
                    if let Some(ref st) = *g {
                        st.stop_flag.store(true, Ordering::Release);
                    }
                }
            }
            // Wake the blocking pipe listener so it observes `stop_flag` immediately.
            let _ = send_pipe_request(&FileSearchRequest::Status);
            0
        }
        SERVICE_CONTROL_INTERROGATE => 0,
        _ => 0,
    }
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    let svc_name_w = to_wide_null(SEARCH_SERVICE_NAME);
    let stop_flag = Arc::new(AtomicBool::new(false));
    let Ok(handle) = RegisterServiceCtrlHandlerExW(
        PCWSTR(svc_name_w.as_ptr()),
        Some(service_ctrl_handler),
        None,
    ) else {
        return;
    };
    let cell = SVC_CTRL.get_or_init(|| Mutex::new(None));
    if let Ok(mut g) = cell.lock() {
        *g = Some(ServiceControlState {
            status_handle: handle.0 as isize,
            stop_flag: stop_flag.clone(),
        });
    }
    report_service_status(SERVICE_START_PENDING, 1);
    report_service_status(SERVICE_RUNNING, 0);
    run_service_core(stop_flag);
    report_service_status(SERVICE_STOPPED, 0);
}

fn run_windows_service() {
    let mut svc_name_w = to_wide_null(SEARCH_SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(svc_name_w.as_mut_ptr()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    unsafe {
        let _ = StartServiceCtrlDispatcherW(table.as_ptr());
    }
}

// ============================================================================
// NTFS MFT Enumeration + Blocking USN Journal Sync + Named Pipe Server
// ============================================================================

#[derive(Clone)]
struct ServiceRuntime {
    index: Arc<RwLock<CompactFileIndex>>,
    stop: Arc<AtomicBool>,
    rebuild_epoch: Arc<AtomicU64>,
    excluded_drives: Arc<RwLock<Vec<char>>>,
    active_watchers: Arc<Mutex<HashSet<char>>>,
    active_scans: Arc<Mutex<HashSet<char>>>,
    last_query: Arc<Mutex<Instant>>,
    compactor: Arc<Mutex<()>>,
}

impl ServiceRuntime {
    // Called from the drive's existing watcher. Journal records arriving during
    // packing are replayed by the same watcher when it resumes at next_usn.
    fn compact_if_idle(&self, drive: char) {
        let Ok(_slot) = self.compactor.try_lock() else {
            return;
        };
        if !self
            .last_query
            .lock()
            .is_ok_and(|last| last.elapsed() >= Duration::from_secs(15))
        {
            return;
        }
        let packed = {
            let Ok(index) = self.index.try_read() else {
                return;
            };
            if index.indexing {
                return;
            }
            index.prepare_compaction(drive)
        };
        if let Some(packed) = packed {
            if self.stop.load(Ordering::Acquire) || self.is_drive_excluded(drive) {
                return;
            }
            if let Ok(mut index) = self.index.write() {
                index.install_compaction(packed);
            }
        }
    }

    fn is_drive_excluded(&self, drive: char) -> bool {
        let up = drive.to_ascii_uppercase();
        self.excluded_drives
            .read()
            .map(|g| g.contains(&up))
            .unwrap_or(false)
    }

    fn set_excluded_drives(&self, drives: Vec<char>) -> Vec<char> {
        let mut norm: Vec<char> = drives
            .into_iter()
            .filter(|c| c.is_ascii_alphabetic())
            .map(|c| c.to_ascii_uppercase())
            .collect();
        norm.sort_unstable();
        norm.dedup();
        if let Ok(mut g) = self.excluded_drives.write() {
            *g = norm.clone();
        }
        norm
    }

    fn refresh_indexing_flag(&self) {
        let any_scanning = self
            .active_scans
            .lock()
            .map(|g| !g.is_empty())
            .unwrap_or(false);
        if let Ok(mut guard) = self.index.write() {
            guard.indexing = any_scanning;
        }
    }
}

struct WatcherSlotGuard {
    drive: char,
    active_watchers: Arc<Mutex<HashSet<char>>>,
}

impl Drop for WatcherSlotGuard {
    fn drop(&mut self) {
        if let Ok(mut g) = self.active_watchers.lock() {
            g.remove(&self.drive);
        }
    }
}

struct ScanSlotGuard {
    drive: char,
    rt: ServiceRuntime,
}

impl Drop for ScanSlotGuard {
    fn drop(&mut self) {
        if let Ok(mut g) = self.rt.active_scans.lock() {
            g.remove(&self.drive);
        }
        self.rt.refresh_indexing_flag();
    }
}

fn run_service_core(stop: Arc<AtomicBool>) {
    let rt = ServiceRuntime {
        index: Arc::new(RwLock::new(CompactFileIndex::new())),
        stop,
        rebuild_epoch: Arc::new(AtomicU64::new(0)),
        excluded_drives: Arc::new(RwLock::new(Vec::new())),
        active_watchers: Arc::new(Mutex::new(HashSet::new())),
        active_scans: Arc::new(Mutex::new(HashSet::new())),
        last_query: Arc::new(Mutex::new(Instant::now())),
        compactor: Arc::new(Mutex::new(())),
    };

    // Initial MFT scan on a background thread so the Named Pipe responds immediately (with
    // `indexing: true` status) instead of timing out the Service Control Manager.
    let scan_rt = rt.clone();
    let _ = thread::Builder::new()
        .name("clipisland-ntfs-index".into())
        .spawn(move || {
            let drives = discover_searchable_drives();
            if let Ok(mut guard) = scan_rt.index.write() {
                guard.set_available_volumes(drives.iter().map(|(d, _)| *d).collect());
            }
            scan_and_watch_drives(&scan_rt, drives);
        });

    run_named_pipe_server(rt);
}

fn discover_searchable_drives() -> Vec<(char, bool)> {
    let mut out = Vec::new();
    let mask = unsafe { GetLogicalDrives() };
    for i in 0..26u32 {
        if (mask & (1u32 << i)) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        // Skip legacy floppy drive slots A:/B: unless explicitly fixed
        let root_w = to_wide_null(&format!("{letter}:\\"));
        let dtype = unsafe { GetDriveTypeW(PCWSTR(root_w.as_ptr())) };
        if dtype != DRIVE_FIXED_TYPE && dtype != DRIVE_REMOVABLE_TYPE {
            continue;
        }
        if dtype == DRIVE_REMOVABLE_TYPE && (letter == 'A' || letter == 'B') {
            continue;
        }
        let mut fs_name = [0u16; 32];
        let ok = unsafe {
            GetVolumeInformationW(
                PCWSTR(root_w.as_ptr()),
                None,
                None,
                None,
                None,
                Some(&mut fs_name),
            )
            .is_ok()
        };
        if ok {
            let end = fs_name.iter().position(|&c| c == 0).unwrap_or(fs_name.len());
            let fs = String::from_utf16_lossy(&fs_name[..end]);
            let is_ntfs = fs.eq_ignore_ascii_case("NTFS");
            let is_supported = is_ntfs
                || fs.eq_ignore_ascii_case("exFAT")
                || fs.eq_ignore_ascii_case("FAT32")
                || fs.eq_ignore_ascii_case("FAT")
                || fs.eq_ignore_ascii_case("ReFS");
            if is_supported {
                out.push((letter, is_ntfs));
            }
        }
    }
    out
}

/// Fallback iterative directory walk for non-NTFS drives (exFAT, FAT32, ReFS) or removable
/// NTFS volumes without an active USN Journal.
fn scan_non_ntfs_volume(drive: char, rt: &ServiceRuntime) -> Option<VolumeIndex> {
    let root_path = std::path::PathBuf::from(format!("{drive}:\\"));
    if !root_path.exists() {
        return None;
    }
    let root_frn = 1u64;
    let mut vol = VolumeIndex::with_capacity(drive, root_frn, 8_192);
    let mut next_frn = 2u64;
    let mut stack: Vec<(std::path::PathBuf, u64)> = vec![(root_path, root_frn)];
    let mut scanned = 0usize;

    while let Some((dir_path, parent_frn)) = stack.pop() {
        if rt.stop.load(Ordering::Acquire)
            || rt.is_drive_excluded(drive)
            || scanned >= NON_NTFS_SCAN_CAP
        {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir_path) else {
            continue;
        };
        for entry in entries.flatten() {
            if rt.stop.load(Ordering::Acquire)
                || rt.is_drive_excluded(drive)
                || scanned >= NON_NTFS_SCAN_CAP
            {
                break;
            }
            let name_os = entry.file_name();
            let name = name_os.to_string_lossy();
            if name.is_empty() {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            // Avoid symlink loops on external/exFAT drives
            if ft.is_symlink() {
                continue;
            }
            let is_dir = ft.is_dir();
            if is_dir
                && (name.eq_ignore_ascii_case("$RECYCLE.BIN")
                    || name.eq_ignore_ascii_case("System Volume Information"))
            {
                continue;
            }
            let frn = next_frn;
            next_frn += 1;
            vol.upsert(frn, parent_frn, &name, is_dir);
            scanned += 1;
            if is_dir {
                stack.push((entry.path(), frn));
            }
        }
    }
    if rt.stop.load(Ordering::Acquire) || rt.is_drive_excluded(drive) {
        return None;
    }
    Some(vol)
}

fn open_volume_handle(drive: char) -> Option<HANDLE> {
    let vol_w = to_wide_null(&format!(r"\\.\{drive}:"));
    unsafe {
        CreateFileW(
            PCWSTR(vol_w.as_ptr()),
            GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            HANDLE::default(),
        )
        .ok()
        .filter(|h| !h.is_invalid() && *h != INVALID_HANDLE_VALUE)
    }
}

fn query_root_frn(drive: char) -> u64 {
    let root_w = to_wide_null(&format!("{drive}:\\"));
    unsafe {
        let Ok(h) = CreateFileW(
            PCWSTR(root_w.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            HANDLE::default(),
        ) else {
            return 5;
        };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        let frn = if GetFileInformationByHandle(h, &mut info).is_ok() {
            ((info.nFileIndexHigh as u64) << 32) | (info.nFileIndexLow as u64)
        } else {
            5
        };
        let _ = CloseHandle(h);
        if frn == 0 { 5 } else { frn }
    }
}

fn scan_ntfs_volume(drive: char, rt: &ServiceRuntime) -> Option<VolumeIndex> {
    if rt.stop.load(Ordering::Acquire) || rt.is_drive_excluded(drive) {
        return None;
    }
    let hvol = open_volume_handle(drive)?;
    let mut jdata = USN_JOURNAL_DATA_V0::default();
    let mut returned = 0u32;
    let journal_ok = unsafe {
        DeviceIoControl(
            hvol,
            FSCTL_QUERY_USN_JOURNAL,
            None,
            0,
            Some(&mut jdata as *mut USN_JOURNAL_DATA_V0 as *mut c_void),
            std::mem::size_of::<USN_JOURNAL_DATA_V0>() as u32,
            Some(&mut returned),
            None,
        )
        .is_ok()
    };
    if !journal_ok {
        unsafe {
            let _ = CloseHandle(hvol);
        }
        return None;
    }

    let root_frn = query_root_frn(drive);
    let mut vol = VolumeIndex::with_capacity(drive, root_frn, 65_536);
    vol.journal_id = jdata.UsnJournalID;
    vol.next_usn = jdata.NextUsn;

    let mut med = MFT_ENUM_DATA_V0 {
        StartFileReferenceNumber: 0,
        LowUsn: 0,
        HighUsn: jdata.NextUsn,
    };
    let mut buf = vec![0u8; 64 * 1024];

    loop {
        if rt.stop.load(Ordering::Acquire) || rt.is_drive_excluded(drive) {
            break;
        }
        let mut bytes_ret = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                hvol,
                FSCTL_ENUM_USN_DATA,
                Some(&med as *const MFT_ENUM_DATA_V0 as *const c_void),
                std::mem::size_of::<MFT_ENUM_DATA_V0>() as u32,
                Some(buf.as_mut_ptr() as *mut c_void),
                buf.len() as u32,
                Some(&mut bytes_ret),
                None,
            )
            .is_ok()
        };
        if !ok {
            let err = unsafe { GetLastError() };
            if err == ERROR_HANDLE_EOF {
                break;
            }
            break;
        }
        let total = bytes_ret as usize;
        if total <= 8 {
            break;
        }
        let next_start = u64::from_le_bytes(buf[0..8].try_into().unwrap_or([0; 8]));
        let mut offset = 8usize;
        while offset + std::mem::size_of::<USN_RECORD_V2>() <= total {
            let rec = unsafe { &*(buf.as_ptr().add(offset) as *const USN_RECORD_V2) };
            let rec_len = rec.RecordLength as usize;
            if rec_len == 0 || offset + rec_len > total {
                break;
            }
            let name_off = offset + rec.FileNameOffset as usize;
            let name_bytes = rec.FileNameLength as usize;
            if name_off + name_bytes <= offset + rec_len && name_bytes >= 2 {
                let u16_count = name_bytes / 2;
                let mut u16_buf = Vec::with_capacity(u16_count);
                for k in 0..u16_count {
                    let b0 = buf[name_off + k * 2];
                    let b1 = buf[name_off + k * 2 + 1];
                    u16_buf.push(u16::from_le_bytes([b0, b1]));
                }
                let name = String::from_utf16_lossy(&u16_buf);
                let is_dir = (rec.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                vol.upsert(
                    rec.FileReferenceNumber,
                    rec.ParentFileReferenceNumber,
                    &name,
                    is_dir,
                );
            }
            offset += rec_len;
        }
        med.StartFileReferenceNumber = next_start;
    }

    unsafe {
        let _ = CloseHandle(hvol);
    }
    if rt.stop.load(Ordering::Acquire) || rt.is_drive_excluded(drive) {
        return None;
    }
    Some(vol)
}

fn watch_volume_usn(drive: char, mut journal_id: u64, mut next_usn: i64, rt: ServiceRuntime) {
    let _slot_guard = WatcherSlotGuard {
        drive,
        active_watchers: rt.active_watchers.clone(),
    };
    let reason_mask =
        USN_REASON_FILE_CREATE | USN_REASON_FILE_DELETE | USN_REASON_RENAME_NEW_NAME | USN_REASON_CLOSE;
    let mut buf = vec![0u8; 64 * 1024];
    let mut seen_epoch = rt.rebuild_epoch.load(Ordering::Acquire);
    let mut local_rebuild = false;
    let mut maintenance = Instant::now();

    while !rt.stop.load(Ordering::Acquire) && !rt.is_drive_excluded(drive) {
        let cur_epoch = rt.rebuild_epoch.load(Ordering::Acquire);
        if cur_epoch != seen_epoch || local_rebuild {
            seen_epoch = cur_epoch;
            local_rebuild = false;
            if let Ok(mut guard) = rt.index.write() {
                guard.indexing = true;
            }
            if let Some(mut fresh) = scan_ntfs_volume(drive, &rt) {
                fresh.finalize_scan();
                journal_id = fresh.journal_id;
                next_usn = fresh.next_usn;
                if !rt.is_drive_excluded(drive) {
                    if let Ok(mut guard) = rt.index.write() {
                        guard.replace_volume(fresh);
                        guard.indexing = false;
                    }
                } else if let Ok(mut guard) = rt.index.write() {
                    guard.indexing = false;
                }
            } else if let Ok(mut guard) = rt.index.write() {
                guard.indexing = false;
            }
            if rt.is_drive_excluded(drive) {
                break;
            }
        }

        let Some(hvol) = open_volume_handle(drive) else {
            thread::sleep(Duration::from_secs(5));
            continue;
        };

        loop {
            if rt.stop.load(Ordering::Acquire)
                || rt.is_drive_excluded(drive)
                || rt.rebuild_epoch.load(Ordering::Acquire) != seen_epoch
            {
                break;
            }
            if maintenance.elapsed() >= Duration::from_secs(60) {
                rt.compact_if_idle(drive);
                maintenance = Instant::now();
            }
            let rujd = READ_USN_JOURNAL_DATA_V0 {
                StartUsn: next_usn,
                ReasonMask: reason_mask,
                ReturnOnlyOnClose: 0,
                Timeout: 1, // READ_USN_JOURNAL_DATA_V0 uses seconds, not 100-ns ticks.
                BytesToWaitFor: 1,
                UsnJournalID: journal_id,
            };
            let mut bytes_ret = 0u32;
            let ok = unsafe {
                DeviceIoControl(
                    hvol,
                    FSCTL_READ_USN_JOURNAL,
                    Some(&rujd as *const READ_USN_JOURNAL_DATA_V0 as *const c_void),
                    std::mem::size_of::<READ_USN_JOURNAL_DATA_V0>() as u32,
                    Some(buf.as_mut_ptr() as *mut c_void),
                    buf.len() as u32,
                    Some(&mut bytes_ret),
                    None,
                )
                .is_ok()
            };
            if !ok {
                let code = unsafe { GetLastError().0 };
                if code == ERROR_JOURNAL_ENTRY_DELETED_CODE || code == ERROR_JOURNAL_NOT_ACTIVE_CODE
                {
                    // Journal wrapped or recreated — trigger clean volume rescan.
                    local_rebuild = true;
                }
                break;
            }
            let total = bytes_ret as usize;
            if total < 8 {
                continue;
            }
            next_usn = i64::from_le_bytes(buf[0..8].try_into().unwrap_or([0; 8]));
            if total == 8 {
                continue;
            }
            if rt.is_drive_excluded(drive) {
                break;
            }
            let mut offset = 8usize;
            if let Ok(mut guard) = rt.index.write() {
                while offset + std::mem::size_of::<USN_RECORD_V2>() <= total {
                    let rec = unsafe { &*(buf.as_ptr().add(offset) as *const USN_RECORD_V2) };
                    let rec_len = rec.RecordLength as usize;
                    if rec_len == 0 || offset + rec_len > total {
                        break;
                    }
                    let reason = rec.Reason;
                    if (reason & USN_REASON_FILE_DELETE) != 0 {
                        guard.apply_usn_delete(drive, rec.FileReferenceNumber);
                    } else if (reason & (USN_REASON_FILE_CREATE | USN_REASON_RENAME_NEW_NAME)) != 0
                    {
                        let name_off = offset + rec.FileNameOffset as usize;
                        let name_bytes = rec.FileNameLength as usize;
                        if name_off + name_bytes <= offset + rec_len && name_bytes >= 2 {
                            let u16_count = name_bytes / 2;
                            let mut u16_buf = Vec::with_capacity(u16_count);
                            for k in 0..u16_count {
                                u16_buf.push(u16::from_le_bytes([
                                    buf[name_off + k * 2],
                                    buf[name_off + k * 2 + 1],
                                ]));
                            }
                            let name = String::from_utf16_lossy(&u16_buf);
                            let is_dir = (rec.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                            guard.apply_usn_upsert(
                                drive,
                                rec.FileReferenceNumber,
                                rec.ParentFileReferenceNumber,
                                &name,
                                is_dir,
                            );
                        }
                    }
                    offset += rec_len;
                }
            }
        }

        unsafe {
            let _ = CloseHandle(hvol);
        }
    }
}

fn spawn_usn_watcher_if_needed(drive: char, jid: u64, nusn: i64, rt: &ServiceRuntime) {
    let up = drive.to_ascii_uppercase();
    let should_spawn = rt
        .active_watchers
        .lock()
        .map(|mut g| g.insert(up))
        .unwrap_or(false);
    if !should_spawn {
        return;
    }
    let rt_c = rt.clone();
    if thread::Builder::new()
        .name(format!("clipisland-usn-{up}"))
        .spawn(move || watch_volume_usn(up, jid, nusn, rt_c))
        .is_err()
    {
        if let Ok(mut g) = rt.active_watchers.lock() {
            g.remove(&up);
        }
    }
}

fn scan_and_watch_drives(rt: &ServiceRuntime, drives: Vec<(char, bool)>) {
    for (drive, is_ntfs) in drives {
        if rt.stop.load(Ordering::Acquire) {
            break;
        }
        let up = drive.to_ascii_uppercase();
        if rt.is_drive_excluded(up) {
            continue;
        }
        let acquired = rt
            .active_scans
            .lock()
            .map(|mut g| g.insert(up))
            .unwrap_or(false);
        if !acquired {
            continue;
        }
        rt.refresh_indexing_flag();
        let _scan_guard = ScanSlotGuard {
            drive: up,
            rt: rt.clone(),
        };

        if is_ntfs {
            if let Some(mut vol) = scan_ntfs_volume(up, rt) {
                vol.finalize_scan();
                if rt.is_drive_excluded(up) {
                    continue;
                }
                let jid = vol.journal_id;
                let nusn = vol.next_usn;
                if let Ok(mut guard) = rt.index.write() {
                    guard.replace_volume(vol);
                }
                spawn_usn_watcher_if_needed(up, jid, nusn, rt);
                continue;
            }
        }
        // Non-NTFS (exFAT/FAT32/ReFS) or removable NTFS without USN Journal: directory-walk fallback.
        if let Some(mut vol) = scan_non_ntfs_volume(up, rt) {
            vol.finalize_scan();
            if !rt.is_drive_excluded(up) {
                if let Ok(mut guard) = rt.index.write() {
                    guard.replace_volume(vol);
                }
            }
        }
    }
    rt.refresh_indexing_flag();
}

fn run_named_pipe_server(rt: ServiceRuntime) {
    let pipe_w = to_wide_null(SEARCH_PIPE_NAME);
    // Allow authenticated local users (non-admin ClipIsland UI) to read/write the pipe.
    let sddl_w = to_wide_null("D:(A;;GRGW;;;AU)(A;;GA;;;SY)(A;;GA;;;BA)");
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let has_sd = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl_w.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .is_ok()
    };
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };

    while !rt.stop.load(Ordering::Acquire) {
        let hpipe = unsafe {
            CreateNamedPipeW(
                PCWSTR(pipe_w.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                PIPE_BUF_BYTES,
                PIPE_BUF_BYTES,
                0,
                if has_sd { Some(&sa) } else { None },
            )
        };
        if hpipe.is_invalid() || hpipe == INVALID_HANDLE_VALUE {
            thread::sleep(Duration::from_millis(250));
            continue;
        }
        let connected = unsafe {
            match ConnectNamedPipe(hpipe, None) {
                Ok(()) => true,
                Err(_) => GetLastError() == ERROR_PIPE_CONNECTED,
            }
        };
        if !connected || rt.stop.load(Ordering::Acquire) {
            unsafe {
                let _ = DisconnectNamedPipe(hpipe);
                let _ = CloseHandle(hpipe);
            }
            continue;
        }

        handle_pipe_client(hpipe, &rt);
        unsafe {
            let _ = FlushFileBuffers(hpipe);
            let _ = DisconnectNamedPipe(hpipe);
            let _ = CloseHandle(hpipe);
        }
    }

    if has_sd && !sd.0.is_null() {
        unsafe {
            let _ = LocalFree(HLOCAL(sd.0));
        }
    }
}

fn handle_pipe_client(hpipe: HANDLE, rt: &ServiceRuntime) {
    let mut req_buf = vec![0u8; 8192];
    let mut read_bytes = 0u32;
    let ok = unsafe { ReadFile(hpipe, Some(&mut req_buf), Some(&mut read_bytes), None).is_ok() };
    if !ok || read_bytes == 0 {
        return;
    }
    let line = String::from_utf8_lossy(&req_buf[..read_bytes as usize]);
    let trimmed = line.lines().next().unwrap_or("").trim();
    let response = match serde_json::from_str::<FileSearchRequest>(trimmed) {
        Ok(FileSearchRequest::Query {
            query,
            limit,
            filter_noise,
        }) => {
            if let Ok(mut last) = rt.last_query.lock() {
                *last = Instant::now();
            }
            if let Ok(guard) = rt.index.read() {
                let (hits, elapsed_ms) = guard.search(&query, limit, filter_noise);
                FileSearchResponse::Hits {
                    hits,
                    elapsed_ms,
                    indexed_total: guard.total_files(),
                }
            } else {
                FileSearchResponse::Ack {
                    ok: false,
                    message: "index lock poisoned".into(),
                }
            }
        }
        Ok(FileSearchRequest::Status) => {
            if let Ok(guard) = rt.index.read() {
                FileSearchResponse::Status(guard.status())
            } else {
                FileSearchResponse::Status(FileSearchStatus::default())
            }
        }
        Ok(FileSearchRequest::Rebuild) => {
            rt.rebuild_epoch.fetch_add(1, Ordering::AcqRel);
            // Also pick up any enabled non-NTFS or newly plugged-in removable drives.
            let drives = discover_searchable_drives();
            if let Ok(mut guard) = rt.index.write() {
                guard.set_available_volumes(drives.iter().map(|(d, _)| *d).collect());
            }
            let watched: HashSet<char> = rt
                .active_watchers
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let unwatched: Vec<(char, bool)> = drives
                .into_iter()
                .filter(|(d, _)| !rt.is_drive_excluded(*d) && !watched.contains(d))
                .collect();
            if !unwatched.is_empty() {
                let rt_c = rt.clone();
                let _ = thread::Builder::new()
                    .name("clipisland-rescan".into())
                    .spawn(move || scan_and_watch_drives(&rt_c, unwatched));
            }
            FileSearchResponse::Ack {
                ok: true,
                message: "rebuild scheduled".into(),
            }
        }
        Ok(FileSearchRequest::SetExcludedDrives { excluded_drives }) => {
            let norm = rt.set_excluded_drives(excluded_drives);
            let drives = discover_searchable_drives();
            let scanning: HashSet<char> = rt
                .active_scans
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let (status, missing_drives) = if let Ok(mut guard) = rt.index.write() {
                guard.set_available_volumes(drives.iter().map(|(d, _)| *d).collect());
                for &d in &norm {
                    guard.remove_volume(d);
                }
                let currently_indexed = guard.indexed_drives();
                let missing: Vec<(char, bool)> = drives
                    .into_iter()
                    .filter(|(d, _)| {
                        !norm.contains(d) && !currently_indexed.contains(d) && !scanning.contains(d)
                    })
                    .collect();
                if !missing.is_empty() {
                    guard.indexing = true;
                }
                (guard.status(), missing)
            } else {
                (FileSearchStatus::default(), Vec::new())
            };
            if !missing_drives.is_empty() {
                let rt_c = rt.clone();
                let _ = thread::Builder::new()
                    .name("clipisland-drive-enable".into())
                    .spawn(move || scan_and_watch_drives(&rt_c, missing_drives));
            }
            FileSearchResponse::Status(status)
        }
        Err(e) => FileSearchResponse::Ack {
            ok: false,
            message: format!("invalid request: {e}"),
        },
    };
    if let Ok(mut out) = serde_json::to_string(&response) {
        out.push('\n');
        let mut written = 0u32;
        unsafe {
            let _ = WriteFile(hpipe, Some(out.as_bytes()), Some(&mut written), None);
        }
    }
}

// ============================================================================
// Unprivileged UI Client (Zero-Polling Condvar Worker + Named Pipe IPC)
// ============================================================================

fn pipe_exchange(payload: &str) -> Option<FileSearchResponse> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(SEARCH_PIPE_NAME)
        .ok()?;
    file.write_all(payload.as_bytes()).ok()?;
    file.flush().ok()?;
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    let n = reader.read_line(&mut line).ok()?;
    if n == 0 {
        return None;
    }
    serde_json::from_str::<FileSearchResponse>(line.trim()).ok()
}

pub fn send_pipe_request(req: &FileSearchRequest) -> Option<FileSearchResponse> {
    const ATTEMPTS: usize = 6;
    const RETRY_DELAY_MS: u64 = 10;

    let mut payload = serde_json::to_string(req).ok()?;
    payload.push('\n');
    for attempt in 0..ATTEMPTS {
        if let Some(response) = pipe_exchange(&payload) {
            return Some(response);
        }
        // The single-instance-sequential pipe server briefly has no listening instance between
        // clients. Rapid typing can hit that gap; a short retry keeps queries healthy.
        if attempt + 1 < ATTEMPTS {
            thread::sleep(Duration::from_millis(RETRY_DELAY_MS));
        }
    }
    None
}

/// Result delivered asynchronously to the main island UI thread via `WM_FILE_SEARCH_READY`.
pub enum FileSearchEvent {
    QueryResult {
        seq: u64,
        hits: Vec<FileSearchHit>,
        elapsed_ms: u32,
        indexed_total: usize,
        service_running: bool,
    },
    Status(FileSearchStatus),
}

enum ClientJob {
    Query {
        seq: u64,
        query: String,
        limit: usize,
        filter_noise: bool,
    },
    Status,
    Rebuild,
    SetExcludedDrives(Vec<char>),
}

struct ClientShared {
    pending: Mutex<(VecDeque<ClientJob>, bool)>,
    cv: Condvar,
    results: Mutex<VecDeque<FileSearchEvent>>,
}

/// Zero-polling asynchronous Named Pipe client owned by `AppRuntime`.
pub struct FileSearchClient {
    shared: Arc<ClientShared>,
    worker: Option<thread::JoinHandle<()>>,
}

impl FileSearchClient {
    pub fn start(owner_hwnd: HWND) -> Self {
        let shared = Arc::new(ClientShared {
            pending: Mutex::new((VecDeque::new(), false)),
            cv: Condvar::new(),
            results: Mutex::new(VecDeque::new()),
        });
        let hwnd_raw = owner_hwnd.0 as isize;
        let s = shared.clone();
        let worker = thread::Builder::new()
            .name("clipisland-file-search-client".into())
            .spawn(move || {
                loop {
                    let job = {
                        let mut guard = s.pending.lock().unwrap_or_else(|e| e.into_inner());
                        while guard.0.is_empty() && !guard.1 {
                            guard = s.cv.wait(guard).unwrap_or_else(|e| e.into_inner());
                        }
                        if guard.1 {
                            break;
                        }
                        // Coalesce stale queued queries or excluded-drive updates.
                        let mut next = guard.0.pop_front();
                        if matches!(next, Some(ClientJob::Query { .. })) {
                            while matches!(guard.0.front(), Some(ClientJob::Query { .. })) {
                                next = guard.0.pop_front();
                            }
                        } else if matches!(next, Some(ClientJob::SetExcludedDrives(_))) {
                            while matches!(guard.0.front(), Some(ClientJob::SetExcludedDrives(_))) {
                                next = guard.0.pop_front();
                            }
                        }
                        next
                    };
                    let Some(job) = job else {
                        continue;
                    };
                    let ev = match job {
                        ClientJob::Query {
                            seq,
                            query,
                            limit,
                            filter_noise,
                        } => match send_pipe_request(&FileSearchRequest::Query {
                            query,
                            limit,
                            filter_noise,
                        }) {
                            Some(FileSearchResponse::Hits {
                                hits,
                                elapsed_ms,
                                indexed_total,
                            }) => FileSearchEvent::QueryResult {
                                seq,
                                hits,
                                elapsed_ms,
                                indexed_total,
                                service_running: true,
                            },
                            _ => FileSearchEvent::QueryResult {
                                seq,
                                hits: Vec::new(),
                                elapsed_ms: 0,
                                indexed_total: 0,
                                service_running: false,
                            },
                        },
                        ClientJob::Status => match send_pipe_request(&FileSearchRequest::Status) {
                            Some(FileSearchResponse::Status(st)) => FileSearchEvent::Status(st),
                            _ => FileSearchEvent::Status(FileSearchStatus::default()),
                        },
                        ClientJob::Rebuild => {
                            let _ = send_pipe_request(&FileSearchRequest::Rebuild);
                            thread::sleep(Duration::from_millis(120));
                            match send_pipe_request(&FileSearchRequest::Status) {
                                Some(FileSearchResponse::Status(st)) => FileSearchEvent::Status(st),
                                _ => FileSearchEvent::Status(FileSearchStatus::default()),
                            }
                        }
                        ClientJob::SetExcludedDrives(excluded_drives) => match send_pipe_request(
                            &FileSearchRequest::SetExcludedDrives { excluded_drives },
                        ) {
                            Some(FileSearchResponse::Status(st)) => FileSearchEvent::Status(st),
                            _ => FileSearchEvent::Status(FileSearchStatus::default()),
                        },
                    };
                    if let Ok(mut out) = s.results.lock() {
                        out.push_back(ev);
                    }
                    unsafe {
                        let _ = PostMessageW(
                            HWND(hwnd_raw as *mut c_void),
                            WM_FILE_SEARCH_READY,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            })
            .ok();

        Self { shared, worker }
    }

    pub fn request_query(&self, seq: u64, query: String, limit: usize, filter_noise: bool) {
        let mut guard = self
            .shared
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.0.push_back(ClientJob::Query {
            seq,
            query,
            limit,
            filter_noise,
        });
        self.shared.cv.notify_one();
    }

    pub fn request_status(&self) {
        let mut guard = self
            .shared
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.0.push_back(ClientJob::Status);
        self.shared.cv.notify_one();
    }

    pub fn request_rebuild(&self) {
        let mut guard = self
            .shared
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.0.push_back(ClientJob::Rebuild);
        self.shared.cv.notify_one();
    }

    pub fn request_set_excluded_drives(&self, excluded_drives: Vec<char>) {
        let mut guard = self
            .shared
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.0.push_back(ClientJob::SetExcludedDrives(excluded_drives));
        self.shared.cv.notify_one();
    }

    pub fn drain_events(&self) -> Vec<FileSearchEvent> {
        let mut out = self
            .shared
            .results
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        out.drain(..).collect()
    }
}

impl Drop for FileSearchClient {
    fn drop(&mut self) {
        {
            let mut guard = self
                .shared
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.1 = true;
            self.shared.cv.notify_all();
        }
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}
