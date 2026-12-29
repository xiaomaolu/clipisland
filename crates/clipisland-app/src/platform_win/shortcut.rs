//! Desktop shortcut helpers and the first-run prompt for the portable (no-installer) build.
//!
//! The app is shipped as a single portable executable, so Windows never creates a Start-menu or
//! desktop entry. On the first non-portable launch (and only when no shortcut pointing to the
//! current exe exists), a one-time prompt offers to create `布吉岛.lnk` on the user's real
//! Desktop (respecting OneDrive desktop redirection). A tray menu item can create/refresh it
//! later at any time.

use crate::platform_win::d2d_kit::{self, CachedAlign, CachedFontKind};
use crate::platform_win::desktop_zones::resolve_desktop_dirs;
use crate::platform_win::dwm::disable_dwm_frame;
use crate::platform_win::icons;
use crate::platform_win::island_window;
use crate::platform_win::layered_surface::{LayeredD2dSurface, ShadowSpec};
use crate::platform_win::typography::TypographyContext;
use crate::ui_model::{ThemePalette, UiRadius};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1RenderTarget, ID2D1StrokeStyle,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::Com::{
    CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE, VK_RETURN, VK_SPACE,
};
use windows::Win32::UI::Shell::IShellLinkW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, LoadCursorW, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassW,
    SetCursor, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW, IDC_HAND, MA_ACTIVATE, MB_ICONWARNING, MB_OK,
    MB_SETFOREGROUND, MB_TOPMOST, MSG, SWP_NOACTIVATE, SW_SHOW, WM_CLOSE, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NULL, WM_QUIT, WM_SETCURSOR,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

/// CLSID_ShellLink ({00021401-0000-0000-C000-000000000046}).
const CLSID_SHELL_LINK: windows::core::GUID =
    windows::core::GUID::from_u128(0x00021401_0000_0000_c000_000000000046);

const SHORTCUT_PROMPT_CLASS: PCWSTR = w!("ClipIslandShortcutPromptWnd");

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

/// Displays a sleek Direct2D layered brand card in the bottom-right corner of the primary
/// work area asking whether to create `布吉岛.lnk` on the Desktop.
fn show_shortcut_brand_prompt() -> bool {
    const CARD_W: f32 = 352.0;
    const CARD_H: f32 = 144.0;
    const PAD_X: f32 = 20.0;
    const PAD_TOP: f32 = 12.0;
    const PAD_BOT: f32 = 24.0;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum BtnHover {
        None,
        Decline,
        Accept,
    }

    struct PromptCtx {
        hwnd: HWND,
        dark: bool,
        scale: f32,
        dst_x: i32,
        dst_y: i32,
        win_w_px: i32,
        win_h_px: i32,
        factory: ID2D1Factory,
        typo: TypographyContext,
        stroke: Option<ID2D1StrokeStyle>,
        surface: LayeredD2dSurface,
        hover: BtnHover,
        tracking_mouse: bool,
        accepted: bool,
        done: bool,
    }

    fn decline_rect() -> D2D_RECT_F {
        D2D_RECT_F {
            left: 128.0,
            top: 98.0,
            right: 214.0,
            bottom: 128.0,
        }
    }

    fn accept_rect() -> D2D_RECT_F {
        D2D_RECT_F {
            left: 222.0,
            top: 98.0,
            right: 334.0,
            bottom: 128.0,
        }
    }

    fn hit(r: D2D_RECT_F, x: f32, y: f32) -> bool {
        x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
    }

    unsafe fn render_card(ctx: &mut PromptCtx) {
        if ctx
            .surface
            .ensure_size(ctx.win_w_px, ctx.win_h_px, ctx.scale)
            .is_err()
        {
            return;
        }
        let pal = if ctx.dark {
            ThemePalette::DARK
        } else {
            ThemePalette::LIGHT
        };
        let rt: ID2D1RenderTarget = ctx.surface.rt.clone().into();
        ctx.typo.apply_render_target_tuning(&rt, ctx.dark);

        let ox = PAD_X;
        let oy = PAD_TOP;
        let shadow = [
            Some(ShadowSpec {
                x: ox,
                y: oy,
                w: CARD_W,
                h: CARD_H,
                radius: UiRadius::PANEL,
                offset_y: 8.0,
                sigma: 11.0,
                max_alpha: if ctx.dark { 0.44 } else { 0.22 },
                contact: true,
                cutout_interior: false,
            }),
            None,
        ];

        rt.BeginDraw();
        rt.Clear(Some(&D2D1_COLOR_F::default()));
        ctx.surface.draw_d2d_shadows(&ctx.factory, shadow);

        let card_bg = if ctx.dark {
            [0.110, 0.118, 0.138, 0.985]
        } else {
            [0.992, 0.994, 0.998, 0.992]
        };
        let card_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: ox,
                top: oy,
                right: ox + CARD_W,
                bottom: oy + CARD_H,
            },
            radiusX: UiRadius::PANEL,
            radiusY: UiRadius::PANEL,
        };
        if let Some(b_bg) = d2d_kit::cached_brush(&rt, card_bg) {
            rt.FillRoundedRectangle(&card_rr, &b_bg);
        }

        // Brand mark badge
        if let Some(b_badge) = d2d_kit::cached_brush(&rt, pal.accent_soft) {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: ox + 18.0,
                        top: oy + 18.0,
                        right: ox + 54.0,
                        bottom: oy + 54.0,
                    },
                    radiusX: UiRadius::ITEM,
                    radiusY: UiRadius::ITEM,
                },
                &b_badge,
            );
        }
        if let (Some(b_ink1), Some(b_acc), Some(b_ink2)) = (
            d2d_kit::cached_brush(&rt, pal.ink_primary),
            d2d_kit::cached_brush(&rt, pal.accent),
            d2d_kit::cached_brush(&rt, pal.ink_secondary),
        ) {
            icons::draw_brand_mark_sized(
                &rt,
                ox + 26.0,
                oy + 26.0,
                20.0,
                &b_ink1,
                &b_acc,
                &b_ink2,
                ctx.stroke.as_ref(),
            );
        }

        // Title & concise body copy
        if let (Some(fmt), Some(b_ink1)) = (
            d2d_kit::cached_text_format(
                &ctx.typo,
                CachedFontKind::UiSemiBold,
                14.0,
                CachedAlign::Leading,
                false,
            ),
            d2d_kit::cached_brush(&rt, pal.ink_primary),
        ) {
            d2d_kit::draw_text_clipped(
                &rt,
                &fmt,
                "在桌面创建「布吉岛」快捷方式？",
                D2D_RECT_F {
                    left: ox + 66.0,
                    top: oy + 18.0,
                    right: ox + CARD_W - 18.0,
                    bottom: oy + 38.0,
                },
                &b_ink1,
            );
        }
        if let (Some(fmt), Some(b_ink2)) = (
            d2d_kit::cached_text_format(
                &ctx.typo,
                CachedFontKind::UiNormal,
                12.0,
                CachedAlign::Leading,
                true,
            ),
            d2d_kit::cached_brush(&rt, pal.ink_secondary),
        ) {
            d2d_kit::draw_text_clipped(
                &rt,
                &fmt,
                "免安装版不会自动生成入口，稍后也可在托盘菜单随时创建。",
                D2D_RECT_F {
                    left: ox + 66.0,
                    top: oy + 42.0,
                    right: ox + CARD_W - 18.0,
                    bottom: oy + 86.0,
                },
                &b_ink2,
            );
        }

        // Decline button ("暂不需要")
        let dr_local = decline_rect();
        let dr = D2D_RECT_F {
            left: ox + dr_local.left,
            top: oy + dr_local.top,
            right: ox + dr_local.right,
            bottom: oy + dr_local.bottom,
        };
        let d_bg = if ctx.hover == BtnHover::Decline {
            pal.btn_hover
        } else {
            pal.row_selected
        };
        if let Some(b_d) = d2d_kit::cached_brush(&rt, d_bg) {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: dr,
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                },
                &b_d,
            );
        }
        if let Some(b_hair) = d2d_kit::cached_brush(&rt, pal.hairline) {
            rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: dr,
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                },
                &b_hair,
                1.0,
                None,
            );
        }
        if let (Some(fmt), Some(b_ink2)) = (
            d2d_kit::cached_text_format(
                &ctx.typo,
                CachedFontKind::UiMedium,
                12.0,
                CachedAlign::CenterMiddle,
                false,
            ),
            d2d_kit::cached_brush(&rt, pal.ink_secondary),
        ) {
            d2d_kit::draw_text_clipped(&rt, &fmt, "暂不需要", dr, &b_ink2);
        }

        // Primary Accept button ("创建快捷方式")
        let ar_local = accept_rect();
        let ar = D2D_RECT_F {
            left: ox + ar_local.left,
            top: oy + ar_local.top,
            right: ox + ar_local.right,
            bottom: oy + ar_local.bottom,
        };
        let a_bg = if ctx.hover == BtnHover::Accept {
            [
                (pal.accent[0] + 0.07).min(1.0),
                (pal.accent[1] + 0.07).min(1.0),
                (pal.accent[2] + 0.07).min(1.0),
                1.0,
            ]
        } else {
            pal.accent
        };
        if let Some(b_a) = d2d_kit::cached_brush(&rt, a_bg) {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: ar,
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                },
                &b_a,
            );
        }
        if let (Some(fmt), Some(b_w)) = (
            d2d_kit::cached_text_format(
                &ctx.typo,
                CachedFontKind::UiSemiBold,
                12.0,
                CachedAlign::CenterMiddle,
                false,
            ),
            d2d_kit::cached_brush(&rt, [1.0, 1.0, 1.0, 1.0]),
        ) {
            d2d_kit::draw_text_clipped(&rt, &fmt, "创建快捷方式", ar, &b_w);
        }

        // Outer border + subtle inner highlight
        if let Some(b_border) = d2d_kit::cached_brush(&rt, pal.island_border) {
            rt.DrawRoundedRectangle(&card_rr, &b_border, 1.0, None);
        }
        if let Some(b_hl) = d2d_kit::cached_brush(&rt, pal.island_inner_hl) {
            rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: ox + 1.0,
                        top: oy + 1.0,
                        right: ox + CARD_W - 1.0,
                        bottom: oy + CARD_H - 1.0,
                    },
                    radiusX: UiRadius::PANEL_INNER_HL,
                    radiusY: UiRadius::PANEL_INNER_HL,
                },
                &b_hl,
                0.7,
                None,
            );
        }

        let _ = rt.EndDraw(None, None);
        ctx.surface.present(ctx.hwnd, ctx.dst_x, ctx.dst_y);
    }

    unsafe extern "system" fn prompt_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PromptCtx;
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_ACTIVATE as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_SETCURSOR => {
                if !ptr.is_null() && (*ptr).hover != BtnHover::None {
                    if let Ok(cur) = LoadCursorW(None, IDC_HAND) {
                        SetCursor(cur);
                        return LRESULT(1);
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_MOUSEMOVE => {
                if !ptr.is_null() {
                    let ctx = &mut *ptr;
                    if !ctx.tracking_mouse {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                        ctx.tracking_mouse = true;
                    }
                    let lx = (lparam.0 & 0xFFFF) as i16 as f32 / ctx.scale - PAD_X;
                    let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / ctx.scale - PAD_TOP;
                    let next = if hit(accept_rect(), lx, ly) {
                        BtnHover::Accept
                    } else if hit(decline_rect(), lx, ly) {
                        BtnHover::Decline
                    } else {
                        BtnHover::None
                    };
                    if next != ctx.hover {
                        ctx.hover = next;
                        render_card(ctx);
                    }
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                if !ptr.is_null() {
                    let ctx = &mut *ptr;
                    ctx.tracking_mouse = false;
                    if ctx.hover != BtnHover::None {
                        ctx.hover = BtnHover::None;
                        render_card(ctx);
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                if !ptr.is_null() {
                    let ctx = &mut *ptr;
                    let lx = (lparam.0 & 0xFFFF) as i16 as f32 / ctx.scale - PAD_X;
                    let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / ctx.scale - PAD_TOP;
                    if hit(accept_rect(), lx, ly) {
                        ctx.accepted = true;
                        ctx.done = true;
                        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
                    } else if hit(decline_rect(), lx, ly) {
                        ctx.accepted = false;
                        ctx.done = true;
                        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
                    }
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                if !ptr.is_null() {
                    let ctx = &mut *ptr;
                    let vk = (wparam.0 & 0xFFFF) as u16;
                    if vk == VK_RETURN.0 || vk == VK_SPACE.0 {
                        ctx.accepted = true;
                        ctx.done = true;
                        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
                    } else if vk == VK_ESCAPE.0 {
                        ctx.accepted = false;
                        ctx.done = true;
                        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
                    }
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                if !ptr.is_null() {
                    let ctx = &mut *ptr;
                    ctx.accepted = false;
                    ctx.done = true;
                    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else {
            return false;
        };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(prompt_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: SHORTCUT_PROMPT_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            SHORTCUT_PROMPT_CLASS,
            w!("布吉岛 · 创建桌面快捷方式"),
            WS_POPUP,
            0,
            0,
            400,
            180,
            None,
            None,
            hinst,
            None,
        ) else {
            return false;
        };
        if hwnd.is_invalid() {
            return false;
        }
        disable_dwm_frame(hwnd);

        let scale = (GetDpiForWindow(hwnd).max(96) as f32) / 96.0;
        let win_w_px = ((CARD_W + PAD_X * 2.0) * scale).round() as i32;
        let win_h_px = ((CARD_H + PAD_TOP + PAD_BOT) * scale).round() as i32;
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (dst_x, dst_y) = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let margin = (14.0 * scale).round() as i32;
            let x = (mi.rcWork.right - win_w_px - margin).max(mi.rcWork.left);
            let y = (mi.rcWork.bottom - win_h_px - margin).max(mi.rcWork.top);
            (x, y)
        } else {
            (120, 120)
        };

        let Ok(factory) = D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
        else {
            let _ = DestroyWindow(hwnd);
            return false;
        };
        let Ok(typo) = TypographyContext::shared() else {
            let _ = DestroyWindow(hwnd);
            return false;
        };
        let Ok(surface) = LayeredD2dSurface::new(&factory, win_w_px, win_h_px) else {
            let _ = DestroyWindow(hwnd);
            return false;
        };
        let stroke = icons::create_round_stroke_style(&factory);

        let mut ctx = Box::new(PromptCtx {
            hwnd,
            dark: island_window::current_ui_dark_mode(),
            scale,
            dst_x,
            dst_y,
            win_w_px,
            win_h_px,
            factory,
            typo,
            stroke,
            surface,
            hover: BtnHover::None,
            tracking_mouse: false,
            accepted: false,
            done: false,
        });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx.as_mut() as *mut PromptCtx as isize);

        render_card(&mut ctx);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            dst_x,
            dst_y,
            win_w_px,
            win_h_px,
            SWP_NOACTIVATE,
        );
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);

        let mut quit_code: Option<i32> = None;
        let mut msg = MSG::default();
        while !ctx.done {
            let gm = GetMessageW(&mut msg, None, 0, 0);
            if gm.0 <= 0 {
                if msg.message == WM_QUIT {
                    quit_code = Some(msg.wParam.0 as i32);
                }
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let rt_base: ID2D1RenderTarget = ctx.surface.rt.clone().into();
        d2d_kit::release_render_target_brushes(&rt_base);
        icons::release_factory_cache(&ctx.factory);
        let _ = DestroyWindow(hwnd);
        if let Some(code) = quit_code {
            PostQuitMessage(code);
        }
        ctx.accepted
    }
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
    if show_shortcut_brand_prompt() {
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
