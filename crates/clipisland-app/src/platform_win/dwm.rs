use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMNCRP_DISABLED, DWMNCRENDERINGPOLICY, DWMWA_BORDER_COLOR,
    DWMWA_NCRENDERING_POLICY, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWCP_DONOTROUND,
    DWMWCP_ROUND, DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};

/// Explicitly disables DWM non-client border, shadow, and Windows 11 8px auto-rounding
/// on `WS_EX_LAYERED` windows so our per-pixel alpha Direct2D island renders with a single
/// razor-sharp anti-aliased corner curve.
pub fn disable_dwm_frame(hwnd: HWND) {
    unsafe {
        let policy: DWMNCRENDERINGPOLICY = DWMNCRP_DISABLED;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_NCRENDERING_POLICY,
            &policy as *const _ as *const _,
            std::mem::size_of::<DWMNCRENDERINGPOLICY>() as u32,
        );
        let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
    }
}

/// Applies Windows 11 rounded corners + Acrylic transient backdrop (or graceful solid fallback
/// on Windows 10 / low-power mode) for normal framed windows like Settings.
pub fn apply_window_material(hwnd: HWND, dark_mode: bool, enable_acrylic: bool) {
    unsafe {
        let dark_val: i32 = if dark_mode { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );

        let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );

        let backdrop: DWM_SYSTEMBACKDROP_TYPE = if enable_acrylic {
            DWMSBT_TRANSIENTWINDOW
        } else {
            DWMSBT_NONE
        };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const _ as *const _,
            std::mem::size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
        );

        // Override Windows "Show accent color on title bars" so Settings & Color Picker
        // keep a cohesive dark/light titlebar instead of a bright system-accent strip.
        let caption_color = if dark_mode {
            COLORREF(0x001D_1917) // #17191D (BGR)
        } else {
            COLORREF(0x00FA_F8F6) // #F6F8FA (BGR)
        };
        let text_color = if dark_mode {
            COLORREF(0x00F0_ECF0) // light ink
        } else {
            COLORREF(0x0024_1E18) // dark ink
        };
        let _ = DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWA_CAPTION_COLOR,
            &caption_color as *const _ as *const _,
            std::mem::size_of::<COLORREF>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWA_TEXT_COLOR,
            &text_color as *const _ as *const _,
            std::mem::size_of::<COLORREF>() as u32,
        );
    }
}

/// Sets the hardware-composited 1px DWM rounded border color on Windows 11 (`DWMWA_BORDER_COLOR`),
/// falling back cleanly as a no-op on Windows 10.
pub fn apply_window_border_color(hwnd: HWND, border: COLORREF) {
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border as *const _ as *const _,
            std::mem::size_of::<COLORREF>() as u32,
        );
    }
}

/// Detects whether Windows 10/11 Apps are configured in Dark Mode.
pub fn is_system_dark_mode() -> bool {
    let subkey: Vec<u16> = OsStr::new(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
    )
    .encode_wide()
    .chain(Some(0))
    .collect();
    let val_name: Vec<u16> = OsStr::new("AppsUseLightTheme")
        .encode_wide()
        .chain(Some(0))
        .collect();

    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return true;
        }
        let mut data: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(val_name.as_ptr()),
            None,
            None,
            Some(&mut data as *mut u32 as *mut u8),
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        if ok {
            data == 0
        } else {
            true
        }
    }
}

/// Queries live Windows working set memory and handle count for the Performance Panel (FR-008).
pub fn query_process_metrics() -> (u64, u32) {
    unsafe {
        let proc = GetCurrentProcess();
        let mut mem = PROCESS_MEMORY_COUNTERS::default();
        let mem_bytes = if GetProcessMemoryInfo(
            proc,
            &mut mem,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        )
        .is_ok()
        {
            mem.WorkingSetSize as u64
        } else {
            0
        };

        let mut handles: u32 = 0;
        let _ = GetProcessHandleCount(proc, &mut handles);
        (mem_bytes, handles)
    }
}
