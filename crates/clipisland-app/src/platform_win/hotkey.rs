use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, VK_V,
};

pub const HOTKEY_ID_OPEN: i32 = 1;
pub const HOTKEY_ID_PAUSE: i32 = 2;

#[derive(Debug, Default)]
pub struct HotkeyRegistrationStatus {
    pub open_registered: bool,
    pub pause_registered: bool,
}

/// Registers PRD FR-009 default hotkeys (`Ctrl+Shift+V` open, `Ctrl+Shift+Alt+V` pause)
/// and reports any conflicts without crashing.
pub fn register_default_hotkeys(hwnd: HWND) -> HotkeyRegistrationStatus {
    unsafe {
        let open_ok = RegisterHotKey(
            hwnd,
            HOTKEY_ID_OPEN,
            HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0),
            VK_V.0 as u32,
        )
        .is_ok();

        let pause_ok = RegisterHotKey(
            hwnd,
            HOTKEY_ID_PAUSE,
            HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_SHIFT.0 | MOD_ALT.0 | MOD_NOREPEAT.0),
            VK_V.0 as u32,
        )
        .is_ok();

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
