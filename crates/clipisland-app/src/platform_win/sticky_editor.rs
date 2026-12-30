//! Standalone rounded popup editor window for Sticky Note desktop cards.
//!
//! Single-clicking a Sticky Note card opens a spacious, DWM-rounded popup editor beside the card
//! (inspired by modern desktop sticky note sheets: colored status dot + title header, `+ 待办` and
//! `×` controls, comfortable multiline editor, and live `{N} 字 · 自动保存` status footer).
//! Changes auto-commit cleanly on `×`, `Esc`, `Ctrl+Enter`, or clicking outside (`WA_INACTIVE`).

use crate::platform_win::dwm;
use crate::platform_win::island_window;
use clipisland_core::widgets::{
    hex_to_rgba, ChecklistEnterOp, DesktopWidgetConfig, DesktopWidgetsConfig,
    WIDGET_MAX_BODY_CHARS,
};
use std::cell::RefCell;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, Ellipse,
    EndPaint, FillRect, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MonitorFromWindow,
    SelectObject, SetBkColor, SetBkMode, SetTextColor, UpdateWindow, DT_CENTER, DT_END_ELLIPSIS,
    DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, HBRUSH, HDC, HFONT, HGDIOBJ, HPEN,
    MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, PS_SOLID, TRANSPARENT,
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
    GetKeyState, ReleaseCapture, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    GetClientRect, GetCursorPos, GetWindowLongPtrW, GetWindowRect, IsWindow, LoadCursorW,
    MoveWindow, PostMessageW, RegisterClassW, SendMessageW, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, ES_AUTOVSCROLL, ES_MULTILINE,
    ES_NOHIDESEL, ES_WANTRETURN, GWLP_WNDPROC, HMENU, HWND_TOPMOST, IDC_ARROW, MA_ACTIVATE,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_SHOW, WA_INACTIVE, WINDOW_STYLE, WM_ACTIVATE, WM_APP,
    WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCDESTROY, WM_NCLBUTTONDOWN, WM_PAINT, WM_SETFONT,
    WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_TABSTOP,
    WS_VISIBLE, WS_VSCROLL,
};

const HOST_CLASS: PCWSTR = w!("ClipIslandStickyPopupEditorHost");
const EDIT_ID: i32 = 1;
const EN_CHANGE_CODE: usize = 0x0300;
const HTCAPTION_HIT: usize = 2;
const WM_APP_COMMIT_CLOSE: u32 = WM_APP + 0x41;

const HEADER_H_DIP: f32 = 42.0;
const FOOTER_H_DIP: f32 = 34.0;
const SIDE_PAD_DIP: f32 = 18.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum HeaderHover {
    None,
    AddTodo,
    Close,
}

#[derive(Clone, PartialEq, Eq)]
enum EditorTarget {
    Card {
        hwnd: HWND,
        card_id: String,
        note_id: String,
    },
    Note {
        note_id: String,
        owner: HWND,
    },
}

struct EditorState {
    host: HWND,
    edit: HWND,
    target: EditorTarget,
    title: String,
    old_edit_proc: isize,
    font: HFONT,
    header_font: HFONT,
    hint_font: HFONT,
    brush: HBRUSH,
    btn_hover_brush: HBRUSH,
    accent_brush: HBRUSH,
    accent_pen: HPEN,
    divider_brush: HBRUSH,
    bg: COLORREF,
    fg: COLORREF,
    hint: COLORREF,
    accent_col: COLORREF,
    char_count: usize,
    hover: HeaderHover,
    opening: bool,
}

thread_local! {
    static EDITOR: RefCell<Option<EditorState>> = const { RefCell::new(None) };
}

#[allow(clippy::too_many_arguments)]
unsafe fn delete_gdi_resources(
    font: HFONT,
    header_font: HFONT,
    hint_font: HFONT,
    brush: HBRUSH,
    btn_hover_brush: HBRUSH,
    accent_brush: HBRUSH,
    accent_pen: HPEN,
    divider_brush: HBRUSH,
) {
    for obj in [
        font.0,
        header_font.0,
        hint_font.0,
        brush.0,
        btn_hover_brush.0,
        accent_brush.0,
        accent_pen.0,
        divider_brush.0,
    ] {
        if !obj.is_null() {
            let _ = DeleteObject(HGDIOBJ(obj));
        }
    }
}

fn count_visible_chars(s: &str) -> usize {
    s.chars().filter(|c| !c.is_control()).count()
}

/// Clamps a popup coordinate inside `[work_start + margin, work_end - size - margin]` without
/// ever panicking when a small or high-DPI monitor has `work_end - size - margin < work_start + margin`.
fn clamp_popup_pos(raw: i32, work_start: i32, work_end: i32, size: i32, margin: i32) -> i32 {
    let lo = work_start.saturating_add(margin);
    let hi = work_end.saturating_sub(size).saturating_sub(margin).max(lo);
    raw.clamp(lo, hi)
}

/// Computes spacious standalone popup bounds `(dpi, x, y, w, h)` placed neatly beside `card`
/// (preferring right side, falling back to left side, and clamping inside the monitor work area).
unsafe fn compute_popup_bounds(card: HWND, cfg: &DesktopWidgetConfig) -> (f32, i32, i32, i32, i32) {
    let dpi = GetDpiForWindow(card).max(96) as f32 / 96.0;
    let w_dip = cfg.width.clamp(360, 460) as f32;
    let h_dip = cfg.height.clamp(420, 560) as f32;
    let w = (w_dip * dpi).round() as i32;
    let h = (h_dip * dpi).round() as i32;
    let card_w = (cfg.width as f32 * dpi).round() as i32;
    let gap = (12.0 * dpi).round() as i32;
    let margin = (12.0 * dpi).round() as i32;

    let monitor = MonitorFromWindow(card, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(monitor, &mut mi).as_bool() {
        let work = mi.rcWork;
        let work_w = (work.right - work.left).max(w + margin * 2);
        let work_h = (work.bottom - work.top).max(h + margin * 2);
        let final_w = w.min(work_w - margin * 2).max(260);
        let final_h = h.min(work_h - margin * 2).max(240);

        let right_x = cfg.x + card_w + gap;
        let left_x = cfg.x - final_w - gap;
        let raw_x = if right_x + final_w <= work.right - margin {
            right_x
        } else if left_x >= work.left + margin {
            left_x
        } else {
            cfg.x
        };
        let x = clamp_popup_pos(raw_x, work.left, work.right, final_w, margin);
        let y = clamp_popup_pos(cfg.y, work.top, work.bottom, final_h, margin);
        (dpi, x, y, final_w, final_h)
    } else {
        (dpi, cfg.x + card_w + gap, cfg.y.max(24), w, h)
    }
}

fn edit_child_rect(dpi: f32, host_w: i32, host_h: i32) -> (i32, i32, i32, i32) {
    let pad_x = (SIDE_PAD_DIP * dpi).round() as i32;
    let top = ((HEADER_H_DIP + 4.0) * dpi).round() as i32;
    let bot_pad = ((FOOTER_H_DIP + 4.0) * dpi).round() as i32;
    let ew = (host_w - pad_x * 2).max(80);
    let eh = (host_h - top - bot_pad).max(60);
    (pad_x, top, ew, eh)
}

fn header_button_rects(dpi: f32, host_w: i32) -> (RECT, RECT, i32) {
    let hdr_h = (HEADER_H_DIP * dpi).round() as i32;
    let btn_top = (8.0 * dpi).round() as i32;
    let btn_bot = (34.0 * dpi).round() as i32;
    let close_rc = RECT {
        left: host_w - (38.0 * dpi).round() as i32,
        top: btn_top,
        right: host_w - (10.0 * dpi).round() as i32,
        bottom: btn_bot,
    };
    let todo_rc = RECT {
        left: host_w - (98.0 * dpi).round() as i32,
        top: btn_top,
        right: host_w - (42.0 * dpi).round() as i32,
        bottom: btn_bot,
    };
    (todo_rc, close_rc, hdr_h)
}

fn hit_test_header(dpi: f32, host_w: i32, x: i32, y: i32) -> HeaderHover {
    let (todo_rc, close_rc, _) = header_button_rects(dpi, host_w);
    if x >= close_rc.left && x <= close_rc.right && y >= close_rc.top && y <= close_rc.bottom {
        HeaderHover::Close
    } else if x >= todo_rc.left && x <= todo_rc.right && y >= todo_rc.top && y <= todo_rc.bottom {
        HeaderHover::AddTodo
    } else {
        HeaderHover::None
    }
}

/// Computes centered standalone popup bounds `(dpi, x, y, w, h)` over `owner` (or cursor monitor).
unsafe fn compute_note_popup_bounds(owner: HWND) -> (f32, i32, i32, i32, i32) {
    let owner_valid = !owner.0.is_null() && IsWindow(owner).as_bool();
    let dpi = if owner_valid {
        GetDpiForWindow(owner).max(96) as f32 / 96.0
    } else {
        1.0
    };
    let w = (420.0 * dpi).round() as i32;
    let h = (480.0 * dpi).round() as i32;
    let margin = (16.0 * dpi).round() as i32;

    let (cx, cy, monitor) = if owner_valid {
        let mut orc = RECT::default();
        let _ = GetWindowRect(owner, &mut orc);
        (
            (orc.left + orc.right) / 2,
            (orc.top + orc.bottom) / 2,
            MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST),
        )
    } else {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        (pt.x, pt.y, MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST))
    };

    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(monitor, &mut mi).as_bool() {
        let work = mi.rcWork;
        let work_w = (work.right - work.left).max(w + margin * 2);
        let work_h = (work.bottom - work.top).max(h + margin * 2);
        let final_w = w.min(work_w - margin * 2).max(260);
        let final_h = h.min(work_h - margin * 2).max(240);
        let raw_x = if owner_valid {
            cx - final_w / 2
        } else {
            (work.left + work.right - final_w) / 2
        };
        let raw_y = if owner_valid {
            cy - final_h / 2
        } else {
            (work.top + work.bottom - final_h) / 2
        };
        let x = clamp_popup_pos(raw_x, work.left, work.right, final_w, margin);
        let y = clamp_popup_pos(raw_y, work.top, work.bottom, final_h, margin);
        (dpi, x, y, final_w, final_h)
    } else {
        (dpi, (cx - w / 2).max(24), (cy - h / 2).max(24), w, h)
    }
}

/// Whether a popup editor is currently open for `card`.
pub fn is_editing_for(card: HWND) -> bool {
    EDITOR.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|g| {
                g.as_ref()
                    .map(|s| matches!(s.target, EditorTarget::Card { hwnd, .. } if hwnd == card))
            })
            .unwrap_or(false)
    })
}

/// Synchronizes any active popup editor against `widgets` BEFORE `desktop_widgets::sync` borrows
/// `MANAGER`. Returns `true` if committing a hidden/disabled card already triggered a nested
/// `desktop_widgets::sync` with the freshly saved body.
pub fn sync_before_widgets(widgets: &DesktopWidgetsConfig) -> bool {
    let active = EDITOR.with(|cell| {
        cell.try_borrow().ok().and_then(|g| {
            g.as_ref().and_then(|s| match &s.target {
                EditorTarget::Card { hwnd, card_id, .. } => Some((*hwnd, card_id.clone())),
                EditorTarget::Note { .. } => None,
            })
        })
    });
    let Some((card, card_id)) = active else {
        return false;
    };
    let Some(cfg) = widgets.all_cards().find(|w| w.id == card_id) else {
        discard_for_card(card);
        return false;
    };
    if !widgets.enabled || !cfg.visible || cfg.click_through || !cfg.kind.is_sticky_note() {
        if let Some(state) =
            take_matching(|s| matches!(s.target, EditorTarget::Card { hwnd, .. } if hwnd == card))
        {
            return commit_state(state);
        }
        return false;
    }
    false
}

/// Commits any open popup editor and closes its window. Safe to call at any time.
pub fn finish_all() {
    let state = EDITOR.with(|cell| cell.try_borrow_mut().ok().and_then(|mut g| g.take()));
    if let Some(state) = state {
        let _ = commit_state(state);
    }
}

/// Commits and closes the popup editor belonging to `card`, if open.
pub fn finish_for_card(card: HWND) {
    let state =
        take_matching(|s| matches!(s.target, EditorTarget::Card { hwnd, .. } if hwnd == card));
    if let Some(state) = state {
        let _ = commit_state(state);
    }
}

/// Commits and closes a standalone note editor owned by `owner` before `DestroyWindow(owner)`.
pub fn finish_for_owner(owner: HWND) {
    let state = take_matching(
        |s| matches!(s.target, EditorTarget::Note { owner: o, .. } if o == owner),
    );
    if let Some(state) = state {
        let _ = commit_state(state);
    }
}

unsafe fn restore_edit_wndproc(edit: HWND, old_edit_proc: isize) {
    if old_edit_proc != 0 && !edit.0.is_null() && IsWindow(edit).as_bool() {
        let _ = SetWindowLongPtrW(edit, GWLP_WNDPROC, old_edit_proc);
    }
}

fn discard_state(state: EditorState) {
    unsafe {
        restore_edit_wndproc(state.edit, state.old_edit_proc);
        if !state.host.0.is_null() && IsWindow(state.host).as_bool() {
            let _ = DestroyWindow(state.host);
        }
        delete_gdi_resources(
            state.font,
            state.header_font,
            state.hint_font,
            state.brush,
            state.btn_hover_brush,
            state.accent_brush,
            state.accent_pen,
            state.divider_brush,
        );
    }
}

/// Discards the popup editor belonging to `card` without saving.
pub fn discard_for_card(card: HWND) {
    if let Some(state) =
        take_matching(|s| matches!(s.target, EditorTarget::Card { hwnd, .. } if hwnd == card))
    {
        discard_state(state);
    }
}

/// Discards any open editor targeting `note_id` (either standalone or linked desktop card)
/// without saving so trashing/deleting a note is never overwritten by a stale close commit.
pub fn discard_for_note(note_id: &str) {
    if note_id.is_empty() {
        return;
    }
    if let Some(state) = take_matching(|s| match &s.target {
        EditorTarget::Note { note_id: id, .. } => id == note_id,
        EditorTarget::Card { note_id: id, .. } => !id.is_empty() && id == note_id,
    }) {
        discard_state(state);
    }
}

fn take_matching(predicate: impl Fn(&EditorState) -> bool) -> Option<EditorState> {
    EDITOR.with(|cell| {
        let Ok(mut borrow) = cell.try_borrow_mut() else {
            return None;
        };
        if borrow.as_ref().map(&predicate).unwrap_or(false) {
            borrow.take()
        } else {
            None
        }
    })
}

fn commit_state(state: EditorState) -> bool {
    let text = unsafe {
        restore_edit_wndproc(state.edit, state.old_edit_proc);
        if !state.edit.0.is_null() && IsWindow(state.edit).as_bool() {
            edit_text(state.edit)
        } else {
            String::new()
        }
    };
    let cleaned = DesktopWidgetConfig::clean_edited_body(&text);
    unsafe {
        if !state.host.0.is_null() && IsWindow(state.host).as_bool() {
            let _ = DestroyWindow(state.host);
        }
        delete_gdi_resources(
            state.font,
            state.header_font,
            state.hint_font,
            state.brush,
            state.btn_hover_brush,
            state.accent_brush,
            state.accent_pen,
            state.divider_brush,
        );
    }
    match state.target {
        EditorTarget::Card { hwnd, card_id, .. } => {
            let card_alive = unsafe { IsWindow(hwnd).as_bool() };
            if !card_alive {
                return false;
            }
            let ok = island_window::update_desktop_widget(&card_id, move |w| {
                w.body = cleaned;
            });
            if !ok {
                island_window::resync_desktop_widgets();
                show_save_error("保存便签内容失败：无法写入配置，请重试。");
            }
            ok
        }
        EditorTarget::Note { note_id, .. } => {
            let ok = island_window::save_note_body_from_editor(&note_id, cleaned);
            if !ok {
                show_save_error("保存便签内容失败，请重试。");
            }
            ok
        }
    }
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

/// Opens (or refocuses) the standalone rounded popup editor for a Sticky Note card.
pub fn open_for_card(card: HWND, cfg: &DesktopWidgetConfig) -> bool {
    if !cfg.kind.is_sticky_note() {
        return false;
    }
    unsafe {
        let existing = EDITOR.with(|cell| {
            cell.try_borrow().ok().and_then(|g| {
                g.as_ref()
                    .filter(|s| matches!(s.target, EditorTarget::Card { hwnd, .. } if hwnd == card))
                    .map(|s| (s.host, s.edit))
            })
        });
        if let Some((host, edit)) = existing {
            if IsWindow(host).as_bool() {
                let _ = SetForegroundWindow(host);
                if IsWindow(edit).as_bool() {
                    let _ = SetFocus(edit);
                }
                return true;
            }
            discard_for_card(card);
        }
        finish_all();
        if !IsWindow(card).as_bool() {
            return false;
        }
        let bounds = compute_popup_bounds(card, cfg);
        open_internal(
            EditorTarget::Card {
                hwnd: card,
                card_id: cfg.id.clone(),
                note_id: cfg.note_id.clone(),
            },
            card,
            bounds,
            &cfg.title,
            &cfg.body,
            &cfg.bg_color,
            &cfg.text_color,
            &cfg.accent_color,
            cfg.body_size,
        )
    }
}

/// Opens (or refocuses) the standalone rounded popup editor for a note stored in SQLite
/// (without requiring a desktop Sticky Note card).
pub fn open_for_note(owner: HWND, note_id: &str, title: &str, body: &str, dark: bool) -> bool {
    if note_id.trim().is_empty() {
        return false;
    }
    unsafe {
        let existing = EDITOR.with(|cell| {
            cell.try_borrow().ok().and_then(|g| {
                g.as_ref()
                    .filter(|s| {
                        matches!(&s.target, EditorTarget::Note { note_id: id, .. } if id == note_id)
                    })
                    .map(|s| (s.host, s.edit))
            })
        });
        if let Some((host, edit)) = existing {
            if IsWindow(host).as_bool() {
                let _ = SetForegroundWindow(host);
                if IsWindow(edit).as_bool() {
                    let _ = SetFocus(edit);
                }
                return true;
            }
            discard_for_note(note_id);
        }
        finish_all();
        let owner_valid = !owner.0.is_null() && IsWindow(owner).as_bool();
        let parent_hwnd = if owner_valid { owner } else { HWND::default() };
        let bounds = compute_note_popup_bounds(parent_hwnd);
        let (bg_hex, fg_hex, acc_hex) = if dark {
            ("#141518", "#F4F5F7", "#5B9BF8")
        } else {
            ("#FFFFFF", "#111318", "#2563EB")
        };
        open_internal(
            EditorTarget::Note {
                note_id: note_id.to_string(),
                owner: parent_hwnd,
            },
            parent_hwnd,
            bounds,
            title,
            body,
            bg_hex,
            fg_hex,
            acc_hex,
            14.5,
        )
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn open_internal(
    target: EditorTarget,
    parent_hwnd: HWND,
    (dpi, x, y, w, h): (f32, i32, i32, i32, i32),
    title: &str,
    body: &str,
    bg_color: &str,
    text_color: &str,
    accent_color: &str,
    body_size: f32,
) -> bool {
    let hinst = GetModuleHandleW(None).unwrap_or_default();
    let wc = WNDCLASSW {
        lpfnWndProc: Some(host_proc),
        hInstance: hinst.into(),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        lpszClassName: HOST_CLASS,
        ..Default::default()
    };
    let _ = RegisterClassW(&wc);

    let bg_f = hex_to_rgba(bg_color, [0.94, 0.95, 0.99], 1.0);
    let fg_f = hex_to_rgba(text_color, [0.10, 0.11, 0.14], 1.0);
    let acc_f = hex_to_rgba(accent_color, [0.27, 0.49, 0.96], 1.0);
    let dark = 0.299 * bg_f[0] + 0.587 * bg_f[1] + 0.114 * bg_f[2] < 0.54;

    // Softly harmonize bright saturated card tints into a comfortable writing sheet surface
    let sheet_rgb = if dark {
        [
            (bg_f[0] * 0.88 + 0.04).clamp(0.0, 1.0),
            (bg_f[1] * 0.88 + 0.045).clamp(0.0, 1.0),
            (bg_f[2] * 0.88 + 0.055).clamp(0.0, 1.0),
        ]
    } else {
        [
            (bg_f[0] * 0.42 + 0.58 * 0.965).clamp(0.0, 1.0),
            (bg_f[1] * 0.42 + 0.58 * 0.972).clamp(0.0, 1.0),
            (bg_f[2] * 0.42 + 0.58 * 0.992).clamp(0.0, 1.0),
        ]
    };
    let fg_rgb = if dark {
        [
            fg_f[0].max(0.88),
            fg_f[1].max(0.89),
            fg_f[2].max(0.92),
        ]
    } else {
        [
            fg_f[0].min(0.16),
            fg_f[1].min(0.18),
            fg_f[2].min(0.22),
        ]
    };

    let bg = rgb_to_colorref(sheet_rgb);
    let fg = rgb_to_colorref(fg_rgb);
    let hint = rgb_to_colorref([
        sheet_rgb[0] * 0.50 + fg_rgb[0] * 0.50,
        sheet_rgb[1] * 0.50 + fg_rgb[1] * 0.50,
        sheet_rgb[2] * 0.50 + fg_rgb[2] * 0.50,
    ]);
    let btn_hov_col = rgb_to_colorref([
        sheet_rgb[0] * 0.86 + fg_rgb[0] * 0.14,
        sheet_rgb[1] * 0.86 + fg_rgb[1] * 0.14,
        sheet_rgb[2] * 0.86 + fg_rgb[2] * 0.14,
    ]);
    let accent_col = rgb_to_colorref([acc_f[0], acc_f[1], acc_f[2]]);
    let accent_border = rgb_to_colorref([
        sheet_rgb[0] * 0.55 + acc_f[0] * 0.45,
        sheet_rgb[1] * 0.55 + acc_f[1] * 0.45,
        sheet_rgb[2] * 0.55 + acc_f[2] * 0.45,
    ]);
    let divider_col = rgb_to_colorref([
        sheet_rgb[0] * 0.86 + fg_rgb[0] * 0.14,
        sheet_rgb[1] * 0.86 + fg_rgb[1] * 0.14,
        sheet_rgb[2] * 0.86 + fg_rgb[2] * 0.14,
    ]);

    let body_pt = body_size.clamp(14.5, 22.0);
    let font = CreateFontW(
        -((body_pt * dpi).round().max(14.0) as i32),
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
    let header_font = CreateFontW(
        -((13.0 * dpi).round().max(12.0) as i32),
        0,
        0,
        0,
        600,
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
    let hint_font = CreateFontW(
        -((12.0 * dpi).round().max(11.0) as i32),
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
    let brush = CreateSolidBrush(bg);
    let btn_hover_brush = CreateSolidBrush(btn_hov_col);
    let accent_brush = CreateSolidBrush(accent_col);
    let accent_pen = CreatePen(PS_SOLID, 1, accent_col);
    let divider_brush = CreateSolidBrush(divider_col);
    if font.0.is_null()
        || header_font.0.is_null()
        || hint_font.0.is_null()
        || brush.0.is_null()
        || btn_hover_brush.0.is_null()
        || accent_brush.0.is_null()
        || accent_pen.0.is_null()
        || divider_brush.0.is_null()
    {
        delete_gdi_resources(
            font,
            header_font,
            hint_font,
            brush,
            btn_hover_brush,
            accent_brush,
            accent_pen,
            divider_brush,
        );
        return false;
    }

    let host = match CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        HOST_CLASS,
        w!("便签编辑"),
        WS_POPUP | WS_CLIPCHILDREN,
        x,
        y,
        w,
        h,
        parent_hwnd,
        None,
        hinst,
        None,
    ) {
        Ok(hwnd) if !hwnd.is_invalid() => hwnd,
        _ => {
            delete_gdi_resources(
                font,
                header_font,
                hint_font,
                brush,
                btn_hover_brush,
                accent_brush,
                accent_pen,
                divider_brush,
            );
            return false;
        }
    };
    dwm::apply_window_material(host, dark, false);
    dwm::apply_window_border_color(host, accent_border);

    let normalized_body = DesktopWidgetConfig::normalize_body_newlines(body);
    let char_count = count_visible_chars(&normalized_body);
    let text: String = normalized_body
        .replace('\n', "\r\n")
        .chars()
        .take(WIDGET_MAX_BODY_CHARS)
        .collect();
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let style = WINDOW_STYLE(
        WS_CHILD.0
            | WS_VISIBLE.0
            | WS_TABSTOP.0
            | WS_VSCROLL.0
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
        delete_gdi_resources(
            font,
            header_font,
            hint_font,
            brush,
            btn_hover_brush,
            accent_brush,
            accent_pen,
            divider_brush,
        );
        return false;
    }
    let _ = SendMessageW(edit, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
    let _ = SendMessageW(edit, EM_SETLIMITTEXT, WPARAM(WIDGET_MAX_BODY_CHARS), LPARAM(0));
    let _ = SetWindowTheme(
        edit,
        if dark {
            w!("DarkMode_Explorer")
        } else {
            w!("Explorer")
        },
        PCWSTR::null(),
    );
    let _ = SetWindowTextW(edit, PCWSTR(wide.as_ptr()));
    let old_edit_proc = GetWindowLongPtrW(edit, GWLP_WNDPROC);

    let title_str = if title.trim().is_empty() {
        "便签".to_string()
    } else {
        title.trim().to_string()
    };

    let inserted = EDITOR.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else {
            return false;
        };
        *guard = Some(EditorState {
            host,
            edit,
            target,
            title: title_str,
            old_edit_proc,
            font,
            header_font,
            hint_font,
            brush,
            btn_hover_brush,
            accent_brush,
            accent_pen,
            divider_brush,
            bg,
            fg,
            hint,
            accent_col,
            char_count,
            hover: HeaderHover::None,
            opening: true,
        });
        true
    });
    if !inserted {
        let _ = DestroyWindow(host);
        delete_gdi_resources(
            font,
            header_font,
            hint_font,
            brush,
            btn_hover_brush,
            accent_brush,
            accent_pen,
            divider_brush,
        );
        return false;
    }

    let subclass_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
        edit_subclass_proc;
    let _ = SetWindowLongPtrW(edit, GWLP_WNDPROC, subclass_proc as usize as isize);
    let (ex, ey, ew, eh) = edit_child_rect(dpi, w, h);
    let _ = MoveWindow(edit, ex, ey, ew, eh, true);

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
    if IsWindow(edit).as_bool() {
        let _ = SetFocus(edit);
        let len = wide.len().saturating_sub(1);
        let _ = SendMessageW(edit, EM_SETSEL, WPARAM(len), LPARAM(len as isize));
        let _ = InvalidateRect(edit, None, true);
        let _ = UpdateWindow(edit);
    }
    EDITOR.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(s) = guard.as_mut().filter(|s| s.host == host) {
                s.opening = false;
            }
        }
    });
    true
}

unsafe fn insert_todo_at_end(edit: HWND) {
    let cur = edit_text(edit);
    let prefix = if cur.is_empty() || cur.ends_with('\n') {
        "- [ ] "
    } else {
        "\r\n- [ ] "
    };
    let len = SendMessageW(edit, 0x000E, WPARAM(0), LPARAM(0)).0.max(0) as usize;
    let _ = SendMessageW(edit, EM_SETSEL, WPARAM(len), LPARAM(len as isize));
    let wide: Vec<u16> = prefix.encode_utf16().chain(Some(0)).collect();
    let _ = SendMessageW(
        edit,
        EM_REPLACESEL,
        WPARAM(1),
        LPARAM(wide.as_ptr() as isize),
    );
    let _ = SetFocus(edit);
}

unsafe fn post_commit_close(host: HWND) {
    if !host.0.is_null() && IsWindow(host).as_bool() {
        let _ = PostMessageW(host, WM_APP_COMMIT_CLOSE, WPARAM(0), LPARAM(0));
    }
}

unsafe extern "system" fn host_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_ACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            paint_host(hwnd);
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let colors = EDITOR.with(|cell| {
                cell.try_borrow().ok().and_then(|g| {
                    g.as_ref()
                        .filter(|s| s.host == hwnd)
                        .map(|s| (s.bg, s.fg, s.brush.0 as isize))
                })
            });
            match colors {
                Some((bg, fg, brush)) => {
                    let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
                    let _ = SetBkColor(hdc, bg);
                    let _ = SetTextColor(hdc, fg);
                    LRESULT(brush)
                }
                None => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            let code = (wparam.0 >> 16) & 0xFFFF;
            if id == EDIT_ID && code == EN_CHANGE_CODE {
                let edit_hwnd = EDITOR.with(|cell| {
                    cell.try_borrow().ok().and_then(|g| {
                        g.as_ref()
                            .filter(|s| s.host == hwnd)
                            .map(|s| s.edit)
                    })
                });
                if let Some(ed) = edit_hwnd {
                    let count = count_visible_chars(&edit_text(ed));
                    let changed = EDITOR.with(|cell| {
                        if let Ok(mut guard) = cell.try_borrow_mut() {
                            if let Some(s) = guard.as_mut().filter(|s| s.host == hwnd) {
                                if s.char_count != count {
                                    s.char_count = count;
                                    return true;
                                }
                            }
                        }
                        false
                    });
                    if changed {
                        let mut rc = RECT::default();
                        let _ = GetClientRect(hwnd, &mut rc);
                        let dpi = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
                        let foot_rc = RECT {
                            left: rc.left,
                            top: (rc.bottom - (FOOTER_H_DIP * dpi).round() as i32).max(rc.top),
                            right: rc.right,
                            bottom: rc.bottom,
                        };
                        let _ = InvalidateRect(hwnd, Some(&foot_rc), false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let dpi = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
            let next_hov = hit_test_header(dpi, rc.right - rc.left, x, y);
            let changed = EDITOR.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(s) = guard.as_mut().filter(|s| s.host == hwnd) {
                        if s.hover != next_hov {
                            s.hover = next_hov;
                            return true;
                        }
                    }
                }
                false
            });
            if changed {
                let hdr_rc = RECT {
                    left: rc.left,
                    top: rc.top,
                    right: rc.right,
                    bottom: (HEADER_H_DIP * dpi).round() as i32,
                };
                let _ = InvalidateRect(hwnd, Some(&hdr_rc), false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let dpi = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
            let hdr_h = (HEADER_H_DIP * dpi).round() as i32;
            match hit_test_header(dpi, rc.right - rc.left, x, y) {
                HeaderHover::Close => {
                    post_commit_close(hwnd);
                    return LRESULT(0);
                }
                HeaderHover::AddTodo => {
                    let edit_hwnd = EDITOR.with(|cell| {
                        cell.try_borrow().ok().and_then(|g| {
                            g.as_ref()
                                .filter(|s| s.host == hwnd)
                                .map(|s| s.edit)
                        })
                    });
                    if let Some(ed) = edit_hwnd {
                        insert_todo_at_end(ed);
                    }
                    return LRESULT(0);
                }
                HeaderHover::None if y <= hdr_h => {
                    let _ = ReleaseCapture();
                    let _ = SendMessageW(
                        hwnd,
                        WM_NCLBUTTONDOWN,
                        WPARAM(HTCAPTION_HIT),
                        LPARAM(0),
                    );
                    return LRESULT(0);
                }
                _ => {}
            }
            // Extract `edit` before releasing the `EDITOR` borrow — calling `SetFocus` synchronously
            // dispatches Win32 messages that may re-enter `host_proc` / `edit_subclass_proc`.
            let edit_hwnd = EDITOR.with(|cell| {
                cell.try_borrow().ok().and_then(|g| {
                    g.as_ref()
                        .filter(|s| s.host == hwnd)
                        .map(|s| s.edit)
                })
            });
            if let Some(ed) = edit_hwnd {
                if IsWindow(ed).as_bool() {
                    let _ = SetFocus(ed);
                }
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                let ready = EDITOR.with(|cell| {
                    cell.try_borrow()
                        .ok()
                        .and_then(|guard| {
                            guard
                                .as_ref()
                                .filter(|s| s.host == hwnd)
                                .map(|s| !s.opening)
                        })
                        .unwrap_or(false)
                });
                if ready {
                    // Defer commit + DestroyWindow out of the synchronous activation transition.
                    post_commit_close(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            post_commit_close(hwnd);
            LRESULT(0)
        }
        WM_APP_COMMIT_CLOSE => {
            finish_host(hwnd);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let state = take_matching(|s| s.host == hwnd);
            if let Some(state) = state {
                restore_edit_wndproc(state.edit, state.old_edit_proc);
                delete_gdi_resources(
                    state.font,
                    state.header_font,
                    state.hint_font,
                    state.brush,
                    state.btn_hover_brush,
                    state.accent_brush,
                    state.accent_pen,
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
        cell.try_borrow().ok().and_then(|g| {
            g.as_ref()
                .filter(|s| s.host == hwnd)
                .map(|s| {
                    (
                        s.brush,
                        s.btn_hover_brush,
                        s.accent_brush,
                        s.accent_pen,
                        s.divider_brush,
                        s.fg,
                        s.hint,
                        s.accent_col,
                        s.header_font,
                        s.hint_font,
                        s.title.clone(),
                        s.char_count,
                        s.hover,
                        s.edit,
                    )
                })
        })
    });
    if let Some((
        brush,
        btn_hover_brush,
        accent_brush,
        accent_pen,
        divider_brush,
        fg,
        hint,
        accent_col,
        header_font,
        hint_font,
        title,
        char_count,
        hover,
        edit,
    )) = info
    {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let rc_r = rc.right.max(rc.left);
        let rc_b = rc.bottom.max(rc.top);
        let mut hr = RECT::default();
        let mut er = RECT::default();
        let _ = GetWindowRect(hwnd, &mut hr);
        let edit_ok =
            GetWindowRect(edit, &mut er).is_ok() && er.right > er.left && er.bottom > er.top;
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
            RECT {
                left: rc.left,
                top: rc.top,
                right: rc_r,
                bottom: edit_rc.top.clamp(rc.top, rc_b),
            },
            RECT {
                left: rc.left,
                top: edit_rc.top,
                right: edit_rc.left.clamp(rc.left, rc_r),
                bottom: edit_rc.bottom.clamp(rc.top, rc_b),
            },
            RECT {
                left: edit_rc.right.clamp(rc.left, rc_r),
                top: edit_rc.top,
                right: rc_r,
                bottom: edit_rc.bottom.clamp(rc.top, rc_b),
            },
            RECT {
                left: rc.left,
                top: edit_rc.bottom.clamp(rc.top, rc_b),
                right: rc_r,
                bottom: rc_b,
            },
        ];
        for strip in strips {
            if strip.right > strip.left && strip.bottom > strip.top {
                let _ = FillRect(hdc, &strip, brush);
            }
        }

        let dpi = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        let host_w = rc_r - rc.left;
        let (todo_rc, close_rc, hdr_h) = header_button_rects(dpi, host_w);

        // 1. Header Bar: colored status dot + title + [+ 待办] + [×]
        let dot_r = (4.5 * dpi).round().max(3.0) as i32;
        let dot_cx = rc.left + (22.0 * dpi).round() as i32;
        let dot_cy = rc.top + hdr_h / 2;
        let old_brush = SelectObject(hdc, HGDIOBJ(accent_brush.0));
        let old_pen = SelectObject(hdc, HGDIOBJ(accent_pen.0));
        let _ = Ellipse(
            hdc,
            dot_cx - dot_r,
            dot_cy - dot_r,
            dot_cx + dot_r,
            dot_cy + dot_r,
        );
        let _ = SelectObject(hdc, old_pen);
        let _ = SelectObject(hdc, old_brush);

        let _ = SetBkMode(hdc, TRANSPARENT);
        let old_font = SelectObject(hdc, HGDIOBJ(header_font.0));
        let _ = SetTextColor(hdc, hint);
        let mut title_rc = RECT {
            left: dot_cx + dot_r + (8.0 * dpi).round() as i32,
            top: rc.top,
            right: (todo_rc.left - (8.0 * dpi).round() as i32).max(dot_cx + 20),
            bottom: rc.top + hdr_h,
        };
        let mut title_wide: Vec<u16> = format!("{title} · 编辑中").encode_utf16().collect();
        let _ = DrawTextW(
            hdc,
            &mut title_wide,
            &mut title_rc,
            DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_NOPREFIX | DT_END_ELLIPSIS,
        );

        // [+ 待办] button
        if hover == HeaderHover::AddTodo && !btn_hover_brush.0.is_null() {
            let _ = FillRect(hdc, &todo_rc, btn_hover_brush);
        }
        let _ = SelectObject(hdc, HGDIOBJ(hint_font.0));
        let _ = SetTextColor(
            hdc,
            if hover == HeaderHover::AddTodo {
                accent_col
            } else {
                hint
            },
        );
        let mut todo_lbl: Vec<u16> = "+ 待办".encode_utf16().collect();
        let mut todo_draw_rc = todo_rc;
        let _ = DrawTextW(
            hdc,
            &mut todo_lbl,
            &mut todo_draw_rc,
            DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX,
        );

        // [×] close button
        if hover == HeaderHover::Close && !btn_hover_brush.0.is_null() {
            let _ = FillRect(hdc, &close_rc, btn_hover_brush);
        }
        let _ = SelectObject(hdc, HGDIOBJ(header_font.0));
        let _ = SetTextColor(
            hdc,
            if hover == HeaderHover::Close { fg } else { hint },
        );
        let mut close_lbl: Vec<u16> = "×".encode_utf16().collect();
        let mut close_draw_rc = close_rc;
        let _ = DrawTextW(
            hdc,
            &mut close_lbl,
            &mut close_draw_rc,
            DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_NOPREFIX,
        );

        // 2. Footer Status Bar: crisp 1px divider + "{N} 字 · 自动保存" left + shortcut hint right
        let foot_h = (FOOTER_H_DIP * dpi).round() as i32;
        let foot_top = (rc_b - foot_h).max(rc.top);
        let inset = (SIDE_PAD_DIP * dpi).round() as i32;
        if !divider_brush.0.is_null() && foot_top > edit_rc.bottom - 2 {
            let sep = RECT {
                left: (rc.left + inset).min(rc_r),
                top: foot_top,
                right: (rc_r - inset).max(rc.left),
                bottom: (foot_top + 1).min(rc_b),
            };
            if sep.right > sep.left {
                let _ = FillRect(hdc, &sep, divider_brush);
            }
        }

        let _ = SelectObject(hdc, HGDIOBJ(hint_font.0));
        let _ = SetTextColor(hdc, hint);
        let mut left_rc = RECT {
            left: rc.left + inset,
            top: foot_top + 1,
            right: rc.left + host_w / 2,
            bottom: rc_b - 2,
        };
        let mut count_wide: Vec<u16> = format!("{char_count} 字 · 自动保存")
            .encode_utf16()
            .collect();
        let _ = DrawTextW(
            hdc,
            &mut count_wide,
            &mut left_rc,
            DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_NOPREFIX | DT_END_ELLIPSIS,
        );

        let mut right_rc = RECT {
            left: rc.left + host_w / 2,
            top: foot_top + 1,
            right: rc_r - inset,
            bottom: rc_b - 2,
        };
        let mut right_wide: Vec<u16> = "Esc 完成 · Enter 续写待办".encode_utf16().collect();
        let _ = DrawTextW(
            hdc,
            &mut right_wide,
            &mut right_rc,
            DT_SINGLELINE | DT_VCENTER | DT_RIGHT | DT_NOPREFIX | DT_END_ELLIPSIS,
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
                post_commit_close_for_edit(hwnd);
                return LRESULT(0);
            }
            if !ime_composing(hwnd) && try_continue_todo(hwnd) {
                return LRESULT(0);
            }
        } else if vk == VK_ESCAPE.0 as u32 {
            post_commit_close_for_edit(hwnd);
            return LRESULT(0);
        }
    }
    let old = EDITOR.with(|cell| {
        cell.try_borrow().ok().and_then(|g| {
            g.as_ref()
                .filter(|s| s.edit == hwnd)
                .map(|s| s.old_edit_proc)
        })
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

unsafe fn post_commit_close_for_edit(edit: HWND) {
    let host = EDITOR.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().filter(|s| s.edit == edit).map(|s| s.host))
    });
    if let Some(host) = host {
        post_commit_close(host);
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
    match DesktopWidgetConfig::checklist_enter_op(&utf16, start_u32 as usize, end_u32 as usize) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_popup_pos_handles_normal_small_and_negative_monitors_without_panic() {
        // Normal 1920px wide monitor
        assert_eq!(clamp_popup_pos(500, 0, 1920, 420, 16), 500);
        assert_eq!(clamp_popup_pos(-100, 0, 1920, 420, 16), 16);
        assert_eq!(clamp_popup_pos(1800, 0, 1920, 420, 16), 1484);

        // Small / high-DPI monitor where work_end - size - margin < work_start + margin
        // Previously panicked with `min > max` inside `clamp`.
        assert_eq!(clamp_popup_pos(100, 0, 400, 420, 18), 18);
        assert_eq!(clamp_popup_pos(-50, 0, 300, 480, 24), 24);

        // Negative secondary monitor on the left
        assert_eq!(clamp_popup_pos(-2000, -1920, 0, 420, 16), -1904);
        assert_eq!(clamp_popup_pos(50, -1920, 0, 420, 16), -436);
        assert_eq!(clamp_popup_pos(-100, -400, 0, 480, 20), -380);
    }
}
