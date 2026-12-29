//! Single-instance guard scoped to the current Windows session and data directory.
//!
//! A second launch of the same data directory is rejected by a named mutex
//! (`Local\ClipIsland_SingleInstance_<hash>`). Before exiting, the second process posts
//! `WM_COMMAND / MENU_ID_SETTINGS` to the existing main window so its settings dialog is
//! brought to the front instead of silently doing nothing.
//!
//! The mutex name includes the resolved data directory, so a portable instance using a
//! different `ClipIslandData` folder can intentionally run alongside the installed instance.

use crate::platform_win::tray::MENU_ID_SETTINGS;
use std::path::Path;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, LPARAM, WPARAM};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_COMMAND};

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

/// Acquires the single-instance mutex for `data_dir`.
/// Returns `None` when another instance for the same data directory is already running; in that
/// case the existing instance is asked to open its settings window and the caller should exit.
pub fn acquire_for_data_dir(data_dir: &Path) -> Option<SingleInstanceGuard> {
    let name = mutex_name_for_data_dir(data_dir);
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        match CreateMutexW(None, false, PCWSTR(wide.as_ptr())) {
            Ok(handle) => {
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    let _ = CloseHandle(handle);
                    notify_existing_instance();
                    None
                } else {
                    Some(SingleInstanceGuard { handle: Some(handle) })
                }
            }
            Err(_) => Some(SingleInstanceGuard { handle: None }),
        }
    }
}

fn notify_existing_instance() {
    unsafe {
        if let Ok(hwnd) = FindWindowW(w!("ClipIslandWindowClass"), PCWSTR::null()) {
            if !hwnd.0.is_null() {
                let _ = PostMessageW(hwnd, WM_COMMAND, WPARAM(MENU_ID_SETTINGS), LPARAM(0));
            }
        }
    }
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
}
