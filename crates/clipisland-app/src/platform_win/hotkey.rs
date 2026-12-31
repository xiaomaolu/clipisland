use clipisland_core::config::HotkeyConfig;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MOD_WIN,
};

pub const HOTKEY_ID_OPEN: i32 = 1;
pub const HOTKEY_ID_PAUSE: i32 = 2;
pub const HOTKEY_ID_FILE_SEARCH: i32 = 3;
pub const HOTKEY_ID_QUICK_NOTE: i32 = 4;

#[derive(Debug, Clone, Copy, Default)]
pub struct HotkeyRegistrationStatus {
    pub open_registered: bool,
    pub pause_registered: bool,
    pub file_search_registered: bool,
    pub quick_note_registered: bool,
}

impl HotkeyRegistrationStatus {
    pub fn has_conflict(self) -> bool {
        !(self.open_registered && self.pause_registered
            && self.file_search_registered && self.quick_note_registered)
    }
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
            "INSERT" | "INS" => vk = Some(0x2D),
            "DELETE" | "DEL" => vk = Some(0x2E),
            "HOME" => vk = Some(0x24),
            "END" => vk = Some(0x23),
            "PAGEUP" | "PGUP" => vk = Some(0x21),
            "PAGEDOWN" | "PGDN" => vk = Some(0x22),
            "UP" => vk = Some(0x26),
            "DOWN" => vk = Some(0x28),
            "LEFT" => vk = Some(0x25),
            "RIGHT" => vk = Some(0x27),
            "`" | "OEM3" => vk = Some(0xC0),
            "-" => vk = Some(0xBD),
            "=" => vk = Some(0xBB),
            "[" => vk = Some(0xDB),
            "]" => vk = Some(0xDD),
            "\\" => vk = Some(0xDC),
            ";" => vk = Some(0xBA),
            "'" => vk = Some(0xDE),
            "," => vk = Some(0xBC),
            "." => vk = Some(0xBE),
            "/" => vk = Some(0xBF),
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
                if (1..=24).contains(&num) {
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

/// Formats a captured Windows virtual key + modifier state into a canonical hotkey string
/// guaranteed to parse via [`parse_hotkey_spec`]. Returns `None` for pure modifier keys,
/// unsupported keys, or combos without at least one modifier.
pub fn format_hotkey_from_vk(
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
    vk: u32,
) -> Option<String> {
    if !(ctrl || alt || shift || win) {
        return None;
    }
    // Ignore standalone modifier key presses while user is holding them down.
    if matches!(
        vk,
        0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5
    ) {
        return None;
    }

    let key_name: String = match vk {
        0x30..=0x39 | 0x41..=0x5A => ((vk as u8) as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x20 => "Space".into(),
        0x09 => "Tab".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x21 => "PageUp".into(),
        0x22 => "PageDown".into(),
        0x26 => "Up".into(),
        0x28 => "Down".into(),
        0x25 => "Left".into(),
        0x27 => "Right".into(),
        0xC0 => "`".into(),
        0xBD => "-".into(),
        0xBB => "=".into(),
        0xDB => "[".into(),
        0xDD => "]".into(),
        0xDC => "\\".into(),
        0xBA => ";".into(),
        0xDE => "'".into(),
        0xBC => ",".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        _ => return None,
    };

    let mut parts: Vec<&str> = Vec::with_capacity(5);
    if ctrl {
        parts.push("Ctrl");
    }
    if win {
        parts.push("Win");
    }
    if shift {
        parts.push("Shift");
    }
    if alt {
        parts.push("Alt");
    }
    parts.push(&key_name);
    let spec = parts.join("+");
    parse_hotkey_spec(&spec).map(|_| spec)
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
        let file_search_ok = match parse_hotkey_spec(&cfg.file_search) {
            Some((mods, vk)) => {
                RegisterHotKey(hwnd, HOTKEY_ID_FILE_SEARCH, HOT_KEY_MODIFIERS(mods), vk).is_ok()
            }
            None => true,
        };
        HotkeyRegistrationStatus {
            open_registered: open_ok,
            pause_registered: pause_ok,
            file_search_registered: file_search_ok,
            quick_note_registered: parse_hotkey_spec(&cfg.quick_note).is_none_or(|(mods, vk)| {
                RegisterHotKey(hwnd, HOTKEY_ID_QUICK_NOTE, HOT_KEY_MODIFIERS(mods), vk).is_ok()
            }),
        }
    }
}

pub fn unregister_all_hotkeys(hwnd: HWND) {
    unsafe {
        let _ = UnregisterHotKey(hwnd, HOTKEY_ID_OPEN);
        let _ = UnregisterHotKey(hwnd, HOTKEY_ID_PAUSE);
        let _ = UnregisterHotKey(hwnd, HOTKEY_ID_FILE_SEARCH);
        let _ = UnregisterHotKey(hwnd, HOTKEY_ID_QUICK_NOTE);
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

    #[test]
    fn formats_and_roundtrips_custom_captured_keys() {
        let s1 = format_hotkey_from_vk(true, false, true, false, b'Q' as u32).unwrap();
        assert_eq!(s1, "Ctrl+Shift+Q");
        assert!(parse_hotkey_spec(&s1).is_some());

        let s2 = format_hotkey_from_vk(false, true, false, false, 0x20).unwrap();
        assert_eq!(s2, "Alt+Space");
        assert!(parse_hotkey_spec(&s2).is_some());

        let s3 = format_hotkey_from_vk(true, true, false, false, 0x77).unwrap();
        assert_eq!(s3, "Ctrl+Alt+F8");
        assert!(parse_hotkey_spec(&s3).is_some());

        let s4 = format_hotkey_from_vk(true, false, false, false, 0xC0).unwrap();
        assert_eq!(s4, "Ctrl+`");
        assert!(parse_hotkey_spec(&s4).is_some());

        // Standalone modifiers or unmodified keys must be rejected
        assert!(format_hotkey_from_vk(false, false, false, false, b'V' as u32).is_none());
        assert!(format_hotkey_from_vk(true, false, false, false, 0x11).is_none());
    }
}
