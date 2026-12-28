use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_SET_VALUE, REG_SZ,
};

const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "布吉岛";
/// Previous registry value name; cleaned up so an upgrade never registers two startup entries.
const LEGACY_VALUE_NAME: &str = "ClipIsland";

/// Opt-in autostart registration in HKCU\...\Run (FR-008: default OFF).
pub fn set_autostart(enabled: bool) -> std::io::Result<()> {
    let subkey_w = to_wide(RUN_SUBKEY);
    let name_w = to_wide(VALUE_NAME);
    let legacy_w = to_wide(LEGACY_VALUE_NAME);
    unsafe {
        let mut hkey = HKEY::default();
        let status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        );
        if status.is_err() {
            return Err(std::io::Error::other("failed to open HKCU Run registry key"));
        }

        let res = if enabled {
            let exe = std::env::current_exe()?;
            let cmd = format!("\"{}\"", exe.display());
            let cmd_w = to_wide(&cmd);
            let bytes = std::slice::from_raw_parts(
                cmd_w.as_ptr() as *const u8,
                cmd_w.len() * std::mem::size_of::<u16>(),
            );
            let set = RegSetValueExW(hkey, PCWSTR(name_w.as_ptr()), 0, REG_SZ, Some(bytes));
            let _ = RegDeleteValueW(hkey, PCWSTR(legacy_w.as_ptr()));
            set
        } else {
            let _ = RegDeleteValueW(hkey, PCWSTR(name_w.as_ptr()));
            let _ = RegDeleteValueW(hkey, PCWSTR(legacy_w.as_ptr()));
            windows::Win32::Foundation::ERROR_SUCCESS
        };

        let _ = RegCloseKey(hkey);
        if res.is_err() {
            return Err(std::io::Error::other("failed to update autostart value"));
        }
    }
    Ok(())
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}
