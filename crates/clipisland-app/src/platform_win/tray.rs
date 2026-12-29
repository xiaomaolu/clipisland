use crate::kubai_icons::KubaiIcon;
use crate::platform_win::d2d_menu::{show_popup_menu, MenuChip, MenuEntry};
use clipisland_core::updater::CURRENT_VERSION;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    LoadIconW, PostMessageW, IDI_APPLICATION, WM_COMMAND,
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

/// Shows the Direct2D tray context menu for `hwnd`.
///
/// MUST be called without holding any borrow of the global `APP` RefCell: `show_popup_menu`
/// runs a modal message loop that dispatches timers/posts to the main window.
pub fn show_context_menu(
    hwnd: HWND,
    paused: bool,
    open_hotkey: &str,
    hidden_widgets: usize,
    dark: bool,
) {
    let hk = open_hotkey.trim();
    let hidden_meta = format!("{hidden_widgets} 张");
    let ver_meta = format!("v{CURRENT_VERSION}");
    let export_chips = [
        MenuChip {
            id: MENU_ID_EXPORT_JSON,
            label: "JSON",
            active: false,
        },
        MenuChip {
            id: MENU_ID_EXPORT_CSV,
            label: "CSV",
            active: false,
        },
        MenuChip {
            id: MENU_ID_EXPORT_IMAGES,
            label: "PNG",
            active: false,
        },
    ];
    let desktop_tool_chips = [
        MenuChip {
            id: MENU_ID_CREATE_SHORTCUT,
            label: "创建快捷方式",
            active: false,
        },
        MenuChip {
            id: MENU_ID_RESTORE_DESKTOP_ICONS,
            label: "恢复桌面图标",
            active: false,
        },
    ];

    let mut entries: Vec<MenuEntry<'_>> = Vec::with_capacity(14);
    entries.push(
        MenuEntry::action(MENU_ID_OPEN, "打开布吉岛")
            .with_icon(KubaiIcon::Clipboard)
            .with_meta(hk),
    );
    entries.push(
        MenuEntry::action(
            MENU_ID_PAUSE,
            if paused {
                "恢复剪贴板记录"
            } else {
                "暂停剪贴板记录"
            },
        )
        .with_icon(if paused {
            KubaiIcon::Play
        } else {
            KubaiIcon::Pause
        }),
    );
    entries.push(
        MenuEntry::action(MENU_ID_TRIGGER_OVERLAY, "调整顶部触发区")
            .with_icon(KubaiIcon::LayoutPanelTop),
    );
    entries.push(MenuEntry::Separator);

    entries.push(
        MenuEntry::action(MENU_ID_DESKTOP_WIDGETS, "桌面卡设置").with_icon(KubaiIcon::Activity),
    );
    if hidden_widgets > 0 {
        entries.push(
            MenuEntry::action(MENU_ID_SHOW_HIDDEN_WIDGETS, "显示已隐藏桌面卡")
                .with_icon(KubaiIcon::Eye)
                .with_meta(&hidden_meta),
        );
    }
    entries.push(
        MenuEntry::action(MENU_ID_DESKTOP_ZONES, "桌面整理与中转站").with_icon(KubaiIcon::Folder),
    );
    entries.push(MenuEntry::chips("桌面工具", &desktop_tool_chips));
    entries.push(MenuEntry::Separator);

    entries.push(MenuEntry::chips("导出历史", &export_chips));
    entries.push(
        MenuEntry::action(MENU_ID_CLEAR, "清空非收藏历史")
            .with_icon(KubaiIcon::Trash)
            .danger()
            .with_confirm("再次点击确认清空"),
    );
    entries.push(
        MenuEntry::action(MENU_ID_SETTINGS, "设置与性能诊断").with_icon(KubaiIcon::Settings),
    );
    entries.push(
        MenuEntry::action(MENU_ID_CHECK_UPDATE, "检查更新")
            .with_icon(KubaiIcon::CloudDownload)
            .with_meta(&ver_meta),
    );
    entries.push(MenuEntry::Separator);
    entries.push(
        MenuEntry::action(MENU_ID_QUIT, "退出布吉岛")
            .with_icon(KubaiIcon::Close)
            .danger(),
    );

    let cmd = show_popup_menu(hwnd, None, dark, true, &entries);
    if cmd != 0 {
        unsafe {
            let _ = PostMessageW(hwnd, WM_COMMAND, WPARAM(cmd), LPARAM(0));
        }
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
