//! Native Win32 "edit desktop tab" dialog (standard controls, colour picker via comdlg32).
//!
//! Opened by the settings window (`owner` = settings HWND). When the user saves, the edited
//! [`DesktopWidgetConfig`] is placed in a thread-local result and `WM_WIDGET_EDITOR_DONE` is
//! posted to the owner, which applies it to `AppConfig` and pushes the change to the engine.

use clipisland_core::widgets::{
    normalize_hex_color, parse_hex_color, DesktopWidgetConfig, WidgetLayer,
};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateFontW, DeleteObject, GetSysColorBrush, COLOR_BTNFACE, HFONT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::EM_SETLIMITTEXT;
use windows::Win32::UI::Controls::Dialogs::{ChooseColorW, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetDlgItem, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, PostMessageW, RegisterClassW, SendMessageW,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowTextW, ShowWindow, BM_GETCHECK, BM_SETCHECK,
    BN_CLICKED, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL, GWLP_USERDATA, HMENU,
    SW_SHOW, WM_APP,
    WM_CLOSE, WM_COMMAND, WM_CTLCOLORSTATIC, WM_NCDESTROY, WM_SETFONT, WNDCLASSW, WS_CAPTION,
    WS_CHILD, WS_EX_CLIENTEDGE, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
    WINDOW_EX_STYLE, WINDOW_STYLE,
};

/// Kept clear of the settings window's own `WM_APP + 30..=36` action messages.
pub const WM_WIDGET_EDITOR_DONE: u32 = WM_APP + 40;

const EDITOR_CLASS: PCWSTR = w!("ClipIslandWidgetEditorClass");

const ID_TITLE: i32 = 101;
const ID_BODY: i32 = 102;
const ID_BG: i32 = 111;
const ID_TITLE_COLOR: i32 = 112;
const ID_TEXT_COLOR: i32 = 113;
const ID_ACCENT: i32 = 114;
const ID_PICK_BG: i32 = 121;
const ID_PICK_TITLE: i32 = 122;
const ID_PICK_TEXT: i32 = 123;
const ID_PICK_ACCENT: i32 = 124;
const ID_WIDTH: i32 = 131;
const ID_HEIGHT: i32 = 132;
const ID_RADIUS: i32 = 133;
const ID_OPACITY: i32 = 134;
const ID_TITLE_SIZE: i32 = 135;
const ID_BODY_SIZE: i32 = 136;
const ID_LAYER: i32 = 141;
const ID_THROUGH: i32 = 151;
const ID_SAVE: i32 = 161;
const ID_CANCEL: i32 = 162;

const CLIENT_W_DIP: f32 = 540.0;
const CLIENT_H_DIP: f32 = 568.0;

struct EditorState {
    index: Option<usize>,
    notify: HWND,
    font: HFONT,
    base_cfg: DesktopWidgetConfig,
}

thread_local! {
    static EDITOR_HWND: RefCell<Option<HWND>> = const { RefCell::new(None) };
    static EDITOR_RESULT: RefCell<Option<(Option<usize>, DesktopWidgetConfig)>> = const { RefCell::new(None) };
}

/// Takes the result saved by the most recent editor confirmation.
pub fn take_result() -> Option<(Option<usize>, DesktopWidgetConfig)> {
    EDITOR_RESULT.with(|slot| slot.borrow_mut().take())
}

/// Opens the editor dialog for a new widget (`index == None`) or an existing one.
pub fn open_editor(owner: HWND, index: Option<usize>, base_cfg: DesktopWidgetConfig) {
    let existing = EDITOR_HWND.with(|slot| slot.borrow().unwrap_or_default());
    if !existing.is_invalid() {
        unsafe {
            let _ = SetForegroundWindow(existing);
            let _ = ShowWindow(existing, SW_SHOW);
        }
        return;
    }
    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else {
            return;
        };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(editor_wnd_proc),
            hInstance: hinst.into(),
            hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
            hCursor: windows::Win32::UI::WindowsAndMessaging::LoadCursorW(
                None,
                windows::Win32::UI::WindowsAndMessaging::IDC_ARROW,
            )
            .unwrap_or_default(),
            lpszClassName: EDITOR_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let dpi = {
            let d = if owner.is_invalid() { 0 } else { GetDpiForWindow(owner) };
            if d == 0 { 96 } else { d }
        };
        let scale = dpi as f32 / 96.0;
        let px = |v: f32| (v * scale).round() as i32;

        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: px(CLIENT_W_DIP),
            bottom: px(CLIENT_H_DIP),
        };
        let _ = AdjustWindowRectExForDpi(&mut rc, style, false, WINDOW_EX_STYLE(0), dpi);
        let win_w = rc.right - rc.left;
        let win_h = rc.bottom - rc.top;

        let mut wx = 240;
        let mut wy = 160;
        if !owner.is_invalid() {
            let mut orc = RECT::default();
            if GetWindowRect(owner, &mut orc).is_ok() {
                wx = orc.left + ((orc.right - orc.left) - win_w) / 2;
                wy = orc.top + ((orc.bottom - orc.top) - win_h) / 2;
            }
        }
        let caption = if index.is_some() { "编辑桌面页签" } else { "新建文本页签" };
        let cap_wide: Vec<u16> = OsStr::new(caption).encode_wide().chain(Some(0)).collect();
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            EDITOR_CLASS,
            PCWSTR(cap_wide.as_ptr()),
            style,
            wx,
            wy,
            win_w,
            win_h,
            owner,
            None,
            hinst,
            None,
        ) else {
            return;
        };

        let font = CreateFontW(
            -px(13.5),
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            1, // DEFAULT_CHARSET
            0,
            0,
            5, // CLEARTYPE_QUALITY
            0,
            w!("Microsoft YaHei UI"),
        );
        let state = Box::new(EditorState {
            index,
            notify: owner,
            font,
            base_cfg,
        });
        let state_ptr = Box::into_raw(state);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
        EDITOR_HWND.with(|slot| *slot.borrow_mut() = Some(hwnd));

        let cfg = &(*state_ptr).base_cfg;
        let label = |text: &str, x: f32, y: f32, w: f32, h: f32| {
            add_control(
                hwnd,
                w!("STATIC"),
                text,
                WS_CHILD.0 | WS_VISIBLE.0,
                WINDOW_EX_STYLE(0),
                x,
                y,
                w,
                h,
                0,
                scale,
                font,
            );
        };
        unsafe fn add_edit(
            parent: HWND,
            text: &str,
            x: f32,
            y: f32,
            w: f32,
            h: f32,
            id: i32,
            style_extra: i32,
            limit: usize,
            scale: f32,
            font: HFONT,
        ) -> HWND {
            let wide: Vec<u16> = OsStr::new(text).encode_wide().chain(Some(0)).collect();
            let style = WS_CHILD.0
                | WS_VISIBLE.0
                | WS_TABSTOP.0
                | (windows::Win32::UI::WindowsAndMessaging::ES_AUTOHSCROLL as u32)
                | (style_extra as u32);
            let Ok(hwnd) = CreateWindowExW(
                WS_EX_CLIENTEDGE,
                w!("EDIT"),
                PCWSTR(wide.as_ptr()),
                WINDOW_STYLE(style),
                (x * scale).round() as i32,
                (y * scale).round() as i32,
                (w * scale).round() as i32,
                (h * scale).round() as i32,
                parent,
                HMENU(id as isize as *mut core::ffi::c_void),
                GetModuleHandleW(None).unwrap_or_default(),
                None,
            ) else {
                return HWND::default();
            };
            let _ = SendMessageW(hwnd, WM_SETFONT, WPARAM(font.0 as isize as usize), LPARAM(1));
            let _ = SendMessageW(hwnd, EM_SETLIMITTEXT, WPARAM(limit), LPARAM(0));
            hwnd
        }

        // Title + body
        label("标题（可选）", 24.0, 18.0, 100.0, 22.0);
        add_edit(hwnd, &cfg.title, 132.0, 14.0, 384.0, 26.0, ID_TITLE, 0, 80, scale, font);
        label("正文（支持多行）", 24.0, 54.0, 104.0, 22.0);
        add_edit(
            hwnd,
            &cfg.body,
            132.0,
            50.0,
            384.0,
            108.0,
            ID_BODY,
            windows::Win32::UI::WindowsAndMessaging::ES_MULTILINE
                | windows::Win32::UI::WindowsAndMessaging::ES_AUTOVSCROLL
                | windows::Win32::UI::WindowsAndMessaging::ES_WANTRETURN
                | (WS_VSCROLL.0 as i32),
            4000,
            scale,
            font,
        );

        label("颜色（#RRGGBB，或点击「选择…」取色）", 24.0, 172.0, 430.0, 22.0);
        let color_rows: [(&str, i32, i32, &str); 4] = [
            ("背景颜色", ID_BG, ID_PICK_BG, &cfg.bg_color),
            ("标题颜色", ID_TITLE_COLOR, ID_PICK_TITLE, &cfg.title_color),
            ("正文颜色", ID_TEXT_COLOR, ID_PICK_TEXT, &cfg.text_color),
            ("强调色", ID_ACCENT, ID_PICK_ACCENT, &cfg.accent_color),
        ];
        let mut y = 198.0f32;
        for (name, id, pick_id, value) in color_rows {
            label(name, 24.0, y + 4.0, 100.0, 22.0);
            add_edit(hwnd, value, 132.0, y, 110.0, 26.0, id, 0, 16, scale, font);
            add_button(hwnd, "选择…", 252.0, y, 72.0, 26.0, pick_id, scale, font);
            y += 32.0;
        }

        label("尺寸与字号", 24.0, 332.0, 300.0, 22.0);
        label("宽度", 24.0, 358.0, 48.0, 22.0);
        add_edit(hwnd, &cfg.width.to_string(), 76.0, 354.0, 68.0, 26.0, ID_WIDTH, 0, 8, scale, font);
        label("高度", 164.0, 358.0, 48.0, 22.0);
        add_edit(hwnd, &cfg.height.to_string(), 216.0, 354.0, 68.0, 26.0, ID_HEIGHT, 0, 8, scale, font);
        label("圆角", 304.0, 358.0, 48.0, 22.0);
        add_edit(hwnd, &cfg.corner_radius.to_string(), 356.0, 354.0, 68.0, 26.0, ID_RADIUS, 0, 8, scale, font);
        label("（宽度 120–1600，高度 60–1200，圆角 ≤ 短边一半）", 436.0, 358.0, 160.0, 42.0);

        label("不透明度 %", 24.0, 394.0, 76.0, 22.0);
        add_edit(hwnd, &format!("{:.0}", cfg.opacity * 100.0), 100.0, 390.0, 56.0, 26.0, ID_OPACITY, 0, 8, scale, font);
        label("标题字号", 172.0, 394.0, 64.0, 22.0);
        add_edit(hwnd, &fmt_num(cfg.title_size), 240.0, 390.0, 56.0, 26.0, ID_TITLE_SIZE, 0, 8, scale, font);
        label("正文字号", 310.0, 394.0, 64.0, 22.0);
        add_edit(hwnd, &fmt_num(cfg.body_size), 378.0, 390.0, 56.0, 26.0, ID_BODY_SIZE, 0, 8, scale, font);

        label("显示层级", 24.0, 434.0, 100.0, 22.0);
        let combo = {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("COMBOBOX"),
                w!(""),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | (windows::Win32::UI::WindowsAndMessaging::CBS_DROPDOWNLIST as u32)),
                px(132.0),
                px(430.0),
                px(240.0),
                px(160.0),
                hwnd,
                HMENU(ID_LAYER as isize as *mut core::ffi::c_void),
                GetModuleHandleW(None).unwrap_or_default(),
                None,
            )
            .unwrap_or_default()
        };
        if !combo.is_invalid() {
            let _ = SendMessageW(combo, WM_SETFONT, WPARAM(font.0 as isize as usize), LPARAM(1));
            for item in ["置顶显示（浮于所有窗口之上）", "桌面层（被普通窗口遮挡）"] {
                let wide: Vec<u16> = OsStr::new(item).encode_wide().chain(Some(0)).collect();
                let _ = SendMessageW(combo, CB_ADDSTRING, WPARAM(0), LPARAM(wide.as_ptr() as isize));
            }
            let _ = SendMessageW(
                combo,
                CB_SETCURSEL,
                WPARAM(if cfg.layer == WidgetLayer::Desktop { 1 } else { 0 }),
                LPARAM(0),
            );
        }

        let check = {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("BUTTON"),
                w!("鼠标穿透（开启后不响应鼠标，可点击其下方内容）"),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | (windows::Win32::UI::WindowsAndMessaging::BS_AUTOCHECKBOX as u32)),
                px(132.0),
                px(468.0),
                px(384.0),
                px(24.0),
                hwnd,
                HMENU(ID_THROUGH as isize as *mut core::ffi::c_void),
                GetModuleHandleW(None).unwrap_or_default(),
                None,
            )
            .unwrap_or_default()
        };
        if !check.is_invalid() {
            let _ = SendMessageW(check, WM_SETFONT, WPARAM(font.0 as isize as usize), LPARAM(1));
            let _ = SendMessageW(check, BM_SETCHECK, WPARAM(if cfg.click_through { 1 } else { 0 }), LPARAM(0));
        }

        add_button(hwnd, "取消", 336.0, 516.0, 84.0, 30.0, ID_CANCEL, scale, font);
        add_button(hwnd, "保存", 432.0, 516.0, 84.0, 30.0, ID_SAVE, scale, font);

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        if let Ok(first) = GetDlgItem(hwnd, ID_TITLE) {
            let _ = SetFocus(first);
        }
    }
}

fn fmt_num(v: f32) -> String {
    if (v - v.round()).abs() < 0.05 {
        format!("{:.0}", v)
    } else {
        format!("{:.1}", v)
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn add_control(
    parent: HWND,
    class: PCWSTR,
    text: &str,
    style: u32,
    ex: WINDOW_EX_STYLE,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    id: i32,
    scale: f32,
    font: HFONT,
) -> HWND {
    let wide: Vec<u16> = OsStr::new(text).encode_wide().chain(Some(0)).collect();
    let hwnd = CreateWindowExW(
        ex,
        class,
        PCWSTR(wide.as_ptr()),
        WINDOW_STYLE(style),
        (x * scale).round() as i32,
        (y * scale).round() as i32,
        (w * scale).round() as i32,
        (h * scale).round() as i32,
        parent,
        if id != 0 { HMENU(id as isize as *mut core::ffi::c_void) } else { HMENU(core::ptr::null_mut()) },
        GetModuleHandleW(None).unwrap_or_default(),
        None,
    )
    .unwrap_or_default();
    if !hwnd.is_invalid() {
        let _ = SendMessageW(hwnd, WM_SETFONT, WPARAM(font.0 as isize as usize), LPARAM(1));
    }
    hwnd
}

unsafe fn add_button(parent: HWND, text: &str, x: f32, y: f32, w: f32, h: f32, id: i32, scale: f32, font: HFONT) -> HWND {
    let style = WS_CHILD.0
        | WS_VISIBLE.0
        | WS_TABSTOP.0
        | (if id == ID_SAVE {
            windows::Win32::UI::WindowsAndMessaging::BS_DEFPUSHBUTTON
        } else {
            windows::Win32::UI::WindowsAndMessaging::BS_PUSHBUTTON
        } as u32);
    add_control(parent, w!("BUTTON"), text, style, WINDOW_EX_STYLE(0), x, y, w, h, id, scale, font)
}

fn get_text(hwnd: HWND, id: i32) -> String {
    unsafe {
        let Ok(ctl) = GetDlgItem(hwnd, id) else {
            return String::new();
        };
        let len = GetWindowTextLengthW(ctl);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 2];
        let n = GetWindowTextW(ctl, &mut buf);
        if n <= 0 {
            String::new()
        } else {
            String::from_utf16_lossy(&buf[..n as usize])
        }
    }
}

fn set_text(hwnd: HWND, id: i32, text: &str) {
    unsafe {
        if let Ok(ctl) = GetDlgItem(hwnd, id) {
            let wide: Vec<u16> = OsStr::new(text).encode_wide().chain(Some(0)).collect();
            let _ = SetWindowTextW(ctl, PCWSTR(wide.as_ptr()));
        }
    }
}

fn get_num(hwnd: HWND, id: i32, default: f32) -> f32 {
    let raw = get_text(hwnd, id);
    raw.trim().parse::<f32>().ok().filter(|v| v.is_finite()).unwrap_or(default)
}

fn pick_color(hwnd: HWND, edit_id: i32) {
    unsafe {
        let current = get_text(hwnd, edit_id);
        let initial = parse_hex_color(&current)
            .map(|c| {
                let r = (c[0] * 255.0).round() as u32;
                let g = (c[1] * 255.0).round() as u32;
                let b = (c[2] * 255.0).round() as u32;
                r | (g << 8) | (b << 16)
            })
            .unwrap_or(0);
        let mut custom = [COLORREF(0); 16];
        let mut cc = CHOOSECOLORW {
            lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
            hwndOwner: hwnd,
            rgbResult: COLORREF(initial),
            lpCustColors: custom.as_mut_ptr(),
            Flags: CC_RGBINIT | CC_FULLOPEN,
            ..Default::default()
        };
        if ChooseColorW(&mut cc).as_bool() {
            let c = cc.rgbResult.0;
            let hex = format!("#{:02X}{:02X}{:02X}", c & 0xFF, (c >> 8) & 0xFF, (c >> 16) & 0xFF);
            set_text(hwnd, edit_id, &hex);
        }
    }
}

unsafe fn save_and_close(hwnd: HWND) {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut EditorState;
    if ptr.is_null() {
        let _ = DestroyWindow(hwnd);
        return;
    }
    let state = &*ptr;
    let mut cfg = state.base_cfg.clone();
    cfg.title = get_text(hwnd, ID_TITLE);
    cfg.body = get_text(hwnd, ID_BODY);
    cfg.bg_color = normalize_hex_color(&get_text(hwnd, ID_BG), &cfg.bg_color);
    cfg.title_color = normalize_hex_color(&get_text(hwnd, ID_TITLE_COLOR), &cfg.title_color);
    cfg.text_color = normalize_hex_color(&get_text(hwnd, ID_TEXT_COLOR), &cfg.text_color);
    cfg.accent_color = normalize_hex_color(&get_text(hwnd, ID_ACCENT), &cfg.accent_color);
    cfg.width = get_num(hwnd, ID_WIDTH, cfg.width as f32).round() as i32;
    cfg.height = get_num(hwnd, ID_HEIGHT, cfg.height as f32).round() as i32;
    cfg.corner_radius = get_num(hwnd, ID_RADIUS, cfg.corner_radius as f32).round() as i32;
    cfg.opacity = get_num(hwnd, ID_OPACITY, cfg.opacity * 100.0) / 100.0;
    cfg.title_size = get_num(hwnd, ID_TITLE_SIZE, cfg.title_size);
    cfg.body_size = get_num(hwnd, ID_BODY_SIZE, cfg.body_size);
    if let Ok(combo) = GetDlgItem(hwnd, ID_LAYER) {
        let sel = SendMessageW(combo, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
        cfg.layer = if sel == 1 { WidgetLayer::Desktop } else { WidgetLayer::TopMost };
    }
    if let Ok(check) = GetDlgItem(hwnd, ID_THROUGH) {
        cfg.click_through = SendMessageW(check, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 != 0;
    }
    cfg.normalize();
    let index = state.index;
    let notify = state.notify;
    EDITOR_RESULT.with(|slot| *slot.borrow_mut() = Some((index, cfg)));
    if !notify.is_invalid() {
        let _ = PostMessageW(notify, WM_WIDGET_EDITOR_DONE, WPARAM(0), LPARAM(0));
    }
    let _ = DestroyWindow(hwnd);
}

unsafe extern "system" fn editor_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let cmd_id = (wparam.0 & 0xFFFF) as i32;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if code == BN_CLICKED {
                match cmd_id {
                    ID_SAVE => save_and_close(hwnd),
                    ID_CANCEL => {
                        let _ = DestroyWindow(hwnd);
                    }
                    ID_PICK_BG => pick_color(hwnd, ID_BG),
                    ID_PICK_TITLE => pick_color(hwnd, ID_TITLE_COLOR),
                    ID_PICK_TEXT => pick_color(hwnd, ID_TEXT_COLOR),
                    ID_PICK_ACCENT => pick_color(hwnd, ID_ACCENT),
                    _ => {}
                }
            }
            let _ = lparam;
            LRESULT(0)
        }
        WM_CTLCOLORSTATIC => {
            let brush = GetSysColorBrush(COLOR_BTNFACE);
            LRESULT(brush.0 as isize)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut EditorState;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if !ptr.is_null() {
                let state = Box::from_raw(ptr);
                let _ = DeleteObject(state.font);
                drop(state);
            }
            EDITOR_HWND.with(|slot| {
                if slot.borrow().map(|h| h == hwnd).unwrap_or(false) {
                    *slot.borrow_mut() = None;
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
