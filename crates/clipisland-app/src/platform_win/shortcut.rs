//! Desktop shortcut helpers and the first-run prompt for the portable (no-installer) build.
//!
//! The app is shipped as a single portable executable, so Windows never creates a Start-menu or
//! desktop entry. On the first non-portable launch (and only when no shortcut pointing to the
//! current exe exists), a one-time prompt offers to create `布吉岛.lnk` on the user's real
//! Desktop (respecting OneDrive desktop redirection). A tray menu item can create/refresh it
//! later at any time.

use crate::platform_win::desktop_zones::resolve_desktop_dirs;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
use windows::Win32::UI::Shell::IShellLinkW;
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDYES, MB_DEFBUTTON1, MB_ICONQUESTION, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND,
    MB_TOPMOST, MB_YESNO,
};

/// CLSID_ShellLink ({00021401-0000-0000-C000-000000000046}).
const CLSID_SHELL_LINK: windows::core::GUID =
    windows::core::GUID::from_u128(0x00021401_0000_0000_c000_000000000046);

pub const SHORTCUT_FILE_NAME: &str = "布吉岛.lnk";

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn to_wide_os(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

pub fn desktop_shortcut_path() -> Option<PathBuf> {
    resolve_desktop_dirs()
        .0
        .map(|desktop| desktop.join(SHORTCUT_FILE_NAME))
}

fn normalize_path(path: &Path) -> String {
    let s = path.to_string_lossy().replace('/', "\\");
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    s.trim_end_matches('\\').to_lowercase()
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    normalize_path(a) == normalize_path(b)
}

/// Returns true when `布吉岛.lnk` exists on the real Desktop and points at the running exe.
/// Failure to read an existing shortcut is treated as "present" (don't nag the user).
pub fn desktop_shortcut_points_to_current_exe() -> bool {
    let Some(link_path) = desktop_shortcut_path() else {
        return false;
    };
    if !link_path.exists() {
        return false;
    }
    unsafe {
        let Ok(link) = CoCreateInstance::<_, IShellLinkW>(&CLSID_SHELL_LINK, None, CLSCTX_INPROC_SERVER)
        else {
            return true;
        };
        let Ok(persist) = link.cast::<IPersistFile>() else {
            return true;
        };
        let link_w = to_wide_os(link_path.as_os_str());
        if persist.Load(PCWSTR(link_w.as_ptr()), STGM_READ).is_err() {
            return true;
        }
        let mut buf = [0u16; 1024];
        if link.GetPath(&mut buf, std::ptr::null_mut(), 0).is_err() {
            return false;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let target = PathBuf::from(String::from_utf16_lossy(&buf[..len]));
        let Ok(current) = std::env::current_exe() else {
            return false;
        };
        paths_equal(&target, &current)
    }
}

/// Creates (or replaces) `布吉岛.lnk` on the user's Desktop pointing at the running executable.
pub fn create_desktop_shortcut() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法获取当前程序路径：{e}"))?;
    let link_path = desktop_shortcut_path().ok_or_else(|| "无法定位当前用户的桌面目录".to_string())?;
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&CLSID_SHELL_LINK, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("无法创建快捷方式接口：{e}"))?;
        let exe_w = to_wide_os(exe.as_os_str());
        link.SetPath(PCWSTR(exe_w.as_ptr()))
            .map_err(|e| format!("无法设置快捷方式目标：{e}"))?;
        let desc = to_wide("布吉岛 — 桌面剪贴板与桌面卡");
        let _ = link.SetDescription(PCWSTR(desc.as_ptr()));
        let _ = link.SetIconLocation(PCWSTR(exe_w.as_ptr()), 0);
        if let Some(parent) = exe.parent() {
            let cwd = to_wide_os(parent.as_os_str());
            let _ = link.SetWorkingDirectory(PCWSTR(cwd.as_ptr()));
        }
        let persist: IPersistFile = link.cast().map_err(|e| format!("无法保存快捷方式：{e}"))?;
        let link_w = to_wide_os(link_path.as_os_str());
        persist
            .Save(PCWSTR(link_w.as_ptr()), true)
            .map_err(|e| format!("写入桌面快捷方式失败：{e}"))?;
    }
    Ok(link_path)
}

pub fn show_error(message: &str) {
    let text = to_wide(message);
    let caption = to_wide("布吉岛");
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            PCWSTR(caption.as_ptr()),
            MB_OK | MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST,
        );
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShortcutPromptOutcome {
    Skip,
    Created,
    Declined,
    Failed(String),
}

/// Whether the one-time portable desktop shortcut prompt should be skipped.
pub fn should_skip_shortcut_prompt(
    portable_mode: bool,
    already_prompted: bool,
    autostart_enabled: bool,
) -> bool {
    portable_mode || already_prompted || autostart_enabled
}

/// One-time prompt for the portable build. Returns `Skip` when already asked, in isolated
/// `--portable` mode, when autostart is already enabled, or when a matching desktop shortcut exists.
pub fn maybe_prompt_for_desktop_shortcut(
    portable_mode: bool,
    already_prompted: bool,
    autostart_enabled: bool,
) -> ShortcutPromptOutcome {
    if should_skip_shortcut_prompt(portable_mode, already_prompted, autostart_enabled) {
        return ShortcutPromptOutcome::Skip;
    }
    if desktop_shortcut_points_to_current_exe() {
        return ShortcutPromptOutcome::Skip;
    }
    let text = "布吉岛是免安装程序，不会自动生成桌面入口。\n\n是否在桌面创建「布吉岛」快捷方式，方便以后直接双击启动？\n\n选择「否」后，仍可随时在右下角托盘图标右键菜单中选择「创建桌面快捷方式」。";
    let caption = "布吉岛 · 创建桌面快捷方式";
    let text_w = to_wide(text);
    let caption_w = to_wide(caption);
    let result = unsafe {
        MessageBoxW(
            HWND::default(),
            PCWSTR(text_w.as_ptr()),
            PCWSTR(caption_w.as_ptr()),
            MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST | MB_DEFBUTTON1,
        )
    };
    if result == IDYES {
        match create_desktop_shortcut() {
            Ok(_) => ShortcutPromptOutcome::Created,
            Err(err) => {
                show_error(&format!("创建桌面快捷方式失败：{err}"));
                ShortcutPromptOutcome::Failed(err)
            }
        }
    } else {
        ShortcutPromptOutcome::Declined
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_file_name_is_expected_lnk() {
        assert_eq!(SHORTCUT_FILE_NAME, "布吉岛.lnk");
        assert!(SHORTCUT_FILE_NAME.ends_with(".lnk"));
    }

    #[test]
    fn path_comparison_is_case_and_separator_insensitive() {
        assert!(paths_equal(Path::new(r"D:\Apps\布吉岛.exe"), Path::new("d:/apps/布吉岛.exe")));
        assert!(paths_equal(Path::new(r"\\?\D:\Apps\Bug.exe"), Path::new(r"d:\apps\bug.exe")));
        assert!(!paths_equal(Path::new(r"D:\Apps\a.exe"), Path::new(r"D:\Apps\b.exe")));
    }

    #[test]
    fn skip_predicate_respects_portable_prompted_and_autostart() {
        assert!(!should_skip_shortcut_prompt(false, false, false));
        assert!(should_skip_shortcut_prompt(true, false, false));
        assert!(should_skip_shortcut_prompt(false, true, false));
        assert!(should_skip_shortcut_prompt(false, false, true));
    }
}
