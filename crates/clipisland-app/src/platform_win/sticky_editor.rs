//! Seamless in-place Markdown editor for Sticky Note desktop cards.
//!
//! Because desktop widget cards are `WS_EX_LAYERED` (`UpdateLayeredWindow`) windows that cannot
//! host a painted `WS_CHILD` `EDIT` directly, double-clicking a Sticky Note card body (or clicking
//! its bottom-right「编辑」pill) mounts a frameless borderless `WS_POPUP` host strictly over the
//! card's exact body rectangle (`sticky_body_rect_local`), matching the card's background color,
//! text color, font size, DPI, and z-order (never forcing `HWND_TOPMOST` on desktop-layer cards).
//!
//! Features:
//! - 500 ms debounced live autosave to SQLite without churning version history
//! - Auto-sync leading `# Heading` as note/card title
//! - `Enter` auto-continuation for checklists (`- [ ] `), bullets (`- ` / `* `), and ordered lists
//! - `Ctrl+B` bold, `Ctrl+I` italic, `Ctrl+Shift+T` toggle checklist, `Esc` / `Ctrl+Enter` finish
//! - Silent commit & instant return to rendered Markdown on click-outside (`WA_INACTIVE`)

use crate::platform_win::widget_card_view::StickyFormatOp;
use crate::platform_win::{desktop_widgets, island_window, widget_card_view};
use clipisland_core::markdown::{
    cycle_heading_on_current_line, indent_current_line, insert_link_markdown, markdown_enter_op,
    toggle_bullet_on_current_line, toggle_todo_on_current_line, wrap_selection_markdown,
};
use clipisland_core::widgets::{
    hex_to_rgba, ChecklistEnterOp, DesktopWidgetConfig, DesktopWidgetsConfig, WidgetLayer,
    WIDGET_MAX_BODY_CHARS,
};
use std::cell::RefCell;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, FillRect, InvalidateRect,
    SetBkColor, SetTextColor, UpdateWindow, HBRUSH, HDC, HFONT, HGDIOBJ, PAINTSTRUCT,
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
    GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    GetClientRect, GetWindowLongPtrW, GetWindowRect, IsWindow, KillTimer, LoadCursorW, MoveWindow,
    PostMessageW, RegisterClassW, SendMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    SetWindowPos, SetWindowTextW, ShowWindow, ES_AUTOVSCROLL, ES_MULTILINE, ES_NOHIDESEL,
    ES_WANTRETURN, GWLP_WNDPROC, HMENU, HWND_TOP, HWND_TOPMOST, IDC_ARROW, MA_ACTIVATE,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_SHOW, WA_INACTIVE, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_ACTIVATE, WM_APP, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_NCDESTROY, WM_PAINT, WM_SETFONT, WM_TIMER,
    WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_TABSTOP,
    WS_VISIBLE, WS_VSCROLL,
};

const HOST_CLASS: PCWSTR = w!("ClipIslandStickyInPlaceHost");
const EDIT_ID: i32 = 1;
const EN_CHANGE_CODE: usize = 0x0300;
const WM_APP_COMMIT_CLOSE: u32 = WM_APP + 0x41;
const TIMER_AUTOSAVE: usize = 1;
const AUTOSAVE_DEBOUNCE_MS: u32 = 500;
const EM_SCROLLCARET: u32 = 0x00B7;

struct EditorState {
    host: HWND,
    edit: HWND,
    card_hwnd: HWND,
    card_id: String,
    note_id: String,
    initial_body: String,
    last_saved_body: String,
    version_recorded: bool,
    old_edit_proc: isize,
    font: HFONT,
    brush: HBRUSH,
    bg: COLORREF,
    fg: COLORREF,
    opening: bool,
}

thread_local! {
    static EDITOR: RefCell<Option<EditorState>> = const { RefCell::new(None) };
}

unsafe fn delete_gdi_resources(font: HFONT, brush: HBRUSH) {
    if !font.0.is_null() {
        let _ = DeleteObject(HGDIOBJ(font.0));
    }
    if !brush.0.is_null() {
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
}

/// Computes the exact screen-pixel rectangle `(dpi, x, y, w, h)` covering the card's Markdown body
/// area (`sticky_body_rect_local`), compensating for the layered card window's shadow margins.
unsafe fn compute_inplace_bounds(
    card: HWND,
    cfg: &DesktopWidgetConfig,
) -> (f32, i32, i32, i32, i32) {
    let dpi = GetDpiForWindow(card).max(96) as f32 / 96.0;
    let mut wr = RECT::default();
    let (card_left_px, card_top_px) = if GetWindowRect(card, &mut wr).is_ok() {
        (
            wr.left + (desktop_widgets::SHADOW_PAD_X * dpi).round() as i32,
            wr.top + (desktop_widgets::SHADOW_PAD_TOP * dpi).round() as i32,
        )
    } else {
        (cfg.x, cfg.y)
    };
    let (bl, bt, br, bb) = widget_card_view::sticky_body_rect_local(cfg);
    let x = card_left_px + (bl * dpi).round() as i32;
    let y = card_top_px + (bt * dpi).round() as i32;
    let w = ((br - bl) * dpi).round().max(64.0) as i32;
    let h = ((bb - bt) * dpi).round().max(28.0) as i32;
    (dpi, x, y, w, h)
}

/// Whether an in-place editor is currently open for `card`.
pub fn is_editing_for(card: HWND) -> bool {
    EDITOR.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().map(|s| s.card_hwnd == card))
            .unwrap_or(false)
    })
}

/// Synchronizes any active in-place editor against `widgets` BEFORE `desktop_widgets::sync`
/// borrows `MANAGER`. Returns `true` if committing a hidden/disabled card already triggered a
/// nested `desktop_widgets::sync` with the freshly saved body.
pub fn sync_before_widgets(widgets: &DesktopWidgetsConfig) -> bool {
    let active = EDITOR.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().map(|s| (s.card_hwnd, s.card_id.clone())))
    });
    let Some((card, card_id)) = active else {
        return false;
    };
    let Some(cfg) = widgets.all_cards().find(|w| w.id == card_id) else {
        discard_for_card(card);
        return false;
    };
    if !widgets.enabled || !cfg.visible || cfg.click_through || !cfg.kind.is_sticky_note() {
        if let Some(state) = take_matching(|s| s.card_hwnd == card) {
            return commit_state(state);
        }
        return false;
    }
    false
}

/// Commits any open in-place editor and closes its host window. Safe to call at any time.
pub fn finish_all() {
    let state = EDITOR.with(|cell| cell.try_borrow_mut().ok().and_then(|mut g| g.take()));
    if let Some(state) = state {
        let _ = commit_state(state);
    }
}

/// Commits and closes the in-place editor belonging to `card`, if open.
pub fn finish_for_card(card: HWND) {
    if let Some(state) = take_matching(|s| s.card_hwnd == card) {
        let _ = commit_state(state);
    }
}

unsafe fn restore_edit_wndproc(edit: HWND, old_edit_proc: isize) {
    if old_edit_proc != 0 && !edit.0.is_null() && IsWindow(edit).as_bool() {
        let _ = SetWindowLongPtrW(edit, GWLP_WNDPROC, old_edit_proc);
    }
}

fn discard_state(state: EditorState) {
    let card_hwnd = state.card_hwnd;
    unsafe {
        if !state.host.0.is_null() && IsWindow(state.host).as_bool() {
            let _ = KillTimer(state.host, TIMER_AUTOSAVE);
        }
        restore_edit_wndproc(state.edit, state.old_edit_proc);
        if !state.host.0.is_null() && IsWindow(state.host).as_bool() {
            let _ = DestroyWindow(state.host);
        }
        delete_gdi_resources(state.font, state.brush);
    }
    if unsafe { !card_hwnd.0.is_null() && IsWindow(card_hwnd).as_bool() } {
        desktop_widgets::redraw_card(card_hwnd);
    }
}

/// Discards the in-place editor belonging to `card` without saving.
pub fn discard_for_card(card: HWND) {
    if let Some(state) = take_matching(|s| s.card_hwnd == card) {
        discard_state(state);
    }
}

pub fn is_editing_note(note_id: &str) -> bool {
    EDITOR.with(|cell| cell.try_borrow().map_or(true, |editor| {
        editor.as_ref().is_some_and(|s| s.note_id == note_id)
    }))
}

/// Discards any open card editor targeting `note_id` without saving so restoring a
/// version, or toggling a todo from Settings is never overwritten by a stale close commit.
pub fn discard_for_note(note_id: &str) {
    if note_id.is_empty() {
        return;
    }
    if let Some(state) = take_matching(|s| !s.note_id.is_empty() && s.note_id == note_id) {
        discard_state(state);
    }
}

/// Appends `- [ ] ` at the end of the active in-place editor for `card` and restores focus to it
/// (triggered by clicking the card's bottom `＋ 待办` button while editing).
pub fn append_todo_for_card(card: HWND) {
    let handles = EDITOR.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().filter(|s| s.card_hwnd == card).map(|s| (s.host, s.edit)))
    });
    if let Some((host, edit)) = handles {
        unsafe {
            if !edit.0.is_null() && IsWindow(edit).as_bool() {
                insert_todo_at_end(edit);
                if !host.0.is_null() && IsWindow(host).as_bool() {
                    let _ = SetTimer(host, TIMER_AUTOSAVE, AUTOSAVE_DEBOUNCE_MS, None);
                }
            }
        }
    }
}

/// Applies a rich-text formatting toolbar operation to the active in-place editor for `card`,
/// keeping keyboard focus intact and arming live autosave.
pub fn apply_format_for_card(card: HWND, op: StickyFormatOp) {
    let handles = EDITOR.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().filter(|s| s.card_hwnd == card).map(|s| (s.host, s.edit)))
    });
    if let Some((host, edit)) = handles {
        unsafe {
            if !edit.0.is_null() && IsWindow(edit).as_bool() {
                apply_format_op(edit, op);
                if !host.0.is_null() && IsWindow(host).as_bool() {
                    let _ = SetTimer(host, TIMER_AUTOSAVE, AUTOSAVE_DEBOUNCE_MS, None);
                }
            }
        }
    }
}

/// Live-recolors the active in-place editor overlay when the user clicks a quick color swatch dot
/// on the card's bottom bar, without closing the editor or losing cursor position.
pub fn update_colors_for_card(card: HWND, bg_hex: &str, text_hex: &str) {
    let bg_f = hex_to_rgba(bg_hex, [0.08, 0.08, 0.09], 1.0);
    let fg_f = hex_to_rgba(text_hex, [0.95, 0.95, 0.96], 1.0);
    let dark = 0.299 * bg_f[0] + 0.587 * bg_f[1] + 0.114 * bg_f[2] < 0.54;
    let bg = rgb_to_colorref([bg_f[0], bg_f[1], bg_f[2]]);
    let fg = rgb_to_colorref([fg_f[0], fg_f[1], fg_f[2]]);
    unsafe {
        let new_brush = CreateSolidBrush(bg);
        if new_brush.0.is_null() {
            return;
        }
        let updated = EDITOR.with(|cell| {
            let Ok(mut guard) = cell.try_borrow_mut() else {
                return None;
            };
            let s = guard.as_mut().filter(|s| s.card_hwnd == card)?;
            let old_brush = s.brush;
            s.brush = new_brush;
            s.bg = bg;
            s.fg = fg;
            Some((s.host, s.edit, old_brush))
        });
        match updated {
            Some((host, edit, old_brush)) => {
                if !old_brush.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(old_brush.0));
                }
                if !edit.0.is_null() && IsWindow(edit).as_bool() {
                    let _ = SetWindowTheme(
                        edit,
                        if dark {
                            w!("DarkMode_Explorer")
                        } else {
                            w!("Explorer")
                        },
                        PCWSTR::null(),
                    );
                    let _ = InvalidateRect(edit, None, true);
                    let _ = SetFocus(edit);
                }
                if !host.0.is_null() && IsWindow(host).as_bool() {
                    let _ = InvalidateRect(host, None, true);
                }
            }
            None => {
                let _ = DeleteObject(HGDIOBJ(new_brush.0));
            }
        }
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
        if !state.host.0.is_null() && IsWindow(state.host).as_bool() {
            let _ = KillTimer(state.host, TIMER_AUTOSAVE);
        }
        restore_edit_wndproc(state.edit, state.old_edit_proc);
        if !state.edit.0.is_null() && IsWindow(state.edit).as_bool() {
            read_edit_text(state.edit)
        } else {
            String::new()
        }
    };
    let cleaned = DesktopWidgetConfig::clean_edited_body(&text);
    let card_hwnd = state.card_hwnd;
    let card_id = state.card_id;
    let note_id = state.note_id;
    let unchanged = cleaned == state.initial_body && !state.version_recorded;
    let record_version = !state.version_recorded;

    unsafe {
        if !state.host.0.is_null() && IsWindow(state.host).as_bool() {
            let _ = DestroyWindow(state.host);
        }
        delete_gdi_resources(state.font, state.brush);
    }

    let card_alive = unsafe { !card_hwnd.0.is_null() && IsWindow(card_hwnd).as_bool() };
    if !card_alive {
        return false;
    }
    if unchanged {
        desktop_widgets::redraw_card(card_hwnd);
        return true;
    }
    let ok = island_window::commit_sticky_card_edit(&card_id, &note_id, cleaned, record_version);
    if !ok {
        island_window::resync_desktop_widgets();
        show_save_error("保存便签内容失败：无法写入配置，请重试。");
    } else {
        desktop_widgets::redraw_card(card_hwnd);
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

fn rgb_to_colorref(rgb: [f32; 3]) -> COLORREF {
    let r = (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u32;
    COLORREF(r | (g << 8) | (b << 16))
}

/// Opens (or refocuses) the seamless in-place editor directly inside `card`'s body area.
pub fn open_for_card(card: HWND, cfg: &DesktopWidgetConfig) -> bool {
    if !cfg.kind.is_sticky_note() {
        return false;
    }
    unsafe {
        let existing = EDITOR.with(|cell| {
            cell.try_borrow().ok().and_then(|g| {
                g.as_ref()
                    .filter(|s| s.card_hwnd == card)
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

        let (dpi, x, y, w, h) = compute_inplace_bounds(card, cfg);
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(host_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: HOST_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let bg_f = hex_to_rgba(&cfg.bg_color, [0.08, 0.08, 0.09], 1.0);
        let fg_f = hex_to_rgba(&cfg.text_color, [0.95, 0.95, 0.96], 1.0);
        let dark = 0.299 * bg_f[0] + 0.587 * bg_f[1] + 0.114 * bg_f[2] < 0.54;
        let bg = rgb_to_colorref([bg_f[0], bg_f[1], bg_f[2]]);
        let fg = rgb_to_colorref([fg_f[0], fg_f[1], fg_f[2]]);

        let body_pt = cfg.body_size.clamp(12.0, 22.0);
        let font = CreateFontW(
            -((body_pt * dpi).round().max(12.0) as i32),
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
        if font.0.is_null() || brush.0.is_null() {
            delete_gdi_resources(font, brush);
            return false;
        }

        let is_topmost = cfg.layer == WidgetLayer::TopMost;
        let ex_style: WINDOW_EX_STYLE = if is_topmost {
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST
        } else {
            WS_EX_TOOLWINDOW
        };
        let host = match CreateWindowExW(
            ex_style,
            HOST_CLASS,
            w!(""),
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
                delete_gdi_resources(font, brush);
                return false;
            }
        };

        let normalized_body = DesktopWidgetConfig::normalize_body_newlines(&cfg.body);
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
            w,
            h,
            host,
            HMENU(EDIT_ID as isize as *mut core::ffi::c_void),
            hinst,
            None,
        )
        .unwrap_or_default();
        if edit.is_invalid() {
            let _ = DestroyWindow(host);
            delete_gdi_resources(font, brush);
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

        let initial_clean = DesktopWidgetConfig::clean_edited_body(&normalized_body);
        let inserted = EDITOR.with(|cell| {
            let Ok(mut guard) = cell.try_borrow_mut() else {
                return false;
            };
            *guard = Some(EditorState {
                host,
                edit,
                card_hwnd: card,
                card_id: cfg.id.clone(),
                note_id: cfg.note_id.clone(),
                initial_body: initial_clean.clone(),
                last_saved_body: initial_clean,
                version_recorded: false,
                old_edit_proc,
                font,
                brush,
                bg,
                fg,
                opening: true,
            });
            true
        });
        if !inserted {
            let _ = DestroyWindow(host);
            delete_gdi_resources(font, brush);
            return false;
        }

        let subclass_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
            edit_subclass_proc;
        let _ = SetWindowLongPtrW(edit, GWLP_WNDPROC, subclass_proc as usize as isize);
        let _ = MoveWindow(edit, 0, 0, w, h, true);

        // Redraw card first so its rendered Markdown clears out and bottom button shows "完成".
        desktop_widgets::redraw_card(card);

        let _ = ShowWindow(host, SW_SHOW);
        let z_after = if is_topmost { HWND_TOPMOST } else { HWND_TOP };
        let _ = SetWindowPos(host, z_after, x, y, w, h, SWP_SHOWWINDOW | SWP_NOACTIVATE);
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
}

unsafe fn post_commit_close(host: HWND) {
    if !host.0.is_null() && IsWindow(host).as_bool() {
        let _ = PostMessageW(host, WM_APP_COMMIT_CLOSE, WPARAM(0), LPARAM(0));
    }
}

unsafe fn flush_live_autosave(host: HWND) {
    let info = EDITOR.with(|cell| {
        cell.try_borrow().ok().and_then(|g| {
            g.as_ref().filter(|s| s.host == host).map(|s| {
                (
                    s.edit,
                    s.card_id.clone(),
                    s.note_id.clone(),
                    s.last_saved_body.clone(),
                    s.version_recorded,
                )
            })
        })
    });
    let Some((edit, card_id, note_id, last_saved_body, version_recorded)) = info else {
        return;
    };
    if edit.0.is_null() || !IsWindow(edit).as_bool() {
        return;
    }
    let cleaned = DesktopWidgetConfig::clean_edited_body(&read_edit_text(edit));
    if cleaned == last_saved_body {
        return;
    }
    let ok = island_window::save_sticky_card_live(
        &card_id,
        &note_id,
        cleaned.clone(),
        !version_recorded,
    );
    if ok {
        EDITOR.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(s) = guard.as_mut().filter(|s| s.host == host) {
                    s.last_saved_body = cleaned;
                    s.version_recorded = true;
                }
            }
        });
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
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let brush = EDITOR.with(|cell| {
                cell.try_borrow()
                    .ok()
                    .and_then(|g| g.as_ref().filter(|s| s.host == hwnd).map(|s| s.brush))
            });
            if let Some(brush) = brush {
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let _ = FillRect(hdc, &rc, brush);
            }
            let _ = EndPaint(hwnd, &ps);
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
                let _ = SetTimer(hwnd, TIMER_AUTOSAVE, AUTOSAVE_DEBOUNCE_MS, None);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_AUTOSAVE {
                let _ = KillTimer(hwnd, TIMER_AUTOSAVE);
                flush_live_autosave(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let edit_hwnd = EDITOR.with(|cell| {
                cell.try_borrow()
                    .ok()
                    .and_then(|g| g.as_ref().filter(|s| s.host == hwnd).map(|s| s.edit))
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
                let activating = HWND(lparam.0 as *mut core::ffi::c_void);
                let ready = EDITOR.with(|cell| {
                    cell.try_borrow()
                        .ok()
                        .and_then(|guard| {
                            guard
                                .as_ref()
                                .filter(|s| s.host == hwnd)
                                .map(|s| !s.opening && activating != s.card_hwnd)
                        })
                        .unwrap_or(false)
                });
                if ready {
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
                let _ = KillTimer(hwnd, TIMER_AUTOSAVE);
                restore_edit_wndproc(state.edit, state.old_edit_proc);
                delete_gdi_resources(state.font, state.brush);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn finish_host(host: HWND) {
    if let Some(state) = take_matching(|s| s.host == host) {
        let _ = commit_state(state);
    }
}

unsafe extern "system" fn edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_KEYDOWN {
        match handle_rich_keydown(hwnd, wparam.0 as u32) {
            RichKeyAction::Commit => {
                post_commit_close_for_edit(hwnd);
                return LRESULT(0);
            }
            RichKeyAction::Consumed => return LRESULT(0),
            RichKeyAction::PassThrough => {}
        }
    } else if msg == WM_CHAR && should_swallow_rich_char(wparam.0) {
        return LRESULT(0);
    }
    let old = EDITOR.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().filter(|s| s.edit == hwnd).map(|s| s.old_edit_proc))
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

// ---------------------------------------------------------------------------
// Shared Win32 EDIT helpers (reused by Settings → Notes in-place editor)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RichKeyAction {
    Commit,
    Consumed,
    PassThrough,
}

/// Shared keyboard shortcut handler for Markdown/rich-text `EDIT` controls:
/// `Ctrl+Enter`/`Esc` commit, `Enter` list continuation, `Tab`/`Shift+Tab` 2-space indent,
/// `Ctrl+B` bold, `Ctrl+I` italic, `Ctrl+Shift+X` strike, `Ctrl+E` code, `Ctrl+K` link,
/// `Ctrl+Shift+T` checklist toggle.
pub(crate) unsafe fn handle_rich_keydown(edit: HWND, vk: u32) -> RichKeyAction {
    let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
    let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
    if vk == VK_RETURN.0 as u32 {
        if ctrl {
            return RichKeyAction::Commit;
        }
        if !ime_composing(edit) && try_continue_markdown_list(edit) {
            return RichKeyAction::Consumed;
        }
        return RichKeyAction::PassThrough;
    }
    if vk == VK_ESCAPE.0 as u32 {
        return RichKeyAction::Commit;
    }
    if vk == VK_TAB.0 as u32 && !ctrl && !ime_composing(edit) {
        apply_indent_shortcut(edit, shift);
        return RichKeyAction::Consumed;
    }
    if ctrl && !ime_composing(edit) {
        if vk == b'B' as u32 && !shift {
            apply_format_op(edit, StickyFormatOp::Bold);
            return RichKeyAction::Consumed;
        } else if vk == b'I' as u32 && !shift {
            apply_format_op(edit, StickyFormatOp::Italic);
            return RichKeyAction::Consumed;
        } else if vk == b'X' as u32 && shift {
            apply_format_op(edit, StickyFormatOp::Strike);
            return RichKeyAction::Consumed;
        } else if vk == b'E' as u32 && !shift {
            apply_format_op(edit, StickyFormatOp::Code);
            return RichKeyAction::Consumed;
        } else if vk == b'K' as u32 && !shift {
            apply_format_op(edit, StickyFormatOp::Link);
            return RichKeyAction::Consumed;
        } else if vk == b'T' as u32 && shift {
            apply_format_op(edit, StickyFormatOp::Todo);
            return RichKeyAction::Consumed;
        }
    }
    RichKeyAction::PassThrough
}

/// Swallows control characters emitted by intercepted rich-text shortcuts and Tab (`0x09`).
pub(crate) unsafe fn should_swallow_rich_char(ch: usize) -> bool {
    if ch == 0x09 {
        return true;
    }
    let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
    ctrl && matches!(ch, 0x02 | 0x05 | 0x0B | 0x14 | 0x18)
}

pub(crate) unsafe fn apply_format_op(edit: HWND, op: StickyFormatOp) {
    match op {
        StickyFormatOp::Bold => apply_wrap_shortcut(edit, "**"),
        StickyFormatOp::Italic => apply_wrap_shortcut(edit, "*"),
        StickyFormatOp::Strike => apply_wrap_shortcut(edit, "~~"),
        StickyFormatOp::Heading => apply_cycle_heading_shortcut(edit),
        StickyFormatOp::Bullet => apply_toggle_bullet_shortcut(edit),
        StickyFormatOp::Todo => apply_toggle_todo_shortcut(edit),
        StickyFormatOp::Code => apply_wrap_shortcut(edit, "`"),
        StickyFormatOp::Link => apply_insert_link_shortcut(edit),
    }
}

pub(crate) unsafe fn read_edit_text(edit: HWND) -> String {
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

pub(crate) unsafe fn replace_edit_all_undoable(
    edit: HWND,
    new_text: &str,
    sel_start_u16: usize,
    sel_end_u16: usize,
) {
    let wide: Vec<u16> = new_text.encode_utf16().chain(Some(0)).collect();
    let _ = SendMessageW(edit, EM_SETSEL, WPARAM(0), LPARAM(-1));
    let _ = SendMessageW(
        edit,
        EM_REPLACESEL,
        WPARAM(1),
        LPARAM(wide.as_ptr() as isize),
    );
    let max_u16 = wide.len().saturating_sub(1);
    let s = sel_start_u16.min(max_u16);
    let e = sel_end_u16.min(max_u16);
    let _ = SendMessageW(edit, EM_SETSEL, WPARAM(s), LPARAM(e as isize));
    let _ = SendMessageW(edit, EM_SCROLLCARET, WPARAM(0), LPARAM(0));
}

pub(crate) unsafe fn insert_todo_at_end(edit: HWND) {
    let cur = read_edit_text(edit);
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
    let _ = SendMessageW(edit, EM_SCROLLCARET, WPARAM(0), LPARAM(0));
    let _ = SetFocus(edit);
}

pub(crate) unsafe fn apply_wrap_shortcut(edit: HWND, marker: &str) {
    let text = read_edit_text(edit);
    let mut start_u32: u32 = 0;
    let mut end_u32: u32 = 0;
    let _ = SendMessageW(
        edit,
        EM_GETSEL,
        WPARAM(&mut start_u32 as *mut u32 as usize),
        LPARAM(&mut end_u32 as *mut u32 as isize),
    );
    let (next, ns, ne) = wrap_selection_markdown(&text, start_u32 as usize, end_u32 as usize, marker);
    replace_edit_all_undoable(edit, &next, ns, ne);
    let _ = SetFocus(edit);
}

pub(crate) unsafe fn apply_toggle_todo_shortcut(edit: HWND) {
    let text = read_edit_text(edit);
    let mut start_u32: u32 = 0;
    let mut end_u32: u32 = 0;
    let _ = SendMessageW(
        edit,
        EM_GETSEL,
        WPARAM(&mut start_u32 as *mut u32 as usize),
        LPARAM(&mut end_u32 as *mut u32 as isize),
    );
    let (next, nc) = toggle_todo_on_current_line(&text, start_u32 as usize);
    replace_edit_all_undoable(edit, &next, nc, nc);
    let _ = SetFocus(edit);
}

pub(crate) unsafe fn apply_toggle_bullet_shortcut(edit: HWND) {
    let text = read_edit_text(edit);
    let mut start_u32: u32 = 0;
    let mut end_u32: u32 = 0;
    let _ = SendMessageW(
        edit,
        EM_GETSEL,
        WPARAM(&mut start_u32 as *mut u32 as usize),
        LPARAM(&mut end_u32 as *mut u32 as isize),
    );
    let (next, nc) = toggle_bullet_on_current_line(&text, start_u32 as usize);
    replace_edit_all_undoable(edit, &next, nc, nc);
    let _ = SetFocus(edit);
}

pub(crate) unsafe fn apply_cycle_heading_shortcut(edit: HWND) {
    let text = read_edit_text(edit);
    let mut start_u32: u32 = 0;
    let mut end_u32: u32 = 0;
    let _ = SendMessageW(
        edit,
        EM_GETSEL,
        WPARAM(&mut start_u32 as *mut u32 as usize),
        LPARAM(&mut end_u32 as *mut u32 as isize),
    );
    let (next, nc) = cycle_heading_on_current_line(&text, start_u32 as usize);
    replace_edit_all_undoable(edit, &next, nc, nc);
    let _ = SetFocus(edit);
}

pub(crate) unsafe fn apply_insert_link_shortcut(edit: HWND) {
    let text = read_edit_text(edit);
    let mut start_u32: u32 = 0;
    let mut end_u32: u32 = 0;
    let _ = SendMessageW(
        edit,
        EM_GETSEL,
        WPARAM(&mut start_u32 as *mut u32 as usize),
        LPARAM(&mut end_u32 as *mut u32 as isize),
    );
    let (next, ns, ne) = insert_link_markdown(&text, start_u32 as usize, end_u32 as usize);
    replace_edit_all_undoable(edit, &next, ns, ne);
    let _ = SetFocus(edit);
}

pub(crate) unsafe fn apply_indent_shortcut(edit: HWND, outdent: bool) {
    let text = read_edit_text(edit);
    let mut start_u32: u32 = 0;
    let mut end_u32: u32 = 0;
    let _ = SendMessageW(
        edit,
        EM_GETSEL,
        WPARAM(&mut start_u32 as *mut u32 as usize),
        LPARAM(&mut end_u32 as *mut u32 as isize),
    );
    let (next, nc) = indent_current_line(&text, start_u32 as usize, outdent);
    if next != text {
        replace_edit_all_undoable(edit, &next, nc, nc);
    }
    let _ = SetFocus(edit);
}

pub(crate) unsafe fn ime_composing(edit: HWND) -> bool {
    let himc = ImmGetContext(edit);
    if himc.0.is_null() {
        return false;
    }
    let len = ImmGetCompositionStringW(himc, GCS_COMPSTR, None, 0);
    let _ = ImmReleaseContext(edit, himc);
    len > 0
}

/// Pressing Enter at the end of any checklist (`- [ ] `), unordered bullet (`- `, `* `), or
/// ordered list (`1. `) line inserts an undoable continuation, or clears an empty prefix.
pub(crate) unsafe fn try_continue_markdown_list(edit: HWND) -> bool {
    let text = read_edit_text(edit);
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
    match markdown_enter_op(&utf16, start_u32 as usize, end_u32 as usize) {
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
