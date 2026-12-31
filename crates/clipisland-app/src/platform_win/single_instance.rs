//! Single-instance guard scoped to the current Windows session and data directory.
//!
//! Behaviour when a second instance targets the same `data_dir`:
//! - **Same executable path** (e.g. user double-clicked their desktop shortcut while already running):
//!   Brings the running instance's settings window to the front and exits cleanly (preserving
//!   in-memory File Shelf, notifications, and desktop cards with zero flicker).
//! - **Different executable path** (e.g. user received a newer `ClipIsland-0.5.x-win-x64.exe` and
//!   double-clicked it directly without closing the old version) or `--replace` CLI flag:
//!   Sends `WM_COMMAND / MENU_ID_QUIT` to the old instance, waits cleanly for it to release locks,
//!   hotkeys, and desktop icons (up to 5 s), re-acquires the mutex, and launches the new instance.
//!
//! The mutex name includes the resolved data directory, so a portable instance using a
//! different `ClipIslandData` folder can intentionally run alongside the installed instance.

use crate::platform_win::tray::{MENU_ID_QUIT, MENU_ID_SETTINGS};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenProcess, QueryFullProcessImageNameW, ReleaseMutex, WaitForSingleObject,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, PostMessageW, WM_COMMAND,
};

/// Holds the named mutex for the lifetime of the primary instance.
/// `handle` is `None` only when the mutex could not be created (fail-open so the app still starts).
pub struct SingleInstanceGuard {
    handle: Option<HANDLE>,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            unsafe {
                let _ = ReleaseMutex(handle);
                let _ = CloseHandle(handle);
            }
        }
    }
}

/// Stable per-data-directory mutex name (case-insensitive path, `/` normalised to `\`).
pub fn mutex_name_for_data_dir(data_dir: &Path) -> String {
    let normalized = data_dir.to_string_lossy().replace('/', "\\").to_lowercase();
    // FNV-1a 64-bit: deterministic across processes/builds, unlike std DefaultHasher.
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in normalized.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("Local\\ClipIsland_SingleInstance_{hash:016x}")
}

fn normalize_exe_path(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    stripped.trim().to_lowercase()
}

/// Decides whether a newly launched executable should gracefully replace an already-running
/// instance (`true`) or simply bring the existing instance to the foreground (`false`).
pub fn should_replace_existing_instance(
    existing_exe: Option<&Path>,
    current_exe: Option<&Path>,
    force_replace: bool,
) -> bool {
    if force_replace {
        return true;
    }
    match (existing_exe, current_exe) {
        (Some(old_p), Some(cur_p)) => normalize_exe_path(old_p) != normalize_exe_path(cur_p),
        _ => false,
    }
}

/// Acquires the single-instance mutex for `data_dir`.
///
/// - If another instance is running from a **different** executable path (e.g. a newly downloaded
///   update binary launched directly by the user) or `--replace` was passed, requests the old
///   instance to exit gracefully, waits for it to terminate, and takes over.
/// - If it is the **same** executable path, brings the existing instance's settings window to the
///   front and returns `None` so the caller exits cleanly.
pub fn acquire_for_data_dir(data_dir: &Path) -> Option<SingleInstanceGuard> {
    let name = mutex_name_for_data_dir(data_dir);
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let force_replace = std::env::args().any(|a| a == "--replace");

    unsafe {
        match CreateMutexW(None, true, PCWSTR(wide.as_ptr())) {
            Ok(handle) => {
                if GetLastError() != ERROR_ALREADY_EXISTS {
                    return Some(SingleInstanceGuard {
                        handle: Some(handle),
                    });
                }
                let _ = CloseHandle(handle);

                let current_exe = std::env::current_exe().ok();
                let existing = find_existing_instance();
                if let Some((hwnd, pid, existing_exe)) = existing {
                    let same_pid = pid == std::process::id();
                    if !same_pid
                        && should_replace_existing_instance(
                            existing_exe.as_deref(),
                            current_exe.as_deref(),
                            force_replace,
                        )
                    {
                        if request_graceful_replace(hwnd, pid) {
                            if let Some(guard) = retry_acquire_mutex(&wide) {
                                return Some(guard);
                            }
                        }
                    }
                    let _ = PostMessageW(hwnd, WM_COMMAND, WPARAM(MENU_ID_SETTINGS), LPARAM(0));
                }
                None
            }
            Err(_) => Some(SingleInstanceGuard { handle: None }),
        }
    }
}

unsafe fn find_existing_instance() -> Option<(HWND, u32, Option<PathBuf>)> {
    let hwnd = FindWindowW(w!("ClipIslandWindowClass"), PCWSTR::null()).ok()?;
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid: u32 = 0;
    let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    let exe_path = if pid != 0 {
        query_process_exe_path(pid)
    } else {
        None
    };
    Some((hwnd, pid, exe_path))
}

unsafe fn query_process_exe_path(pid: u32) -> Option<PathBuf> {
    let proc_h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(
        proc_h,
        PROCESS_NAME_WIN32,
        PWSTR(buf.as_mut_ptr()),
        &mut len,
    )
    .is_ok();
    let _ = CloseHandle(proc_h);
    if ok && len > 0 {
        Some(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    } else {
        None
    }
}

/// Posts `MENU_ID_QUIT` to the running older instance and waits up to 5 seconds for it to exit
/// cleanly so SQLite locks, hotkeys, tray icon, and the single-instance mutex are fully released.
unsafe fn request_graceful_replace(hwnd: HWND, pid: u32) -> bool {
    let wait_handle = if pid != 0 {
        OpenProcess(PROCESS_SYNCHRONIZE, false, pid).ok()
    } else {
        None
    };

    if PostMessageW(hwnd, WM_COMMAND, WPARAM(MENU_ID_QUIT), LPARAM(0)).is_err() {
        if let Some(h) = wait_handle {
            let _ = CloseHandle(h);
        }
        return false;
    }

    let exited = if let Some(h) = wait_handle {
        let res = WaitForSingleObject(h, 5_000);
        let _ = CloseHandle(h);
        res == WAIT_OBJECT_0
    } else {
        thread::sleep(Duration::from_millis(600));
        true
    };
    exited
}

unsafe fn retry_acquire_mutex(wide: &[u16]) -> Option<SingleInstanceGuard> {
    for _ in 0..15 {
        if let Ok(handle) = CreateMutexW(None, true, PCWSTR(wide.as_ptr())) {
            if GetLastError() != ERROR_ALREADY_EXISTS {
                return Some(SingleInstanceGuard {
                    handle: Some(handle),
                });
            }
            let _ = CloseHandle(handle);
        }
        thread::sleep(Duration::from_millis(100));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutex_name_is_stable_case_and_separator_insensitive() {
        let a = mutex_name_for_data_dir(Path::new(r"D:\Data\ClipIslandData"));
        let b = mutex_name_for_data_dir(Path::new("d:/data/clipislanddata"));
        assert_eq!(a, b);
        assert!(a.starts_with("Local\\ClipIsland_SingleInstance_"));
        assert_eq!(a.len(), "Local\\ClipIsland_SingleInstance_".len() + 16);
    }

    #[test]
    fn mutex_name_differs_per_data_directory() {
        let installed = mutex_name_for_data_dir(Path::new(r"C:\Users\a\AppData\Local\ClipIsland\data"));
        let portable = mutex_name_for_data_dir(Path::new(r"D:\portable\ClipIslandData"));
        assert_ne!(installed, portable);
    }

    #[test]
    fn replaces_existing_instance_only_for_different_binary_or_force_flag() {
        let old = Path::new(r"C:\Users\a\Downloads\ClipIsland-0.5.27-win-x64.exe");
        let newer = Path::new(r"C:\Users\a\Downloads\ClipIsland-0.5.28-win-x64.exe");
        let same_case = Path::new(r"\\?\c:/users/a/downloads/clipisland-0.5.27-win-x64.exe");

        assert!(should_replace_existing_instance(Some(old), Some(newer), false));
        assert!(!should_replace_existing_instance(Some(old), Some(same_case), false));
        assert!(should_replace_existing_instance(Some(old), Some(same_case), true));
        assert!(!should_replace_existing_instance(None, Some(newer), false));
    }
}
