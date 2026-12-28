use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetSystemMetrics, GetWindowRect, PostMessageW,
    SetWindowsHookExW, UnhookWindowsHookEx, HHOOK, MSLLHOOKSTRUCT, SM_REMOTESESSION, WH_MOUSE_LL,
    WM_APP, WM_MOUSEMOVE,
};

pub const WM_EDGE_CURSOR: u32 = WM_APP + 20;

static TARGET_HWND_RAW: AtomicIsize = AtomicIsize::new(0);
static LATEST_CURSOR_XY: AtomicU32 = AtomicU32::new(0);
static CURSOR_MSG_PENDING: AtomicBool = AtomicBool::new(false);

/// Consumes the latest coalesced cursor coordinates `(x, y)` posted by `WH_MOUSE_LL`
/// and rearms notification for subsequent mouse moves.
#[inline]
pub fn take_latest_cursor_xy() -> (i32, i32) {
    CURSOR_MSG_PENDING.store(false, Ordering::Release);
    let raw = LATEST_CURSOR_XY.load(Ordering::Acquire);
    let x = (raw & 0xFFFF) as u16 as i16 as i32;
    let y = ((raw >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

pub struct MouseEdgeHook {
    hook: HHOOK,
}

impl MouseEdgeHook {
    /// Installs a minimal `WH_MOUSE_LL` hook that coalesces cursor coordinates lock-free
    /// so even 8000 Hz gaming mice post at most one `WM_EDGE_CURSOR` per UI drain cycle.
    pub fn install(target_hwnd: HWND) -> Option<Self> {
        CURSOR_MSG_PENDING.store(false, Ordering::Release);
        TARGET_HWND_RAW.store(target_hwnd.0 as isize, Ordering::Release);
        unsafe {
            let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(low_level_mouse_proc), None, 0).ok()?;
            Some(Self { hook })
        }
    }
}

impl Drop for MouseEdgeHook {
    fn drop(&mut self) {
        TARGET_HWND_RAW.store(0, Ordering::Release);
        CURSOR_MSG_PENDING.store(false, Ordering::Release);
        unsafe {
            let _ = UnhookWindowsHookEx(self.hook);
        }
    }
}

unsafe extern "system" fn low_level_mouse_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && wparam.0 as u32 == WM_MOUSEMOVE {
        let info = *(lparam.0 as *const MSLLHOOKSTRUCT);
        let packed_xy = (info.pt.x as i16 as u16 as u32)
            | ((info.pt.y as i16 as u16 as u32) << 16);
        LATEST_CURSOR_XY.store(packed_xy, Ordering::Release);
        // Coalesce burst moves: only post a Win32 message on the false -> true edge.
        if !CURSOR_MSG_PENDING.swap(true, Ordering::AcqRel) {
            let hwnd_raw = TARGET_HWND_RAW.load(Ordering::Acquire);
            if hwnd_raw != 0 {
                let hwnd = HWND(hwnd_raw as *mut _);
                if PostMessageW(hwnd, WM_EDGE_CURSOR, WPARAM(0), LPARAM(packed_xy as isize)).is_err() {
                    CURSOR_MSG_PENDING.store(false, Ordering::Release);
                }
            } else {
                CURSOR_MSG_PENDING.store(false, Ordering::Release);
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

/// Returns `(monitor_rect, rel_y_from_top)` for the monitor currently containing `pt`.
pub fn monitor_for_point(pt: POINT) -> (RECT, i32) {
    unsafe {
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            let rel_y = pt.y - info.rcMonitor.top;
            (info.rcMonitor, rel_y)
        } else {
            (
                RECT {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1080,
                },
                pt.y,
            )
        }
    }
}

/// Detects fullscreen games, presentation mode, and Remote Desktop sessions (Section 5.1).
pub fn detect_fullscreen_and_rdp(self_hwnd: HWND) -> (bool, bool) {
    unsafe {
        let is_rdp = GetSystemMetrics(SM_REMOTESESSION) != 0;

        if let Ok(state) = SHQueryUserNotificationState() {
            if state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_PRESENTATION_MODE {
                return (true, is_rdp);
            }
        }

        let fg = GetForegroundWindow();
        if !fg.0.is_null() && fg != self_hwnd {
            let mut wr = RECT::default();
            if GetWindowRect(fg, &mut wr).is_ok() {
                let hmon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
                let mut info = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(hmon, &mut info).as_bool() {
                    let mr = info.rcMonitor;
                    let covers = wr.left <= mr.left
                        && wr.top <= mr.top
                        && wr.right >= mr.right
                        && wr.bottom >= mr.bottom;
                    if covers {
                        return (true, is_rdp);
                    }
                }
            }
        }

        (false, is_rdp)
    }
}
