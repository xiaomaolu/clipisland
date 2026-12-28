use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::ProcessStatus::K32GetModuleBaseNameW;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
    VK_CONTROL, VK_LSHIFT, VK_MENU, VK_RSHIFT, VK_SHIFT, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

/// Injects `Ctrl+V` (or `Ctrl+Shift+V` for Linux-style terminal emulators) into the currently
/// active foreground window using Win32 `SendInput`.
pub fn send_direct_paste(target_hwnd: HWND) {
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
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

fn key_event(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if key_up { KEYEVENTF_KEYUP } else { Default::default() },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn is_ctrl_shift_terminal(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    unsafe {
        let mut pid = 0u32;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return false;
        }
        let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut buf = [0u16; 260];
        let len = K32GetModuleBaseNameW(proc_h, None, &mut buf) as usize;
        let _ = CloseHandle(proc_h);
        if len == 0 {
            return false;
        }
        let name = String::from_utf16_lossy(&buf[..len]).to_ascii_lowercase();
        matches!(
            name.as_str(),
            "mintty.exe" | "alacritty.exe" | "wezterm-gui.exe" | "kitty.exe" | "hyper.exe"
        )
    }
}
