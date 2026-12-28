use clipisland_core::notifications::{
    read_wpn_notifications, NotificationListenerStatus, SystemNotification,
};
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_ACTION, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_NOTIFY_INFORMATION,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{
    CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_NOTIFICATIONS_UPDATED: u32 = WM_APP + 25;

pub enum NotificationWorkerEvent {
    Snapshot {
        items: Vec<SystemNotification>,
        status: NotificationListenerStatus,
    },
    Status(NotificationListenerStatus),
}

/// Event-driven Windows Notification Center (`wpndatabase.db`) watcher.
///
/// Uses Win32 `ReadDirectoryChangesW` on `%LOCALAPPDATA%\Microsoft\Windows\Notifications` so it
/// wakes ONLY when Windows actually writes a notification (zero 1Hz polling, zero `WpnUserService`
/// disk thrashing, zero MSIX/Store packaging requirements).
pub struct NotificationWatcher {
    stop_event: isize,
    events: Arc<Mutex<VecDeque<NotificationWorkerEvent>>>,
    status: Arc<Mutex<NotificationListenerStatus>>,
    worker: Option<JoinHandle<()>>,
}

impl NotificationWatcher {
    pub fn start(target_hwnd: HWND, limit: usize) -> Self {
        let hwnd_raw = target_hwnd.0 as isize;
        let events = Arc::new(Mutex::new(VecDeque::new()));
        let status = Arc::new(Mutex::new(NotificationListenerStatus::default()));
        let stop_handle = unsafe { CreateEventW(None, true, false, None).unwrap_or_default() };
        let stop_raw = stop_handle.0 as isize;

        let events_bg = Arc::clone(&events);
        let status_bg = Arc::clone(&status);
        let worker = thread::Builder::new()
            .name("clipisland-wpn-watch".into())
            .spawn(move || {
                run_watcher_loop(hwnd_raw, stop_raw, limit.clamp(20, 200), events_bg, status_bg);
            })
            .ok();

        Self {
            stop_event: stop_raw,
            events,
            status,
            worker,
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
            .map(|s| s.clone())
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
        if let Some(handle) = self.worker.take() {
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
    Some(PathBuf::from(local).join("Microsoft").join("Windows").join("Notifications"))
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

fn read_wpn_with_snapshot_fallback(
    db_path: &Path,
    limit: usize,
) -> Result<Vec<SystemNotification>, String> {
    match read_wpn_notifications(db_path, limit) {
        Ok(list) => Ok(list),
        Err(direct_err) => {
            // Fallback: copy db + wal + shm to a private temp snapshot so we never clash with locks.
            let snap_dir = std::env::temp_dir().join("clipisland-wpn-snap");
            if fs::create_dir_all(&snap_dir).is_err() {
                return Err(direct_err);
            }
            let dst_db = snap_dir.join("wpndatabase.db");
            let dst_wal = snap_dir.join("wpndatabase.db-wal");
            let dst_shm = snap_dir.join("wpndatabase.db-shm");

            if fs::copy(db_path, &dst_db).is_err() {
                return Err(direct_err);
            }
            let src_wal = db_path.with_file_name("wpndatabase.db-wal");
            let src_shm = db_path.with_file_name("wpndatabase.db-shm");
            if src_wal.exists() {
                let _ = fs::copy(&src_wal, &dst_wal);
            } else {
                let _ = fs::remove_file(&dst_wal);
            }
            if src_shm.exists() {
                let _ = fs::copy(&src_shm, &dst_shm);
            } else {
                let _ = fs::remove_file(&dst_shm);
            }
            read_wpn_notifications(&dst_db, limit).map_err(|_| direct_err)
        }
    }
}

fn run_watcher_loop(
    hwnd_raw: isize,
    stop_raw: isize,
    limit: usize,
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
                total_synced: 0,
                last_error: Some("无法定位 %LOCALAPPDATA% 通知目录".into()),
            },
            None,
        );
        return;
    };
    let db_path = wpn_dir.join("wpndatabase.db");

    // 1. Initial quiet hydration read
    let mut last_status = match read_wpn_with_snapshot_fallback(&db_path, limit) {
        Ok(list) => {
            let st = NotificationListenerStatus {
                watching: true,
                db_found: true,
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
                total_synced: 0,
                last_error: Some(err),
            };
            push_event(hwnd_raw, &events, &status_slot, st.clone(), None);
            st
        }
    };

    // 2. Open Notifications folder for overlapped ReadDirectoryChangesW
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

    loop {
        unsafe {
            let _ = ResetEvent(io_event);
        }
        let mut overlapped = OVERLAPPED {
            hEvent: io_event,
            ..Default::default()
        };

        let issued = unsafe {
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
            // Back off cleanly if directory handle momentarily fails; check stop event.
            let wait = unsafe { WaitForSingleObject(stop_handle, 5_000) };
            if wait == WAIT_OBJECT_0 {
                break;
            }
            continue;
        }

        // Wait until either stop is signaled, WPN dir changed, or 120s quiet fallback elapses.
        let handles = [stop_handle, io_event];
        let wait = unsafe { WaitForMultipleObjects(&handles, false, 120_000) };
        if wait == WAIT_OBJECT_0 {
            unsafe {
                let _ = CancelIoEx(dir_handle, Some(&overlapped));
            }
            break;
        }

        let mut should_read = wait == WAIT_TIMEOUT;
        if wait.0 == WAIT_OBJECT_0.0 + 1 {
            let mut bytes_returned: u32 = 0;
            let ok = unsafe {
                GetOverlappedResult(dir_handle, &overlapped, &mut bytes_returned, false).is_ok()
            };
            if ok && bytes_returned > 0 {
                should_read = buffer_mentions_wpn_db(&buf[..bytes_returned as usize]);
            } else {
                // Overflow or empty change list -> safe to do one debounced read.
                should_read = true;
            }
        } else if wait == WAIT_TIMEOUT {
            unsafe {
                let _ = CancelIoEx(dir_handle, Some(&overlapped));
            }
        }

        if !should_read {
            continue;
        }

        // 180ms debounce so SQLite WAL frames flush cleanly before our read-only snapshot.
        let deb = unsafe { WaitForSingleObject(stop_handle, 180) };
        if deb == WAIT_OBJECT_0 {
            break;
        }

        match read_wpn_with_snapshot_fallback(&db_path, limit) {
            Ok(list) => {
                last_status = NotificationListenerStatus {
                    watching: true,
                    db_found: true,
                    total_synced: list.len(),
                    last_error: None,
                };
                push_event(hwnd_raw, &events, &status_slot, last_status.clone(), Some(list));
            }
            Err(err) => {
                last_status = NotificationListenerStatus {
                    watching: true,
                    db_found: db_path.exists(),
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
