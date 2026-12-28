use crate::platform_win::dwm::{apply_window_material, is_system_dark_mode};
use crate::ui_model::ThemePalette;
use clipisland_core::config::{AppConfig, LayoutMode, ThemeMode};
use clipisland_core::model::PerfSnapshot;
use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush, D2D1_ELLIPSE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos, LoadCursorW,
    LoadIconW, PostMessageW, RegisterClassW, SendMessageW, SetForegroundWindow, SetWindowPos,
    ShowWindow, CS_HREDRAW, CS_VREDRAW, ICON_BIG, ICON_SMALL, IDC_ARROW, SWP_NOACTIVATE,
    SWP_NOZORDER, SW_SHOW, WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_DESTROY, WM_DPICHANGED,
    WM_LBUTTONDOWN, WM_PAINT, WM_SETICON, WM_SIZE, WNDCLASSW, WS_CAPTION, WS_OVERLAPPED,
    WS_SYSMENU,
};

pub const WM_SETTINGS_APPLIED: u32 = WM_APP + 30;
pub const WM_SETTINGS_ACTION_REBUILD_FTS: u32 = WM_APP + 31;
pub const WM_SETTINGS_ACTION_CLEAR_THUMBS: u32 = WM_APP + 32;
pub const WM_SETTINGS_ACTION_EXPORT_CSV: u32 = WM_APP + 33;

/// Logical DIP client dimensions (automatically scaled by Per-Monitor V2 DPI so zero clipping!).
const CLIENT_W_DIP: i32 = 700;
const CLIENT_H_DIP: i32 = 460;
const SIDEBAR_W: f32 = 166.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Trigger,
    Storage,
    Privacy,
    Perf,
}

impl SettingsTab {
    const ALL: [SettingsTab; 4] = [
        SettingsTab::Trigger,
        SettingsTab::Storage,
        SettingsTab::Privacy,
        SettingsTab::Perf,
    ];

    fn label(&self) -> &'static str {
        match self {
            SettingsTab::Trigger => "触发与外观",
            SettingsTab::Storage => "存储与限额",
            SettingsTab::Privacy => "隐私与安全",
            SettingsTab::Perf => "性能诊断",
        }
    }
}

struct SettingsD2d {
    _d2d: ID2D1Factory,
    _dwrite: IDWriteFactory,
    rt: ID2D1HwndRenderTarget,
    font_body: IDWriteTextFormat,
    font_bold: IDWriteTextFormat,
    font_val_right: IDWriteTextFormat,
    font_seg_center: IDWriteTextFormat,
    font_title: IDWriteTextFormat,
    font_small: IDWriteTextFormat,
}

struct SettingsState {
    hwnd: HWND,
    owner_hwnd: HWND,
    tab: SettingsTab,
    config: AppConfig,
    perf: PerfSnapshot,
    d2d: Option<SettingsD2d>,
}

thread_local! {
    static SETTINGS_WIN: RefCell<Option<SettingsState>> = const { RefCell::new(None) };
    static LAST_UPDATED_CONFIG: RefCell<Option<AppConfig>> = const { RefCell::new(None) };
}

pub fn take_updated_config() -> Option<AppConfig> {
    LAST_UPDATED_CONFIG.with(|slot| slot.borrow_mut().take())
}

/// Opens (or brings to front) the native Win32 + Direct2D Settings & Diagnostics window (FR-008).
pub fn open_settings_window(owner_hwnd: HWND, config: AppConfig, perf: PerfSnapshot) {
    let existing = SETTINGS_WIN.with(|slot| slot.borrow().as_ref().map(|s| s.hwnd));
    if let Some(hwnd) = existing {
        SETTINGS_WIN.with(|slot| {
            if let Some(ref mut st) = *slot.borrow_mut() {
                st.config = config;
                st.perf = perf;
            }
        });
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
        }
        return;
    }

    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else {
            return;
        };
        let app_icon = LoadIconW(hinst, PCWSTR(1 as *const u16)).unwrap_or_default();
        let class_name = w!("ClipIslandSettingsClass");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(settings_wnd_proc),
            hInstance: hinst.into(),
            hIcon: app_icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
        let ex_style = WINDOW_EX_STYLE::default();

        // Create hidden first so we can query exact Per-Monitor V2 DPI and size client rect cleanly!
        let Ok(hwnd) = CreateWindowExW(
            ex_style,
            class_name,
            w!("ClipIsland 设置与性能诊断"),
            style,
            100,
            100,
            CLIENT_W_DIP,
            CLIENT_H_DIP,
            owner_hwnd,
            None,
            hinst,
            None,
        ) else {
            return;
        };

        if !app_icon.is_invalid() {
            let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(app_icon.0 as isize));
            let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(app_icon.0 as isize));
        }

        // Compute exact physical outer window rect for CLIENT_W_DIP x CLIENT_H_DIP at monitor DPI
        let dpi = {
            let d = GetDpiForWindow(hwnd);
            if d == 0 { 96 } else { d }
        };
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: (CLIENT_W_DIP as f32 * dpi as f32 / 96.0).round() as i32,
            bottom: (CLIENT_H_DIP as f32 * dpi as f32 / 96.0).round() as i32,
        };
        let _ = AdjustWindowRectExForDpi(&mut rc, style, false, ex_style, dpi);
        let win_w = rc.right - rc.left;
        let win_h = rc.bottom - rc.top;

        // Center cleanly on the active monitor's work area
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut minfo = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (wx, wy) = if GetMonitorInfoW(hmon, &mut minfo).as_bool() {
            let wa = minfo.rcWork;
            (
                wa.left + ((wa.right - wa.left) - win_w) / 2,
                wa.top + ((wa.bottom - wa.top) - win_h) / 2,
            )
        } else {
            (220, 140)
        };
        let _ = SetWindowPos(hwnd, HWND::default(), wx, wy, win_w, win_h, SWP_NOZORDER | SWP_NOACTIVATE);

        let dark = resolve_dark(&config);
        apply_window_material(hwnd, dark, false);
        let d2d = init_settings_d2d(hwnd).ok();

        SETTINGS_WIN.with(|slot| {
            *slot.borrow_mut() = Some(SettingsState {
                hwnd,
                owner_hwnd,
                tab: SettingsTab::Trigger,
                config,
                perf,
                d2d,
            });
        });

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(hwnd, None, false);
    }
}

pub fn close_settings_window() {
    let existing = SETTINGS_WIN.with(|slot| slot.borrow().as_ref().map(|s| s.hwnd));
    if let Some(hwnd) = existing {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

fn resolve_dark(cfg: &AppConfig) -> bool {
    match cfg.appearance.theme {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => is_system_dark_mode(),
    }
}

fn init_settings_d2d(hwnd: HWND) -> windows::core::Result<SettingsD2d> {
    unsafe {
        let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let w = (rc.right - rc.left).max(1) as u32;
        let h = (rc.bottom - rc.top).max(1) as u32;

        let rt = d2d.CreateHwndRenderTarget(
            &D2D1_RENDER_TARGET_PROPERTIES::default(),
            &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U { width: w, height: h },
                ..Default::default()
            },
        )?;
        let dpi = GetDpiForWindow(hwnd);
        if dpi > 0 {
            rt.SetDpi(dpi as f32, dpi as f32);
        }

        let font_body = dwrite.CreateTextFormat(
            w!("Segoe UI Variable"),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            13.0,
            w!("zh-CN"),
        )?;
        let _ = font_body.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);

        let font_bold = dwrite.CreateTextFormat(
            w!("Segoe UI Variable"),
            None,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            13.0,
            w!("zh-CN"),
        )?;
        let _ = font_bold.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = font_bold.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);

        let font_val_right = dwrite.CreateTextFormat(
            w!("Segoe UI Variable"),
            None,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            12.5,
            w!("zh-CN"),
        )?;
        let _ = font_val_right.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = font_val_right.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);

        let font_seg_center = dwrite.CreateTextFormat(
            w!("Segoe UI Variable"),
            None,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            12.0,
            w!("zh-CN"),
        )?;
        let _ = font_seg_center.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = font_seg_center.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = font_seg_center.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

        let font_title = dwrite.CreateTextFormat(
            w!("Segoe UI Variable"),
            None,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            16.0,
            w!("zh-CN"),
        )?;

        let font_small = dwrite.CreateTextFormat(
            w!("Segoe UI Variable"),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            12.0,
            w!("zh-CN"),
        )?;
        let _ = font_small.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);

        Ok(SettingsD2d {
            _d2d: d2d,
            _dwrite: dwrite,
            rt,
            font_body,
            font_bold,
            font_val_right,
            font_seg_center,
            font_title,
            font_small,
        })
    }
}

fn push_config_update(st: &SettingsState) {
    LAST_UPDATED_CONFIG.with(|slot| *slot.borrow_mut() = Some(st.config.clone()));
    unsafe {
        let _ = PostMessageW(st.owner_hwnd, WM_SETTINGS_APPLIED, WPARAM(0), LPARAM(0));
    }
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_SIZE => {
            let w = (lparam.0 & 0xFFFF) as u32;
            let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
            if w > 0 && h > 0 {
                SETTINGS_WIN.with(|slot| {
                    if let Some(ref st) = *slot.borrow() {
                        if let Some(ref d2d) = st.d2d {
                            let _ = d2d.rt.Resize(&D2D_SIZE_U { width: w, height: h });
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as u32;
            let suggested = lparam.0 as *const RECT;
            if !suggested.is_null() {
                let r = *suggested;
                let _ = SetWindowPos(
                    hwnd,
                    HWND::default(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            SETTINGS_WIN.with(|slot| {
                if let Some(ref st) = *slot.borrow() {
                    if let Some(ref d2d) = st.d2d {
                        if new_dpi > 0 {
                            d2d.rt.SetDpi(new_dpi as f32, new_dpi as f32);
                        }
                        let mut rc = RECT::default();
                        let _ = GetClientRect(hwnd, &mut rc);
                        let _ = d2d.rt.Resize(&D2D_SIZE_U {
                            width: (rc.right - rc.left).max(1) as u32,
                            height: (rc.bottom - rc.top).max(1) as u32,
                        });
                    }
                }
            });
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let dpi = GetDpiForWindow(hwnd);
            let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
            let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;

            SETTINGS_WIN.with(|slot| {
                if let Some(ref mut st) = *slot.borrow_mut() {
                    // Sidebar tab click
                    if x < SIDEBAR_W {
                        let idx = ((y - 46.0) / 36.0).floor() as isize;
                        if idx >= 0 && (idx as usize) < SettingsTab::ALL.len() {
                            st.tab = SettingsTab::ALL[idx as usize];
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return;
                    }

                    let client_w = st
                        .d2d
                        .as_ref()
                        .map(|d| d.rt.GetSize().width)
                        .unwrap_or(CLIENT_W_DIP as f32);
                    let cr = client_w - 28.0;

                    // Content rows start at y = 62, each row height = 56px
                    let row = ((y - 62.0) / 56.0).floor() as isize;
                    let mut changed = false;

                    match st.tab {
                        SettingsTab::Trigger => match row {
                            0 => {
                                // Segmented control [竖版列表 | 横版卡片] at [cr - 168 .. cr]
                                let seg_left = cr - 168.0;
                                let seg_mid = cr - 84.0;
                                st.config.appearance.layout_mode = if x >= seg_left && x < seg_mid {
                                    LayoutMode::Vertical
                                } else if x >= seg_mid && x <= cr {
                                    LayoutMode::Horizontal
                                } else {
                                    match st.config.appearance.layout_mode {
                                        LayoutMode::Vertical => LayoutMode::Horizontal,
                                        LayoutMode::Horizontal => LayoutMode::Vertical,
                                    }
                                };
                                changed = true;
                            }
                            1 => {
                                st.config.trigger.enabled = !st.config.trigger.enabled;
                                changed = true;
                            }
                            2 => {
                                st.config.trigger.dwell_ms = match st.config.trigger.dwell_ms {
                                    0..=99 => 160,
                                    100..=219 => 280,
                                    220..=399 => 400,
                                    _ => 80,
                                };
                                changed = true;
                            }
                            3 => {
                                st.config.appearance.theme = match st.config.appearance.theme {
                                    ThemeMode::System => ThemeMode::Dark,
                                    ThemeMode::Dark => ThemeMode::Light,
                                    ThemeMode::Light => ThemeMode::System,
                                };
                                apply_window_material(hwnd, resolve_dark(&st.config), false);
                                changed = true;
                            }
                            4 => {
                                st.config.performance.low_power = !st.config.performance.low_power;
                                changed = true;
                            }
                            5 => {
                                st.config.autostart = !st.config.autostart;
                                changed = true;
                            }
                            _ => {}
                        },
                        SettingsTab::Storage => match row {
                            0 => {
                                st.config.history.total_limit = match st.config.history.total_limit {
                                    0..=99 => 100,
                                    100..=199 => 200,
                                    200..=499 => 500,
                                    500..=999 => 1000,
                                    _ => 50,
                                };
                                changed = true;
                            }
                            1 => {
                                st.config.history.save_rich_text = !st.config.history.save_rich_text;
                                changed = true;
                            }
                            2 => {
                                let _ = PostMessageW(
                                    st.owner_hwnd,
                                    WM_SETTINGS_ACTION_EXPORT_CSV,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                            3 => {
                                let _ = PostMessageW(
                                    st.owner_hwnd,
                                    WM_SETTINGS_ACTION_REBUILD_FTS,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                            _ => {}
                        },
                        SettingsTab::Privacy => match row {
                            0 => {
                                st.config.privacy.mask_by_default = !st.config.privacy.mask_by_default;
                                changed = true;
                            }
                            1 => {
                                st.config.privacy.encrypt_db = !st.config.privacy.encrypt_db;
                                changed = true;
                            }
                            2 => {
                                st.config.privacy.secure_delete_temp =
                                    !st.config.privacy.secure_delete_temp;
                                changed = true;
                            }
                            _ => {}
                        },
                        SettingsTab::Perf => {
                            if row == 4 {
                                let _ = PostMessageW(
                                    st.owner_hwnd,
                                    WM_SETTINGS_ACTION_CLEAR_THUMBS,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        }
                    }

                    if changed {
                        push_config_update(st);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            SETTINGS_WIN.with(|slot| {
                if let Some(ref st) = *slot.borrow() {
                    paint_settings(st);
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            SETTINGS_WIN.with(|slot| *slot.borrow_mut() = None);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn c(rgba: [f32; 4]) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: rgba[0],
        g: rgba[1],
        b: rgba[2],
        a: rgba[3],
    }
}

unsafe fn mk_brush(rt: &ID2D1HwndRenderTarget, rgba: [f32; 4]) -> Option<ID2D1SolidColorBrush> {
    rt.CreateSolidColorBrush(&c(rgba), None).ok()
}

fn paint_settings(st: &SettingsState) {
    let Some(ref d2d) = st.d2d else {
        return;
    };
    let pal = if resolve_dark(&st.config) {
        ThemePalette::DARK
    } else {
        ThemePalette::LIGHT
    };
    let rt = &d2d.rt;

    unsafe {
        let rt_size = rt.GetSize();
        let win_w = rt_size.width.max(CLIENT_W_DIP as f32 * 0.7);
        let win_h = rt_size.height.max(CLIENT_H_DIP as f32 * 0.7);

        rt.BeginDraw();
        rt.Clear(Some(&c(pal.island_bg)));

        let Some(b_ink1) = mk_brush(rt, pal.ink_primary) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_ink2) = mk_brush(rt, pal.ink_secondary) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_ink3) = mk_brush(rt, pal.ink_muted) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_hair) = mk_brush(rt, pal.hairline) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_sel) = mk_brush(rt, pal.row_selected) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_accent) = mk_brush(rt, pal.accent) else {
            let _ = rt.EndDraw(None, None);
            return;
        };
        let Some(b_white) = mk_brush(rt, [1.0, 1.0, 1.0, 1.0]) else {
            let _ = rt.EndDraw(None, None);
            return;
        };

        // Sidebar divider
        rt.DrawLine(
            D2D_POINT_2F { x: SIDEBAR_W, y: 0.0 },
            D2D_POINT_2F { x: SIDEBAR_W, y: win_h },
            &b_hair,
            1.0,
            None,
        );

        draw_str(
            rt,
            &d2d.font_small,
            "ClipIsland 设置",
            D2D_RECT_F { left: 18.0, top: 18.0, right: SIDEBAR_W - 10.0, bottom: 38.0 },
            &b_ink3,
        );

        for (i, tab) in SettingsTab::ALL.iter().enumerate() {
            let ty = 46.0 + i as f32 * 36.0;
            if *tab == st.tab {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 10.0,
                        top: ty,
                        right: SIDEBAR_W - 10.0,
                        bottom: ty + 30.0,
                    },
                    radiusX: 8.0,
                    radiusY: 8.0,
                };
                rt.FillRoundedRectangle(&rr, &b_sel);
            }
            draw_str(
                rt,
                if *tab == st.tab { &d2d.font_bold } else { &d2d.font_body },
                tab.label(),
                D2D_RECT_F {
                    left: 20.0,
                    top: ty + 6.0,
                    right: SIDEBAR_W - 14.0,
                    bottom: ty + 28.0,
                },
                if *tab == st.tab { &b_ink1 } else { &b_ink2 },
            );
        }

        // Section Header
        let cx = SIDEBAR_W + 24.0;
        let cr = win_w - 28.0;
        draw_str(
            rt,
            &d2d.font_title,
            st.tab.label(),
            D2D_RECT_F { left: cx, top: 18.0, right: cr, bottom: 46.0 },
            &b_ink1,
        );
        rt.DrawLine(
            D2D_POINT_2F { x: cx, y: 50.0 },
            D2D_POINT_2F { x: cr, y: 50.0 },
            &b_hair,
            1.0,
            None,
        );

        match st.tab {
            SettingsTab::Trigger => {
                draw_segment_row(
                    rt, d2d, cx, cr, 62.0,
                    "窗口排版方向",
                    "选择灵动岛展开形态：竖版紧凑列表或横版宽屏卡片",
                    "竖版列表",
                    "横版卡片",
                    st.config.appearance.layout_mode == LayoutMode::Horizontal,
                    &b_ink1, &b_ink2, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 118.0,
                    "顶部边缘热区触发",
                    "鼠标停留在屏幕顶缘或快速上甩时展开灵动岛",
                    st.config.trigger.enabled,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                let dwell_val = format!("{} ms", st.config.trigger.dwell_ms);
                draw_value_row(
                    rt, d2d, cx, cr, 174.0,
                    "热区停留时长",
                    "防误触等待时长（点击循环切换 80 / 160 / 280 / 400 ms）",
                    &dwell_val,
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
                let theme_str = match st.config.appearance.theme {
                    ThemeMode::System => "跟随系统",
                    ThemeMode::Dark => "黑曜石深色",
                    ThemeMode::Light => "浅色",
                };
                draw_value_row(
                    rt, d2d, cx, cr, 230.0,
                    "界面主题",
                    "支持黑曜石深色、浅色与跟随 Windows 系统（点击切换）",
                    theme_str,
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 286.0,
                    "低功耗模式",
                    "关闭柔和阴影与过渡动画，进一步降低资源占用",
                    st.config.performance.low_power,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 342.0,
                    "开机自动启动",
                    "注册到当前用户 Run 项（默认关闭）",
                    st.config.autostart,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
            }
            SettingsTab::Storage => {
                let lim = format!("{} 条", st.config.history.total_limit);
                draw_value_row(
                    rt, d2d, cx, cr, 62.0,
                    "总历史条数上限",
                    "超出时自动淘汰未固定、未收藏且最旧的条目（点击切换）",
                    &lim,
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 118.0,
                    "保存富文本格式 (HTML/RTF)",
                    "保留 Word、网页复制样式，粘贴时自动还原",
                    st.config.history.save_rich_text,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 174.0,
                    "导出历史为 CSV",
                    "导出至本地 exports/ 目录（含 UTF-8 BOM）",
                    "立即导出",
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 230.0,
                    "重建 FTS5 中文搜索索引",
                    "遇到检索异常时可重新构建全量 bigram 索引",
                    "立即重建",
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
            }
            SettingsTab::Privacy => {
                draw_switch_row(
                    rt, d2d, cx, cr, 62.0,
                    "敏感条目默认脱敏",
                    "识别凭证或密钥后列表隐藏明文，预览需手动确认",
                    st.config.privacy.mask_by_default,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 118.0,
                    "本地文件 AES-256-GCM 加密",
                    "密钥由 Windows DPAPI 保护，切换时自动迁移存量文件",
                    st.config.privacy.encrypt_db,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                draw_switch_row(
                    rt, d2d, cx, cr, 174.0,
                    "删除时安全覆写本地文件",
                    "删除敏感或临时外置文件前以零字节覆写",
                    st.config.privacy.secure_delete_temp,
                    &b_ink1, &b_ink3, &b_hair, &b_sel, &b_accent, &b_white,
                );
                let excluded = st.config.privacy.excluded_processes.join(", ");
                draw_value_row(
                    rt, d2d, cx, cr, 230.0,
                    "默认排除的敏感进程",
                    &excluded,
                    "生效中",
                    &b_ink1, &b_ink3, &b_hair, &b_ink2,
                );
            }
            SettingsTab::Perf => {
                let mem_mb = st.perf.working_set_bytes as f64 / (1024.0 * 1024.0);
                let db_kb = st.perf.db_size_bytes as f64 / 1024.0;
                let blob_mb = st.perf.blob_size_bytes as f64 / (1024.0 * 1024.0);
                let thumb_kb = st.perf.thumb_cache_bytes as f64 / 1024.0;

                draw_value_row(
                    rt, d2d, cx, cr, 62.0,
                    "当前工作集内存",
                    "PRD 目标：空闲 ≤ 60 MB，理想 ≤ 35 MB",
                    &format!("{mem_mb:.1} MB"),
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 118.0,
                    "句柄数 / 历史条目数",
                    "事件驱动零轮询，无 Electron / WebView2 进程",
                    &format!("{} 句柄 · {} 条", st.perf.handle_count, st.perf.item_count),
                    &b_ink1, &b_ink3, &b_hair, &b_ink1,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 174.0,
                    "触发首帧 / 最近搜索耗时",
                    "PRD 目标：触发 ≤ 120 ms，搜索 ≤ 300 ms",
                    &format!("{} ms / {} ms", st.perf.last_trigger_ms, st.perf.last_search_ms),
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 230.0,
                    "数据库 / 外置 Blob / 缩略图缓存",
                    "SQLite WAL + Blobs 外置存储",
                    &format!("{db_kb:.0} KB / {blob_mb:.1} MB / {thumb_kb:.0} KB"),
                    &b_ink1, &b_ink3, &b_hair, &b_ink1,
                );
                draw_value_row(
                    rt, d2d, cx, cr, 286.0,
                    "清空磁盘缩略图缓存",
                    "不影响原图，下次查看图片时按需重新生成",
                    "立即清理",
                    &b_ink1, &b_ink3, &b_hair, &b_accent,
                );
            }
        }

        let _ = rt.EndDraw(None, None);
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_segment_row(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    x: f32,
    r: f32,
    y: f32,
    title: &str,
    desc: &str,
    left_label: &str,
    right_label: &str,
    right_selected: bool,
    b_ink1: &ID2D1SolidColorBrush,
    b_ink2: &ID2D1SolidColorBrush,
    b_ink3: &ID2D1SolidColorBrush,
    b_hair: &ID2D1SolidColorBrush,
    b_track: &ID2D1SolidColorBrush,
    b_accent: &ID2D1SolidColorBrush,
    b_white: &ID2D1SolidColorBrush,
) {
    draw_str(rt, &d2d.font_bold, title, D2D_RECT_F { left: x, top: y + 6.0, right: r - 180.0, bottom: y + 26.0 }, b_ink1);
    draw_str(rt, &d2d.font_small, desc, D2D_RECT_F { left: x, top: y + 28.0, right: r - 180.0, bottom: y + 48.0 }, b_ink3);

    let seg_l = r - 168.0;
    let seg_t = y + 12.0;
    let seg_h = 30.0;
    let track = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: seg_l, top: seg_t, right: r, bottom: seg_t + seg_h },
        radiusX: 8.0,
        radiusY: 8.0,
    };
    rt.FillRoundedRectangle(&track, b_track);

    let active_rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: if right_selected { seg_l + 84.0 } else { seg_l + 2.0 },
            top: seg_t + 2.0,
            right: if right_selected { r - 2.0 } else { seg_l + 84.0 },
            bottom: seg_t + seg_h - 2.0,
        },
        radiusX: 6.5,
        radiusY: 6.5,
    };
    rt.FillRoundedRectangle(&active_rr, b_accent);

    draw_str(
        rt,
        &d2d.font_seg_center,
        left_label,
        D2D_RECT_F { left: seg_l + 2.0, top: seg_t, right: seg_l + 84.0, bottom: seg_t + seg_h },
        if !right_selected { b_white } else { b_ink2 },
    );
    draw_str(
        rt,
        &d2d.font_seg_center,
        right_label,
        D2D_RECT_F { left: seg_l + 84.0, top: seg_t, right: r - 2.0, bottom: seg_t + seg_h },
        if right_selected { b_white } else { b_ink2 },
    );

    rt.DrawLine(
        D2D_POINT_2F { x, y: y + 55.0 },
        D2D_POINT_2F { x: r, y: y + 55.0 },
        b_hair,
        1.0,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_switch_row(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    x: f32,
    r: f32,
    y: f32,
    title: &str,
    desc: &str,
    checked: bool,
    b_ink1: &ID2D1SolidColorBrush,
    b_ink3: &ID2D1SolidColorBrush,
    b_hair: &ID2D1SolidColorBrush,
    b_off: &ID2D1SolidColorBrush,
    b_on: &ID2D1SolidColorBrush,
    b_knob: &ID2D1SolidColorBrush,
) {
    draw_str(rt, &d2d.font_bold, title, D2D_RECT_F { left: x, top: y + 6.0, right: r - 56.0, bottom: y + 26.0 }, b_ink1);
    draw_str(rt, &d2d.font_small, desc, D2D_RECT_F { left: x, top: y + 28.0, right: r - 56.0, bottom: y + 48.0 }, b_ink3);

    let sx = r - 40.0;
    let sy = y + 16.0;
    let track = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: sx, top: sy, right: sx + 38.0, bottom: sy + 22.0 },
        radiusX: 11.0,
        radiusY: 11.0,
    };
    rt.FillRoundedRectangle(&track, if checked { b_on } else { b_off });
    let knob_x = if checked { sx + 27.0 } else { sx + 11.0 };
    rt.FillEllipse(
        &D2D1_ELLIPSE {
            point: D2D_POINT_2F { x: knob_x, y: sy + 11.0 },
            radiusX: 7.5,
            radiusY: 7.5,
        },
        b_knob,
    );

    rt.DrawLine(
        D2D_POINT_2F { x, y: y + 55.0 },
        D2D_POINT_2F { x: r, y: y + 55.0 },
        b_hair,
        1.0,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_value_row(
    rt: &ID2D1HwndRenderTarget,
    d2d: &SettingsD2d,
    x: f32,
    r: f32,
    y: f32,
    title: &str,
    desc: &str,
    value: &str,
    b_ink1: &ID2D1SolidColorBrush,
    b_ink3: &ID2D1SolidColorBrush,
    b_hair: &ID2D1SolidColorBrush,
    b_val: &ID2D1SolidColorBrush,
) {
    draw_str(rt, &d2d.font_bold, title, D2D_RECT_F { left: x, top: y + 6.0, right: r - 170.0, bottom: y + 26.0 }, b_ink1);
    draw_str(rt, &d2d.font_small, desc, D2D_RECT_F { left: x, top: y + 28.0, right: r - 170.0, bottom: y + 48.0 }, b_ink3);
    draw_str(rt, &d2d.font_val_right, value, D2D_RECT_F { left: r - 172.0, top: y + 17.0, right: r, bottom: y + 39.0 }, b_val);
    rt.DrawLine(
        D2D_POINT_2F { x, y: y + 55.0 },
        D2D_POINT_2F { x: r, y: y + 55.0 },
        b_hair,
        1.0,
        None,
    );
}

unsafe fn draw_str(
    rt: &ID2D1HwndRenderTarget,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: D2D_RECT_F,
    brush: &ID2D1SolidColorBrush,
) {
    let w: Vec<u16> = OsStr::new(text).encode_wide().collect();
    rt.DrawText(
        &w,
        fmt,
        &rect,
        brush,
        windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
        windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
    );
}
