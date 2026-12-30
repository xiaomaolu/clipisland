//! Native Win32 system telemetry monitor (CPU, RAM, system drive C:, uptime) with
//! on-demand background sampling (0% idle CPU when disabled) and rolling history for smooth curves.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::{Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::core::w;
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::SystemInformation::{
    GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub use crate::platform_win::messages::WM_SYS_SAMPLE;

const MAX_HISTORY_SAMPLES: usize = 300;

#[derive(Debug, Clone, Default)]
pub struct SystemSnapshot {
    pub has_sample: bool,
    pub sampled_at_ms: i64,
    pub cpu_percent: f32,
    pub mem_percent: f32,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub disk_percent: f32,
    pub disk_used_bytes: u64,
    pub disk_total_bytes: u64,
    pub uptime_secs: u64,
    /// Rolling history `(timestamp_ms, cpu_percent, mem_percent)`.
    pub history: Vec<(i64, f32, f32)>,
}

impl SystemSnapshot {
    /// Returns window-normalized points `(rel_secs, cpu_pct, mem_pct)` over the last `window_secs`.
    pub fn window_points(&self, window_secs: u32) -> Vec<(f64, f32, f32)> {
        if self.history.is_empty() {
            return Vec::new();
        }
        let win_secs = window_secs.max(15) as f64;
        let now_ms = self.sampled_at_ms.max(
            self.history.last().map(|(t, _, _)| *t).unwrap_or(0),
        );
        let start_ms = now_ms - (win_secs * 1000.0) as i64;
        self.history
            .iter()
            .filter(|(ts, _, _)| *ts >= start_ms)
            .map(|&(ts, cpu, mem)| {
                let rel = ((ts - start_ms) as f64 / 1000.0).clamp(0.0, win_secs);
                (rel, cpu, mem)
            })
            .collect()
    }
}

struct ControlState {
    active: bool,
    notify_hwnd: usize,
    interval_ms: u32,
}

struct SysService {
    ctrl: Mutex<ControlState>,
    cv: Condvar,
    snap: Mutex<SystemSnapshot>,
}

static SERVICE: OnceLock<SysService> = OnceLock::new();

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn service() -> &'static SysService {
    SERVICE.get_or_init(|| {
        let svc = SysService {
            ctrl: Mutex::new(ControlState {
                active: false,
                notify_hwnd: 0,
                interval_ms: 1000,
            }),
            cv: Condvar::new(),
            snap: Mutex::new(SystemSnapshot::default()),
        };
        let _ = thread::Builder::new()
            .name("clipisland-sys-monitor".into())
            .spawn(worker_loop);
        svc
    })
}

fn worker_loop() {
    let svc = service();
    let mut prev_cpu: Option<(u64, u64, u64)> = None;
    let mut ring: VecDeque<(i64, f32, f32)> = VecDeque::with_capacity(MAX_HISTORY_SAMPLES);
    let mut last_disk_check_ms: i64 = 0;
    let mut cached_disk = (0.0f32, 0u64, 0u64);

    loop {
        let (active, hwnd_raw, interval_ms) = {
            let mut st = svc.ctrl.lock().unwrap_or_else(|e| e.into_inner());
            while !st.active {
                prev_cpu = None;
                st = svc.cv.wait(st).unwrap_or_else(|e| e.into_inner());
            }
            (st.active, st.notify_hwnd, st.interval_ms.clamp(500, 10_000))
        };
        if !active {
            continue;
        }

        let now_ms = now_unix_ms();

        // 1. CPU percentage via GetSystemTimes delta
        let cpu_pct = unsafe {
            let mut idle = FILETIME::default();
            let mut kernel = FILETIME::default();
            let mut user = FILETIME::default();
            if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
                let i = filetime_to_u64(idle);
                let k = filetime_to_u64(kernel);
                let u = filetime_to_u64(user);
                let pct = if let Some((pi, pk, pu)) = prev_cpu {
                    let di = i.saturating_sub(pi);
                    let dk = k.saturating_sub(pk);
                    let du = u.saturating_sub(pu);
                    let total = dk.saturating_add(du);
                    if total > 0 {
                        let busy = total.saturating_sub(di);
                        ((busy as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };
                let had_prev = prev_cpu.is_some();
                prev_cpu = Some((i, k, u));
                if had_prev {
                    pct
                } else {
                    // Brief warm-up delta on first activation so first reading is immediately real.
                    thread::sleep(Duration::from_millis(120));
                    let mut i2 = FILETIME::default();
                    let mut k2 = FILETIME::default();
                    let mut u2 = FILETIME::default();
                    if GetSystemTimes(Some(&mut i2), Some(&mut k2), Some(&mut u2)).is_ok() {
                        let i2v = filetime_to_u64(i2);
                        let k2v = filetime_to_u64(k2);
                        let u2v = filetime_to_u64(u2);
                        let di = i2v.saturating_sub(i);
                        let dk = k2v.saturating_sub(k);
                        let du = u2v.saturating_sub(u);
                        prev_cpu = Some((i2v, k2v, u2v));
                        let total = dk.saturating_add(du);
                        if total > 0 {
                            ((total.saturating_sub(di) as f64 / total as f64) * 100.0)
                                .clamp(0.0, 100.0) as f32
                        } else {
                            0.0
                        }
                    } else {
                        0.0
                    }
                }
            } else {
                0.0
            }
        };

        // 2. Memory stats via GlobalMemoryStatusEx
        let (mem_pct, mem_used, mem_total) = unsafe {
            let mut ms = MEMORYSTATUSEX {
                dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
                ..Default::default()
            };
            if GlobalMemoryStatusEx(&mut ms).is_ok() && ms.ullTotalPhys > 0 {
                let total = ms.ullTotalPhys;
                let used = total.saturating_sub(ms.ullAvailPhys);
                let pct = ((used as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32;
                (pct, used, total)
            } else {
                (0.0, 0, 0)
            }
        };

        // 3. System drive (C:\) free/total space — checked every 15s (zero unnecessary I/O)
        if now_ms - last_disk_check_ms >= 15_000 || cached_disk.2 == 0 {
            unsafe {
                let mut free_avail: u64 = 0;
                let mut total_bytes: u64 = 0;
                let mut total_free: u64 = 0;
                if GetDiskFreeSpaceExW(
                    w!("C:\\"),
                    Some(&mut free_avail),
                    Some(&mut total_bytes),
                    Some(&mut total_free),
                )
                .is_ok()
                    && total_bytes > 0
                {
                    let used = total_bytes.saturating_sub(total_free);
                    let pct = ((used as f64 / total_bytes as f64) * 100.0).clamp(0.0, 100.0) as f32;
                    cached_disk = (pct, used, total_bytes);
                }
            }
            last_disk_check_ms = now_ms;
        }

        // 4. Uptime in seconds
        let uptime_secs = unsafe { GetTickCount64() / 1000 };

        if ring.len() >= MAX_HISTORY_SAMPLES {
            ring.pop_front();
        }
        ring.push_back((now_ms, cpu_pct, mem_pct));

        if let Ok(mut snap) = svc.snap.lock() {
            snap.has_sample = true;
            snap.sampled_at_ms = now_ms;
            snap.cpu_percent = cpu_pct;
            snap.mem_percent = mem_pct;
            snap.mem_used_bytes = mem_used;
            snap.mem_total_bytes = mem_total;
            snap.disk_percent = cached_disk.0;
            snap.disk_used_bytes = cached_disk.1;
            snap.disk_total_bytes = cached_disk.2;
            snap.uptime_secs = uptime_secs;
            snap.history = ring.iter().copied().collect();
        }

        if hwnd_raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    HWND(hwnd_raw as *mut c_void),
                    WM_SYS_SAMPLE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }

        let st = svc.ctrl.lock().unwrap_or_else(|e| e.into_inner());
        if !st.active {
            continue;
        }
        let _ = svc
            .cv
            .wait_timeout(st, Duration::from_millis(interval_ms as u64));
    }
}

/// Starts or pauses on-demand system monitoring. When `active == false`, the background
/// thread sleeps on a `Condvar` consuming 0% CPU.
pub fn configure(active: bool, notify_hwnd: HWND, interval_ms: u32) {
    let svc = service();
    if let Ok(mut st) = svc.ctrl.lock() {
        let changed = st.active != active
            || st.notify_hwnd != notify_hwnd.0 as usize
            || st.interval_ms != interval_ms;
        st.active = active;
        st.notify_hwnd = notify_hwnd.0 as usize;
        st.interval_ms = interval_ms.clamp(500, 10_000);
        if changed {
            svc.cv.notify_all();
        }
    }
}

/// Returns the latest non-blocking system telemetry snapshot.
pub fn snapshot() -> SystemSnapshot {
    service()
        .snap
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default()
}

pub fn format_gb(bytes: u64) -> String {
    let gb = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    if gb >= 100.0 {
        format!("{gb:.0} GB")
    } else {
        format!("{gb:.1} GB")
    }
}

pub fn format_uptime(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    if days > 0 {
        format!("{days}天 {hours}时")
    } else if hours > 0 {
        format!("{hours}小时 {mins}分")
    } else {
        format!("{mins}分钟")
    }
}
