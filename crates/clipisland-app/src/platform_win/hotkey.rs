use clipisland_core::config::HotkeyConfig;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MOD_WIN,
};

pub const HOTKEY_ID_OPEN: i32 = 1;
pub const HOTKEY_ID_PAUSE: i32 = 2;

#[derive(Debug, Clone, Copy, Default)]
pub struct HotkeyRegistrationStatus {
    pub open_registered: bool,
    pub pause_registered: bool,
}

/// Parses a human-readable hotkey string such as `"Alt+V"`, `"Ctrl+Shift+V"`, `"Win+Shift+V"`,
/// or `"Ctrl+Alt+P"` into Win32 `(modifiers, virtual_key)`. Returns `None` if disabled/empty/invalid.
pub fn parse_hotkey_spec(spec: &str) -> Option<(u32, u32)> {
    let trimmed = spec.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("off") || trimmed == "禁用" {
        return None;
    }
    let mut mods: u32 = MOD_NOREPEAT.0;
    let mut vk: Option<u32> = None;

    for raw_part in trimmed.split('+') {
        let p = raw_part.trim().to_ascii_uppercase();
        if p.is_empty() {
            continue;
        }
        match p.as_str() {
            "CTRL" | "CONTROL" => mods |= MOD_CONTROL.0,
            "ALT" => mods |= MOD_ALT.0,
            "SHIFT" => mods |= MOD_SHIFT.0,
            "WIN" | "SUPER" | "META" => mods |= MOD_WIN.0,
            "SPACE" => vk = Some(0x20),
            "TAB" => vk = Some(0x09),
            "INSERT" => vk = Some(0x2D),
            s if s.len() == 1 => {
                let b = s.as_bytes()[0];
                if b.is_ascii_uppercase() || b.is_ascii_digit() {
                    vk = Some(b as u32);
                } else {
                    return None;
                }
            }
            s if s.starts_with('F') => {
                let num: u32 = s[1..].parse().ok()?;
                if (1..=12).contains(&num) {
                    vk = Some(0x6F + num); // VK_F1 = 0x70
                } else {
                    return None;
                }
            }
            _ => return None,
        }
    }

    // Require at least one modifier key so we never hijack plain typing keys globally.
    if (mods & !MOD_NOREPEAT.0) == 0 {
        return None;
    }
    vk.map(|k| (mods, k))
}

/// Registers (or hot-reloads) global hotkeys from `HotkeyConfig` and reports conflicts without crashing.
pub fn register_configured_hotkeys(hwnd: HWND, cfg: &HotkeyConfig) -> HotkeyRegistrationStatus {
    unregister_all_hotkeys(hwnd);
    unsafe {
        let open_ok = match parse_hotkey_spec(&cfg.open) {
            Some((mods, vk)) => {
                RegisterHotKey(hwnd, HOTKEY_ID_OPEN, HOT_KEY_MODIFIERS(mods), vk).is_ok()
            }
            None => true,
        };
        let pause_ok = match parse_hotkey_spec(&cfg.pause) {
            Some((mods, vk)) => {
                RegisterHotKey(hwnd, HOTKEY_ID_PAUSE, HOT_KEY_MODIFIERS(mods), vk).is_ok()
            }
            None => true,
        };
        HotkeyRegistrationStatus {
            open_registered: open_ok,
            pause_registered: pause_ok,
        }
    }
}

pub fn unregister_all_hotkeys(hwnd: HWND) {
    unsafe {
        let _ = UnregisterHotKey(hwnd, HOTKEY_ID_OPEN);
        let _ = UnregisterHotKey(hwnd, HOTKEY_ID_PAUSE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_and_custom_hotkeys() {
        let (m, vk) = parse_hotkey_spec("Alt+V").unwrap();
        assert_eq!(vk, b'V' as u32);
        assert_ne!(m & MOD_ALT.0, 0);

        let (m2, vk2) = parse_hotkey_spec("Ctrl+Shift+Alt+V").unwrap();
        assert_eq!(vk2, b'V' as u32);
        assert_ne!(m2 & MOD_CONTROL.0, 0);
        assert_ne!(m2 & MOD_SHIFT.0, 0);
        assert_ne!(m2 & MOD_ALT.0, 0);

        assert!(parse_hotkey_spec("Off").is_none());
        assert!(parse_hotkey_spec("V").is_none());
    }
}
