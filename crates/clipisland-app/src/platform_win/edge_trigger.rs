use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetSystemMetrics, GetWindowRect, PostMessageW,
    SetWindowsHookExW, UnhookWindowsHookEx, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MOVESIZEEND,
    HHOOK, MSLLHOOKSTRUCT, SM_REMOTESESSION, WH_MOUSE_LL, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_MOUSEMOVE,
};

pub use crate::platform_win::messages::{WM_ANIM_VSYNC, WM_EDGE_CURSOR, WM_FS_STATE_CHANGED};

static TARGET_HWND_RAW: AtomicIsize = AtomicIsize::new(0);
static LATEST_CURSOR_XY: AtomicU32 = AtomicU32::new(0);
static CURSOR_MSG_PENDING: AtomicBool = AtomicBool::new(false);

static FS_TARGET_HWND_RAW: AtomicIsize = AtomicIsize::new(0);
static FS_MSG_PENDING: AtomicBool = AtomicBool::new(false);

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

#[inline]
pub fn clear_fs_pending() {
    FS_MSG_PENDING.store(false, Ordering::Release);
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

// Collapsed-pill cursor band filter: while the island is collapsed, only cursor moves near the
// top edge of the pointer's monitor (or onto another monitor) can change trigger state, so the
// hook skips posting `WM_EDGE_CURSOR` for the lower part of the screen. One final message is
// still posted when the cursor leaves the band so cues / hover state always settle correctly.
static BAND_FILTER_ON: AtomicBool = AtomicBool::new(false);
static BAND_MON_LEFT: AtomicI32 = AtomicI32::new(0);
static BAND_MON_TOP: AtomicI32 = AtomicI32::new(0);
static BAND_MON_RIGHT: AtomicI32 = AtomicI32::new(0);
static BAND_MON_BOTTOM: AtomicI32 = AtomicI32::new(0);
static BAND_HEIGHT_PX: AtomicI32 = AtomicI32::new(0);
static LAST_IN_BAND: AtomicBool = AtomicBool::new(true);

/// Enables (`Some((monitor_rect, band_px))`) or disables (`None`) the collapsed-pill cursor band
/// filter. Must be disabled whenever the island is not collapsed (auto-hide needs every move).
pub fn set_cursor_band_filter(band: Option<(RECT, i32)>) {
    match band {
        Some((mon, band_px)) if mon.right > mon.left && mon.bottom > mon.top && band_px > 0 => {
            BAND_MON_LEFT.store(mon.left, Ordering::Relaxed);
            BAND_MON_TOP.store(mon.top, Ordering::Relaxed);
            BAND_MON_RIGHT.store(mon.right, Ordering::Relaxed);
            BAND_MON_BOTTOM.store(mon.bottom, Ordering::Relaxed);
            BAND_HEIGHT_PX.store(band_px, Ordering::Relaxed);
            BAND_FILTER_ON.store(true, Ordering::Release);
        }
        _ => {
            BAND_FILTER_ON.store(false, Ordering::Release);
            LAST_IN_BAND.store(true, Ordering::Relaxed);
        }
    }
}

/// Returns `true` when this move must be forwarded to the UI thread.
#[inline]
fn cursor_move_passes_band_filter(x: i32, y: i32) -> bool {
    if !BAND_FILTER_ON.load(Ordering::Acquire) {
        return true;
    }
    let inside_mon = x >= BAND_MON_LEFT.load(Ordering::Relaxed)
        && x < BAND_MON_RIGHT.load(Ordering::Relaxed)
        && y >= BAND_MON_TOP.load(Ordering::Relaxed)
        && y < BAND_MON_BOTTOM.load(Ordering::Relaxed);
    let in_band = !inside_mon
        || y - BAND_MON_TOP.load(Ordering::Relaxed) <= BAND_HEIGHT_PX.load(Ordering::Relaxed);
    // Forward every in-band move plus the first move after leaving the band.
    let was_in_band = LAST_IN_BAND.swap(in_band, Ordering::Relaxed);
    in_band || was_in_band
}

unsafe extern "system" fn low_level_mouse_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && wparam.0 as u32 == WM_MOUSEMOVE {
        let info = *(lparam.0 as *const MSLLHOOKSTRUCT);
        if !cursor_move_passes_band_filter(info.pt.x, info.pt.y) {
            return CallNextHookEx(HHOOK::default(), code, wparam, lparam);
        }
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

/// Zero-polling event hook that reacts immediately to foreground window & resize/fullscreen changes,
/// eliminating periodic 1.5s `TIMER_FS_CHECK` wakeups completely.
pub struct FullscreenEventHook {
    fg_hook: HWINEVENTHOOK,
    move_hook: HWINEVENTHOOK,
}

impl FullscreenEventHook {
    pub fn install(target_hwnd: HWND) -> Option<Self> {
        FS_MSG_PENDING.store(false, Ordering::Release);
        FS_TARGET_HWND_RAW.store(target_hwnd.0 as isize, Ordering::Release);
        unsafe {
            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            let fg_hook = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(win_event_fs_proc),
                0,
                0,
                flags,
            );
            let move_hook = SetWinEventHook(
                EVENT_SYSTEM_MOVESIZEEND,
                EVENT_SYSTEM_MOVESIZEEND,
                None,
                Some(win_event_fs_proc),
                0,
                0,
                flags,
            );
            if fg_hook.is_invalid() && move_hook.is_invalid() {
                FS_TARGET_HWND_RAW.store(0, Ordering::Release);
                return None;
            }
            Some(Self { fg_hook, move_hook })
        }
    }
}

impl Drop for FullscreenEventHook {
    fn drop(&mut self) {
        FS_TARGET_HWND_RAW.store(0, Ordering::Release);
        FS_MSG_PENDING.store(false, Ordering::Release);
        unsafe {
            if !self.fg_hook.is_invalid() {
                let _ = UnhookWinEvent(self.fg_hook);
            }
            if !self.move_hook.is_invalid() {
                let _ = UnhookWinEvent(self.move_hook);
            }
        }
    }
}

unsafe extern "system" fn win_event_fs_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    if !FS_MSG_PENDING.swap(true, Ordering::AcqRel) {
        let target = FS_TARGET_HWND_RAW.load(Ordering::Acquire);
        if target != 0 {
            if PostMessageW(
                HWND(target as *mut _),
                WM_FS_STATE_CHANGED,
                WPARAM(0),
                LPARAM(0),
            )
            .is_err()
            {
                FS_MSG_PENDING.store(false, Ordering::Release);
            }
        } else {
            FS_MSG_PENDING.store(false, Ordering::Release);
        }
    }
}

/// On-demand native high-refresh VSync pacer backed by `DwmFlush()`:
/// - 0% CPU and 0 wakeups when idle (thread sleeps on a `Condvar`).
/// - When active, paces frames directly to the monitor's DWM compositor refresh rate
///   (60Hz / 120Hz / 144Hz / 240Hz) with lock-free message coalescing.
pub struct VsyncPacer {
    state: Arc<(Mutex<(bool, bool)>, Condvar)>,
    pending: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl VsyncPacer {
    pub fn start(target_hwnd: HWND) -> Self {
        let state = Arc::new((Mutex::new((false, false)), Condvar::new()));
        let pending = Arc::new(AtomicBool::new(false));
        let st = state.clone();
        let pend = pending.clone();
        let hwnd_raw = target_hwnd.0 as isize;

        let handle = thread::Builder::new()
            .name("clipisland-vsync".into())
            .spawn(move || {
                let (lock, cvar) = &*st;
                loop {
                    {
                        let mut guard = match lock.lock() {
                            Ok(g) => g,
                            Err(_) => break,
                        };
                        while !guard.0 && !guard.1 {
                            guard = match cvar.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        if guard.1 {
                            break;
                        }
                    }

                    // Block until next DWM VBlank (60/120/144/240Hz); fallback sleep if DWM off/RDP.
                    let flushed = unsafe { DwmFlush().is_ok() };
                    if !flushed {
                        thread::sleep(Duration::from_millis(8));
                    }

                    // Only post if still active and previous frame was consumed.
                    let still_active = lock.lock().map(|g| g.0 && !g.1).unwrap_or(false);
                    if still_active && !pend.swap(true, Ordering::AcqRel) {
                        unsafe {
                            if PostMessageW(
                                HWND(hwnd_raw as *mut _),
                                WM_ANIM_VSYNC,
                                WPARAM(0),
                                LPARAM(0),
                            )
                            .is_err()
                            {
                                pend.store(false, Ordering::Release);
                            }
                        }
                    }
                }
            })
            .ok();

        Self {
            state,
            pending,
            handle,
        }
    }

    pub fn set_active(&self, active: bool) {
        let (lock, cvar) = &*self.state;
        if let Ok(mut guard) = lock.lock() {
            if guard.0 != active {
                guard.0 = active;
                if !active {
                    self.pending.store(false, Ordering::Release);
                } else {
                    cvar.notify_one();
                }
            }
        }
    }

    #[inline]
    pub fn consume_frame(&self) {
        self.pending.store(false, Ordering::Release);
    }
}

impl Drop for VsyncPacer {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.state;
        if let Ok(mut guard) = lock.lock() {
            guard.0 = false;
            guard.1 = true;
            cvar.notify_all();
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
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
