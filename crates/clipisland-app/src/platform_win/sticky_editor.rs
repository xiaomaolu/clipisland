//! Inline editor overlay for Sticky Note desktop cards.
//!
//! A borderless top-level host window with a native multiline EDIT child is placed over the
//! card's body, matching the note's background and text colors. It is not a child of the
//! layered card window (child controls are unreliable inside UpdateLayeredWindow surfaces):
//! the host becomes foreground while editing and commits on Esc / Ctrl+Enter / focus loss.

use crate::platform_win::dwm;
use crate::platform_win::island_window;
use clipisland_core::widgets::{
    hex_to_rgba, network_content_top, ChecklistEnterOp, DesktopWidgetConfig, DesktopWidgetsConfig,
    WIDGET_MAX_BODY_CHARS,
};
use std::cell::RefCell;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
    InvalidateRect, SelectObject, SetBkColor, SetBkMode, SetTextColor, UpdateWindow,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, HBRUSH, HDC, HFONT,
    PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    SetWindowTheme, EM_GETSEL, EM_REPLACESEL, EM_SETLIMITTEXT, EM_SETSEL,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::Ime::{
    ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, GCS_COMPSTR,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    GetClientRect, GetWindowLongPtrW, GetWindowRect, IsWindow, LoadCursorW, MoveWindow,
    RegisterClassW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    SetWindowTextW, ShowWindow, ES_AUTOVSCROLL, ES_MULTILINE, ES_NOHIDESEL, ES_WANTRETURN,
    GWLP_WNDPROC, HMENU, HWND_TOPMOST, IDC_ARROW, MA_ACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SW_SHOW, WA_INACTIVE, WINDOW_STYLE, WM_ACTIVATE, WM_CLOSE, WM_CTLCOLOREDIT, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_NCDESTROY, WM_PAINT, WM_SETFONT, WNDCLASSW,
    WS_CHILD, WS_CLIPCHILDREN, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_TABSTOP, WS_VISIBLE,
};
use crate::platform_win::widget_card_view::compute_layout;

const HOST_CLASS: PCWSTR = w!("ClipIslandStickyInlineEditorHost");
const EDIT_ID: i32 = 1;

struct EditorState {
    host: HWND,
    edit: HWND,
    card: HWND,
    card_id: String,
    card_geom: (i32, i32, i32, i32),
    old_edit_proc: isize,
    font: HFONT,
    hint_font: HFONT,
    brush: HBRUSH,
    accent_brush: HBRUSH,
    divider_brush: HBRUSH,
    bg: COLORREF,
    fg: COLORREF,
    hint: COLORREF,
    opening: bool,
}

thread_local! {
    static EDITOR: RefCell<Option<EditorState>> = RefCell::new(None);
}

unsafe fn delete_gdi_resources(
    font: HFONT,
    hint_font: HFONT,
    brush: HBRUSH,
    accent_brush: HBRUSH,
    divider_brush: HBRUSH,
) {
    for obj in [
        font.0,
        hint_font.0,
        brush.0,
        accent_brush.0,
        divider_brush.0,
    ] {
        if !obj.is_null() {
            let _ = DeleteObject(windows::Win32::Graphics::Gdi::HGDIOBJ(obj));
        }
    }
}

unsafe fn compute_overlay_bounds(card: HWND, cfg: &DesktopWidgetConfig) -> (f32, i32, i32, i32, i32) {
    let dpi = GetDpiForWindow(card).max(96) as f32 / 96.0;
    let plan = compute_layout(cfg);
    let left_dip = plan.content_left - 6.0;
    let right_dip = plan.content_right + 6.0;
    let top_dip = network_content_top(cfg) - 5.0;
    let bottom_dip = (cfg.height as f32 - 8.0).max(top_dip + 40.0);
    let x = cfg.x + (left_dip * dpi).round() as i32;
    let y = cfg.y + (top_dip * dpi).round() as i32;
    let w = (((right_dip - left_dip) * dpi).round() as i32).max(140);
    let h = (((bottom_dip - top_dip) * dpi).round() as i32).max(60);
    (dpi, x, y, w, h)
}

/// Whether an inline editor is currently open for `card`.
pub fn is_editing_for(card: HWND) -> bool {
    EDITOR.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| s.card == card)
            .unwrap_or(false)
    })
}

/// Synchronizes any active inline editor against `widgets` BEFORE `desktop_widgets::sync` borrows
/// `MANAGER`. Returns `true` if committing a hidden/disabled card already triggered a nested
/// `desktop_widgets::sync` with the freshly saved body (so the caller need not re-apply stale state).
pub fn sync_before_widgets(widgets: &DesktopWidgetsConfig) -> bool {
    let active = EDITOR.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| (s.card, s.card_id.clone(), s.card_geom, s.host, s.edit))
    });
    let Some((card, card_id, prev_geom, host, edit)) = active else {
        return false;
    };
    let Some(cfg) = widgets.all_cards().find(|w| w.id == card_id) else {
        discard_for_card(card);
        return false;
    };
    if !widgets.enabled || !cfg.visible || cfg.click_through || !cfg.kind.is_sticky_note() {
        if let Some(state) = take_matching(|s| s.card == card) {
            return commit_state(state);
        }
        return false;
    }
    let next_geom = (cfg.x, cfg.y, cfg.width, cfg.height);
    if next_geom != prev_geom {
        unsafe {
            let (dpi, x, y, w, h) = compute_overlay_bounds(card, cfg);
            let hint_h = (22.0 * dpi).round() as i32;
            let pad = (6.0 * dpi).round() as i32;
            let _ = SetWindowPos(
                host,
                HWND_TOPMOST,
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = MoveWindow(
                edit,
                pad,
                pad,
                (w - pad * 2).max(40),
                (h - pad * 2 - hint_h).max(24),
                true,
            );
            let _ = InvalidateRect(host, None, true);
        }
        EDITOR.with(|cell| {
            if let Some(s) = cell.borrow_mut().as_mut().filter(|s| s.card == card) {
                s.card_geom = next_geom;
            }
        });
    }
    false
}

/// Commits any open inline editor and closes its overlay. Safe to call at any time.
pub fn finish_all() {
    let state = EDITOR.with(|cell| cell.borrow_mut().take());
    if let Some(state) = state {
        let _ = commit_state(state);
    }
}

/// Commits and closes the inline editor belonging to `card`, if open.
pub fn finish_for_card(card: HWND) {
    let state = take_matching(|s| s.card == card);
    if let Some(state) = state {
        let _ = commit_state(state);
    }
}

/// Discards the inline editor belonging to `card` without saving (card is being destroyed or
/// hidden because the note itself was deleted).
pub fn discard_for_card(card: HWND) {
    let state = take_matching(|s| s.card == card);
    if let Some(state) = state {
        unsafe {
            let _ = SetWindowLongPtrW(state.edit, GWLP_WNDPROC, state.old_edit_proc);
            let _ = DestroyWindow(state.host);
            delete_gdi_resources(
                state.font,
                state.hint_font,
                state.brush,
                state.accent_brush,
                state.divider_brush,
            );
        }
    }
}

fn take_matching(predicate: impl Fn(&EditorState) -> bool) -> Option<EditorState> {
    EDITOR.with(|cell| {
        let mut borrow = cell.borrow_mut();
        if borrow.as_ref().map(&predicate).unwrap_or(false) {
            borrow.take()
        } else {
            None
        }
    })
}

fn commit_state(state: EditorState) -> bool {
    // Read the text and destroy the overlay BEFORE touching the config: persisting the body
    // triggers desktop_widgets::sync, which re-renders the card underneath.
    // Restore the original EDIT proc first: state has already been taken out of EDITOR, so a
    // nested WM_GETTEXT handled by our subclass would otherwise fall back to DefWindowProc and
    // read the initial caption instead of the edited control text.
    unsafe {
        let _ = SetWindowLongPtrW(state.edit, GWLP_WNDPROC, state.old_edit_proc);
    }
    let text = unsafe { edit_text(state.edit) };
    let cleaned = DesktopWidgetConfig::clean_edited_body(&text);
    unsafe {
        let _ = DestroyWindow(state.host);
        delete_gdi_resources(
            state.font,
            state.hint_font,
            state.brush,
            state.accent_brush,
            state.divider_brush,
        );
    }
    let card_alive = unsafe { IsWindow(state.card).as_bool() };
    if !card_alive {
        return false;
    }
    let ok = island_window::update_desktop_widget(&state.card_id, move |w| {
        w.body = cleaned;
    });
    if !ok {
        island_window::resync_desktop_widgets();
        show_save_error("保存便签内容失败：无法写入配置，请重试。");
    }
    ok
}

fn show_save_error(message: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_TOPMOST,
    };
    let text: Vec<u16> = message.encode_utf16().chain(std::iter::once(0)).collect();
    let caption: Vec<u16> = "布吉岛".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            PCWSTR(caption.as_ptr()),
            MB_OK | MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST,
        );
    }
}

unsafe fn edit_text(edit: HWND) -> String {
    // Read through WM_GETTEXTLENGTH / WM_GETTEXT instead of GetWindowTextW: the latter can
    // return the EDIT control's initial caption rather than the live buffer after
    // EM_REPLACESEL / WM_CHAR edits.
    let len = SendMessageW(edit, 0x000E, WPARAM(0), LPARAM(0)).0.max(0) as usize;
    if len == 0 {
        return String::new();
    }
    let mut buf = vec![0u16; len + 1];
    let copied = SendMessageW(
        edit,
        0x000D,
        WPARAM(len + 1),
        LPARAM(buf.as_mut_ptr() as isize),
    )
    .0
    .max(0) as usize;
    String::from_utf16_lossy(&buf[..copied.min(len)])
}

fn rgb_to_colorref(rgb: [f32; 3]) -> COLORREF {
    let r = (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u32;
    COLORREF(r | (g << 8) | (b << 16))
}

/// Opens (or refocuses) the inline editor for a Sticky Note card. Returns `true` when the
/// overlay is visible. Any editor open for another card is committed first.
pub fn open_for_card(card: HWND, cfg: &DesktopWidgetConfig) -> bool {
    if !cfg.kind.is_sticky_note() {
        return false;
    }
    unsafe {
        let existing = EDITOR.with(|cell| {
            cell.borrow()
                .as_ref()
                .filter(|s| s.card == card)
                .map(|s| (s.host, s.edit))
        });
        if let Some((host, edit)) = existing {
            let _ = SetForegroundWindow(host);
            let _ = SetFocus(edit);
            return true;
        }
        finish_all();
        if !IsWindow(card).as_bool() {
            return false;
        }

        let (dpi, x, y, w, h) = compute_overlay_bounds(card, cfg);

        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(host_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: HOST_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let bg_f = hex_to_rgba(&cfg.bg_color, [0.96, 0.95, 0.92], 1.0);
        let fg_f = hex_to_rgba(&cfg.text_color, [0.10, 0.11, 0.13], 1.0);
        let acc_f = hex_to_rgba(&cfg.accent_color, [0.239, 0.569, 1.0], 1.0);
        let bg = rgb_to_colorref([bg_f[0], bg_f[1], bg_f[2]]);
        let fg = rgb_to_colorref([fg_f[0], fg_f[1], fg_f[2]]);
        let hint = rgb_to_colorref([
            bg_f[0] * 0.52 + fg_f[0] * 0.48,
            bg_f[1] * 0.52 + fg_f[1] * 0.48,
            bg_f[2] * 0.52 + fg_f[2] * 0.48,
        ]);
        let accent_border = rgb_to_colorref([
            bg_f[0] * 0.32 + acc_f[0] * 0.68,
            bg_f[1] * 0.32 + acc_f[1] * 0.68,
            bg_f[2] * 0.32 + acc_f[2] * 0.68,
        ]);
        let divider_col = rgb_to_colorref([
            bg_f[0] * 0.87 + fg_f[0] * 0.13,
            bg_f[1] * 0.87 + fg_f[1] * 0.13,
            bg_f[2] * 0.87 + fg_f[2] * 0.13,
        ]);
        let dark = 0.299 * bg_f[0] + 0.587 * bg_f[1] + 0.114 * bg_f[2] < 0.56;

        let font = CreateFontW(
            -((cfg.body_size.clamp(12.0, 22.0) * dpi).round().max(12.0) as i32),
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            1,
            0,
            0,
            5,
            0,
            w!("Microsoft YaHei UI"),
        );
        if font.0.is_null() {
            return false;
        }
        let hint_font = CreateFontW(
            -((11.0 * dpi).round().max(10.0) as i32),
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            1,
            0,
            0,
            5,
            0,
            w!("Microsoft YaHei UI"),
        );
        if hint_font.0.is_null() {
            let _ = DeleteObject(font);
            return false;
        }
        let brush = CreateSolidBrush(bg);
        let accent_brush = CreateSolidBrush(accent_border);
        let divider_brush = CreateSolidBrush(divider_col);
        if brush.0.is_null() || accent_brush.0.is_null() || divider_brush.0.is_null() {
            delete_gdi_resources(font, hint_font, brush, accent_brush, divider_brush);
            return false;
        }

        let host = match CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            HOST_CLASS,
            w!("编辑便签"),
            // Clip the child EDIT out of the host's own WM_PAINT/WM_ERASEBKGND area; without
            // this the host background is painted over the edit control and the editor looks
            // blank.
            WS_POPUP | WS_CLIPCHILDREN,
            x,
            y,
            w,
            h,
            card,
            None,
            hinst,
            None,
        ) {
            Ok(hwnd) if !hwnd.is_invalid() => hwnd,
            _ => {
                delete_gdi_resources(font, hint_font, brush, accent_brush, divider_brush);
                return false;
            }
        };
        dwm::apply_window_material(host, dark, false);
        dwm::apply_window_border_color(host, accent_border);

        // EDIT controls use CRLF line breaks; the card body stores LF.
        let text: String = DesktopWidgetConfig::normalize_body_newlines(&cfg.body)
            .replace('\n', "\r\n")
            .chars()
            .take(WIDGET_MAX_BODY_CHARS)
            .collect();
        let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        let style = WINDOW_STYLE(
            WS_CHILD.0
                | WS_VISIBLE.0
                | WS_TABSTOP.0
                | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN | ES_NOHIDESEL) as u32,
        );
        let edit = CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            PCWSTR(wide.as_ptr()),
            style,
            0,
            0,
            10,
            10,
            host,
            HMENU(EDIT_ID as isize as *mut core::ffi::c_void),
            hinst,
            None,
        )
        .unwrap_or_default();
        if edit.is_invalid() {
            let _ = DestroyWindow(host);
            delete_gdi_resources(font, hint_font, brush, accent_brush, divider_brush);
            return false;
        }
        let _ = SendMessageW(edit, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
        let _ = SendMessageW(edit, EM_SETLIMITTEXT, WPARAM(WIDGET_MAX_BODY_CHARS), LPARAM(0));
        let _ = SetWindowTheme(
            edit,
            if dark { w!("DarkMode_Explorer") } else { w!("Explorer") },
            PCWSTR::null(),
        );
        let _ = SetWindowTextW(edit, PCWSTR(wide.as_ptr()));
        let old_edit_proc = GetWindowLongPtrW(edit, GWLP_WNDPROC);
        let hint_h = (22.0 * dpi).round() as i32;
        let pad = (6.0 * dpi).round() as i32;

        // Publish the state BEFORE subclassing or moving the EDIT control: MoveWindow with
        // repaint can dispatch WM_PAINT immediately, and any message handled while our subclass
        // is installed but EDITOR is still empty would fall back to DefWindowProc and paint the
        // control blank (background only, no text).
        EDITOR.with(|cell| {
            *cell.borrow_mut() = Some(EditorState {
                host,
                edit,
                card,
                card_id: cfg.id.clone(),
                card_geom: (cfg.x, cfg.y, cfg.width, cfg.height),
                old_edit_proc,
                font,
                hint_font,
                brush,
                accent_brush,
                divider_brush,
                bg,
                fg,
                hint,
                opening: true,
            });
        });

        let subclass_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
            edit_subclass_proc;
        let _ = SetWindowLongPtrW(edit, GWLP_WNDPROC, subclass_proc as usize as isize);
        let _ = MoveWindow(
            edit,
            pad,
            pad,
            (w - pad * 2).max(40),
            (h - pad * 2 - hint_h).max(24),
            true,
        );

        let _ = ShowWindow(host, SW_SHOW);
        let _ = SetWindowPos(
            host,
            HWND_TOPMOST,
            x,
            y,
            w,
            h,
            SWP_SHOWWINDOW | SWP_NOACTIVATE,
        );
        let _ = SetForegroundWindow(host);
        let _ = BringWindowToTop(host);
        let _ = SetFocus(edit);
        let len = wide.len().saturating_sub(1);
        let _ = SendMessageW(edit, EM_SETSEL, WPARAM(len), LPARAM(len as isize));
        let _ = InvalidateRect(edit, None, true);
        let _ = UpdateWindow(edit);
        EDITOR.with(|cell| {
            if let Some(s) = cell.borrow_mut().as_mut() {
                s.opening = false;
            }
        });
        true
    }
}

unsafe extern "system" fn host_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_ACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            paint_host(hwnd);
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let brush = EDITOR.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .filter(|s| s.host == hwnd)
                    .map(|s| {
                        let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
                        let _ = SetBkColor(hdc, s.bg);
                        let _ = SetTextColor(hdc, s.fg);
                        s.brush.0 as isize
                    })
            });
            match brush {
                Some(b) => LRESULT(b),
                None => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                let ready = EDITOR.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .filter(|s| s.host == hwnd)
                        .map(|s| !s.opening)
                        .unwrap_or(false)
                });
                if ready {
                    finish_host(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            finish_host(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            EDITOR.with(|cell| {
                if let Some(s) = cell.borrow().as_ref().filter(|s| s.host == hwnd) {
                    let _ = SetFocus(s.edit);
                }
            });
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let state = take_matching(|s| s.host == hwnd);
            if let Some(state) = state {
                delete_gdi_resources(
                    state.font,
                    state.hint_font,
                    state.brush,
                    state.accent_brush,
                    state.divider_brush,
                );
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn finish_host(host: HWND) {
    let state = take_matching(|s| s.host == host);
    if let Some(state) = state {
        let _ = commit_state(state);
    }
}

unsafe fn paint_host(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);
    let info = EDITOR.with(|cell| {
        cell.borrow()
            .as_ref()
            .filter(|s| s.host == hwnd)
            .map(|s| {
                (
                    s.brush,
                    s.accent_brush,
                    s.divider_brush,
                    s.hint,
                    s.hint_font,
                    s.edit,
                )
            })
    });
    if let Some((brush, accent_brush, divider_brush, hint, hint_font, edit)) = info {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        // Paint only the host's border and the hint strip, never the child EDIT rectangle.
        // This is belt-and-braces on top of WS_CLIPCHILDREN: some layered/topmost configurations
        // still let the host's FillRect cover the native edit control, making the editor look
        // blank.
        let mut hr = RECT::default();
        let mut er = RECT::default();
        let _ = GetWindowRect(hwnd, &mut hr);
        let edit_ok = GetWindowRect(edit, &mut er).is_ok()
            && er.right > er.left
            && er.bottom > er.top;
        let edit_rc = if edit_ok {
            RECT {
                left: er.left - hr.left,
                top: er.top - hr.top,
                right: er.right - hr.left,
                bottom: er.bottom - hr.top,
            }
        } else {
            rc
        };
        let strips = [
            RECT { left: rc.left, top: rc.top, right: rc.right, bottom: edit_rc.top.clamp(rc.top, rc.bottom) },
            RECT { left: rc.left, top: edit_rc.top, right: edit_rc.left.clamp(rc.left, rc.right), bottom: edit_rc.bottom.clamp(rc.top, rc.bottom) },
            RECT { left: edit_rc.right.clamp(rc.left, rc.right), top: edit_rc.top, right: rc.right, bottom: edit_rc.bottom.clamp(rc.top, rc.bottom) },
            RECT { left: rc.left, top: edit_rc.bottom.clamp(rc.top, rc.bottom), right: rc.right, bottom: rc.bottom },
        ];
        for strip in strips {
            if strip.right > strip.left && strip.bottom > strip.top {
                let _ = FillRect(hdc, &strip, brush);
            }
        }

        // Crisp 1px outer accent border (outside edit_rc because pad >= 6px).
        if !accent_brush.0.is_null() && rc.right > rc.left + 2 && rc.bottom > rc.top + 2 {
            let border_edges = [
                RECT { left: rc.left, top: rc.top, right: rc.right, bottom: rc.top + 1 },
                RECT { left: rc.left, top: rc.bottom - 1, right: rc.right, bottom: rc.bottom },
                RECT { left: rc.left, top: rc.top, right: rc.left + 1, bottom: rc.bottom },
                RECT { left: rc.right - 1, top: rc.top, right: rc.right, bottom: rc.bottom },
            ];
            for edge in border_edges {
                let _ = FillRect(hdc, &edge, accent_brush);
            }
        }

        let dpi = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        let hint_h = (22.0 * dpi).round() as i32;
        let hint_top = (rc.bottom - hint_h).max(rc.top);
        if !divider_brush.0.is_null() && hint_top > edit_rc.bottom {
            let inset = (8.0 * dpi).round() as i32;
            let sep = RECT {
                left: (rc.left + inset).min(rc.right),
                top: hint_top,
                right: (rc.right - inset).max(rc.left),
                bottom: (hint_top + 1).min(rc.bottom),
            };
            if sep.right > sep.left {
                let _ = FillRect(hdc, &sep, divider_brush);
            }
        }

        let mut hint_rc = RECT {
            left: rc.left + (10.0 * dpi) as i32,
            top: hint_top + 1,
            right: rc.right - (8.0 * dpi) as i32,
            bottom: rc.bottom - 1,
        };
        let mut text: Vec<u16> = "Esc / 点击外部保存 · Ctrl+Enter 完成"
            .encode_utf16()
            .collect();
        let old_font = SelectObject(hdc, hint_font);
        let _ = SetBkMode(hdc, TRANSPARENT);
        let _ = SetTextColor(hdc, hint);
        let _ = DrawTextW(
            hdc,
            &mut text,
            &mut hint_rc,
            DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        let _ = SelectObject(hdc, old_font);
    }
    let _ = EndPaint(hwnd, &ps);
}

unsafe extern "system" fn edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_KEYDOWN {
        let vk = wparam.0 as u32;
        if vk == VK_RETURN.0 as u32 {
            let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
            if ctrl {
                finish_for_edit(hwnd);
                return LRESULT(0);
            }
            if !ime_composing(hwnd) && try_continue_todo(hwnd) {
                return LRESULT(0);
            }
        } else if vk == VK_ESCAPE.0 as u32 {
            finish_for_edit(hwnd);
            return LRESULT(0);
        }
    }
    let old = EDITOR.with(|cell| {
        cell.borrow()
            .as_ref()
            .filter(|s| s.edit == hwnd)
            .map(|s| s.old_edit_proc)
    });
    match old {
        Some(old) if old != 0 => {
            let proc: WindowsWndProc = Some(std::mem::transmute::<
                isize,
                unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
            >(old));
            CallWindowProcW(proc, hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

type WindowsWndProc = Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>;

fn finish_for_edit(edit: HWND) {
    let state = take_matching(|s| s.edit == edit);
    if let Some(state) = state {
        let _ = commit_state(state);
    }
}

unsafe fn ime_composing(edit: HWND) -> bool {
    let himc = ImmGetContext(edit);
    if himc.0.is_null() {
        return false;
    }
    let len = ImmGetCompositionStringW(himc, GCS_COMPSTR, None, 0);
    let _ = ImmReleaseContext(edit, himc);
    len > 0
}

/// Pressing Enter at the end of any checklist line inserts an undoable unchecked todo continuation,
/// or clears an empty `- [ ] ` prefix to exit checklist mode cleanly.
/// Returns `true` when the key was handled (the default newline insertion must not run).
unsafe fn try_continue_todo(edit: HWND) -> bool {
    let text = edit_text(edit);
    if text.is_empty() {
        return false;
    }
    let utf16: Vec<u16> = text.encode_utf16().collect();
    let mut start_u32: u32 = 0;
    let mut end_u32: u32 = 0;
    let _ = SendMessageW(
        edit,
        EM_GETSEL,
        WPARAM(&mut start_u32 as *mut u32 as usize),
        LPARAM(&mut end_u32 as *mut u32 as isize),
    );
    match DesktopWidgetConfig::checklist_enter_op(
        &utf16,
        start_u32 as usize,
        end_u32 as usize,
    ) {
        Some(ChecklistEnterOp::InsertContinuation(cont)) => {
            let mut insert: Vec<u16> = cont.encode_utf16().collect();
            insert.push(0);
            let _ = SendMessageW(
                edit,
                EM_REPLACESEL,
                WPARAM(1),
                LPARAM(insert.as_ptr() as isize),
            );
            true
        }
        Some(ChecklistEnterOp::ClearEmptyPrefix {
            line_start,
            line_end,
        }) => {
            let _ = SendMessageW(
                edit,
                EM_SETSEL,
                WPARAM(line_start),
                LPARAM(line_end as isize),
            );
            let empty = [0u16];
            let _ = SendMessageW(
                edit,
                EM_REPLACESEL,
                WPARAM(1),
                LPARAM(empty.as_ptr() as isize),
            );
            true
        }
        None => false,
    }
}
