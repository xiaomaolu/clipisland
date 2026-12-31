use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::System::Threading::{QueryFullProcessImageNameW, PROCESS_NAME_FORMAT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
    VK_CONTROL, VK_LSHIFT, VK_MENU, VK_RSHIFT, VK_SHIFT, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

/// Injects `Ctrl+V` (or `Ctrl+Shift+V` for Linux-style terminal emulators) into the currently
/// active foreground window using Win32 `SendInput`.
pub fn send_direct_paste(target_hwnd: HWND, sequence: u32) -> bool {
    let use_ctrl_shift = is_ctrl_shift_terminal(target_hwnd);

    let mut inputs: Vec<INPUT> = Vec::with_capacity(10);
    // Ensure any modifier keys still held from triggering (e.g., Alt/Shift) are cleanly released.
    inputs.push(key_event(VK_MENU, true));
    inputs.push(key_event(VK_LSHIFT, true));
    inputs.push(key_event(VK_RSHIFT, true));

    inputs.push(key_event(VK_CONTROL, false));
    if use_ctrl_shift {
        inputs.push(key_event(VK_SHIFT, false));
    }
    inputs.push(key_event(VK_V, false));
    inputs.push(key_event(VK_V, true));
    if use_ctrl_shift {
        inputs.push(key_event(VK_SHIFT, true));
    }
    inputs.push(key_event(VK_CONTROL, true));

    unsafe {
        // SendInput is not targeted. Never inject after a focus or clipboard change.
        if !paste_is_current(
            target_hwnd,
            windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow(),
            sequence,
            windows::Win32::System::DataExchange::GetClipboardSequenceNumber(),
        ) {
            return false;
        }
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) == inputs.len() as u32
    }
}

fn key_event(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if key_up {
                    KEYEVENTF_KEYUP
                } else {
                    Default::default()
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn is_ctrl_shift_terminal(hwnd: HWND) -> bool {
    matches!(
        target_name(hwnd).to_ascii_lowercase().as_str(),
        "mintty" | "alacritty" | "wezterm-gui" | "kitty" | "hyper"
    )
}

pub(super) fn target_name(hwnd: HWND) -> String {
    if hwnd.0.is_null() {
        return String::new();
    }
    unsafe {
        let mut pid = 0u32;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return String::new();
        }
        let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            proc_h,
            PROCESS_NAME_FORMAT(0),
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(proc_h);
        if ok.is_err() {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        std::path::Path::new(&path)
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
}

fn paste_is_current(target: HWND, foreground: HWND, expected: u32, current: u32) -> bool {
    !target.0.is_null() && target == foreground && expected != 0 && expected == current
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_requires_original_window_and_clipboard() {
        let a = HWND(1usize as _);
        let b = HWND(2usize as _);
        assert!(paste_is_current(a, a, 42, 42));
        assert!(!paste_is_current(a, b, 42, 42));
        assert!(!paste_is_current(a, a, 42, 43));
        assert!(!paste_is_current(a, a, 0, 0));
        assert!(!paste_is_current(HWND::default(), HWND::default(), 42, 42));
    }
}
