use clipisland_core::updater::CURRENT_VERSION;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, LoadIconW, SetForegroundWindow,
    TrackPopupMenu, IDI_APPLICATION, MF_SEPARATOR, MF_STRING, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RIGHTBUTTON,
};

pub use crate::platform_win::messages::WM_TRAY_ICON;

pub const MENU_ID_OPEN: usize = 1001;
pub const MENU_ID_PAUSE: usize = 1002;
pub const MENU_ID_SETTINGS: usize = 1003;
pub const MENU_ID_EXPORT_JSON: usize = 1004;
pub const MENU_ID_EXPORT_CSV: usize = 1005;
pub const MENU_ID_EXPORT_IMAGES: usize = 1006;
pub const MENU_ID_CLEAR: usize = 1007;
pub const MENU_ID_QUIT: usize = 1008;
pub const MENU_ID_CHECK_UPDATE: usize = 1009;
pub const MENU_ID_DESKTOP_WIDGETS: usize = 1010;
pub const MENU_ID_TRIGGER_OVERLAY: usize = 1011;
    pub const MENU_ID_DESKTOP_ZONES: usize = 1012;
    pub const MENU_ID_RESTORE_DESKTOP_ICONS: usize = 1013;
    pub const MENU_ID_SHOW_HIDDEN_WIDGETS: usize = 1014;
    pub const MENU_ID_CREATE_SHORTCUT: usize = 1015;

pub struct TrayIcon {
    hwnd: HWND,
}

impl TrayIcon {
    pub fn install(hwnd: HWND, paused: bool) -> Self {
        let mut nid = build_nid(hwnd, paused);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &mut nid);
        }
        Self { hwnd }
    }

    pub fn update_status(&self, paused: bool) {
        let mut nid = build_nid(self.hwnd, paused);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &mut nid);
        }
    }

}

/// Shows the tray context menu for `hwnd`.
///
/// MUST be called without holding any borrow of the global `APP` RefCell: `TrackPopupMenu`
/// runs a modal message loop that dispatches timers/posts to the main window, and those
/// handlers legitimately borrow `APP` mutably. Holding a borrow here caused a release-mode
/// `RefCell already borrowed` abort whenever the menu stayed open long enough for a network
/// sample or other timer message to arrive.
pub fn show_context_menu(hwnd: HWND, paused: bool, open_hotkey: &str, hidden_widgets: usize) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
            let open_label = if open_hotkey.trim().is_empty() {
                "打开布吉岛".to_string()
            } else {
                format!("打开布吉岛 ({open_hotkey})")
            };
            append_item(menu, MENU_ID_OPEN, &open_label);
            append_item(
                menu,
                MENU_ID_PAUSE,
                if paused { "恢复剪贴板记录" } else { "暂停剪贴板记录" },
            );
            append_item(menu, MENU_ID_TRIGGER_OVERLAY, "调整顶部触发区...");
            append_item(menu, MENU_ID_SETTINGS, "设置与性能诊断...");
                append_item(menu, MENU_ID_DESKTOP_ZONES, "桌面整理与中转站...");
                append_item(menu, MENU_ID_RESTORE_DESKTOP_ICONS, "恢复系统原生桌面图标");
                append_item(menu, MENU_ID_DESKTOP_WIDGETS, "桌面卡设置...");
                append_item(menu, MENU_ID_CREATE_SHORTCUT, "创建桌面快捷方式");
                if hidden_widgets > 0 {
                    append_item(menu, MENU_ID_SHOW_HIDDEN_WIDGETS, &format!("显示已隐藏的桌面卡（{hidden_widgets}）"));
                }
            append_item(menu, MENU_ID_CHECK_UPDATE, &format!("检查更新 (v{CURRENT_VERSION})..."));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            append_item(menu, MENU_ID_EXPORT_JSON, "导出历史 (JSON)");
            append_item(menu, MENU_ID_EXPORT_CSV, "导出历史 (CSV)");
            append_item(menu, MENU_ID_EXPORT_IMAGES, "导出图片包 (PNG)");
            append_item(menu, MENU_ID_CLEAR, "清空非收藏历史");
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            append_item(menu, MENU_ID_QUIT, "退出布吉岛");

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let _ = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &mut nid);
        }
    }
}

fn build_nid(hwnd: HWND, paused: bool) -> NOTIFYICONDATAW {
    let tip = if paused {
        format!("布吉岛 v{CURRENT_VERSION} — 已暂停记录")
    } else {
        format!("布吉岛 v{CURRENT_VERSION} — 剪贴板监听中")
    };
    let mut tip_buf = [0u16; 128];
    for (dst, src) in tip_buf.iter_mut().zip(OsStr::new(&tip).encode_wide()) {
        *dst = src;
    }

    let hicon = unsafe {
        let hinst = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).ok();
        hinst
            .and_then(|h| LoadIconW(h, PCWSTR(1 as *const u16)).ok())
            .or_else(|| LoadIconW(None, IDI_APPLICATION).ok())
            .unwrap_or_default()
    };
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY_ICON,
        hIcon: hicon,
        szTip: tip_buf,
        ..Default::default()
    }
}

unsafe fn append_item(menu: windows::Win32::UI::WindowsAndMessaging::HMENU, id: usize, label: &str) {
    let w: Vec<u16> = OsStr::new(label).encode_wide().chain(Some(0)).collect();
    let _ = AppendMenuW(menu, MF_STRING, id, PCWSTR(w.as_ptr()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_tray_menu_ids_are_unique() {
        let ids = [
            MENU_ID_OPEN, MENU_ID_PAUSE, MENU_ID_SETTINGS, MENU_ID_EXPORT_JSON, MENU_ID_EXPORT_CSV,
            MENU_ID_EXPORT_IMAGES, MENU_ID_CLEAR, MENU_ID_QUIT, MENU_ID_CHECK_UPDATE,
        MENU_ID_DESKTOP_WIDGETS, MENU_ID_TRIGGER_OVERLAY, MENU_ID_SHOW_HIDDEN_WIDGETS,
        MENU_ID_CREATE_SHORTCUT,
        ];
        let mut sorted = ids.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), ids.len(), "duplicate tray menu command ID");
    }
}
