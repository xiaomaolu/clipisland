//! A small native capture/picker surface. No note is created until the user commits.
use super::{sync_notes_view_if_open, trigger_pill_toast, unified, ClipIslandEngine, APP};
use crate::platform_win::{dwm, sticky_editor};
use clipisland_core::notes::{self, Note, NoteFilter};
use std::cell::Cell;
use windows::core::{w, PCWSTR};
use windows::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::{DRAWITEMSTRUCT, EM_SETLIMITTEXT, EM_SETRECT, ODS_SELECTED},
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::{
            GetKeyState, SetFocus, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP,
        },
        WindowsAndMessaging::*,
    },
};

fn remembered_path(engine: &ClipIslandEngine) -> std::path::PathBuf {
    engine
        .config()
        .resolve_data_dir()
        .join("note_append_target")
}

pub(super) fn remember_target(engine: &ClipIslandEngine, id: &str) {
    // A preference, not a note backup. Never persist the title or clipboard payload.
    let _ = std::fs::write(remembered_path(engine), id);
}

pub(super) fn append_target(engine: &ClipIslandEngine) -> Option<(String, String)> {
    let active = |id: String| {
        engine
            .get_note(&id)
            .ok()
            .flatten()
            .filter(|n| n.deleted_at.is_none())
    };
    let n = std::fs::read_to_string(remembered_path(engine))
        .ok()
        .and_then(active)
        .or_else(|| engine.latest_note_id().ok().flatten().and_then(active))?;
    Some((n.id.clone(), n.display_title()))
}

fn draft_body(text: &str, todo: bool) -> Result<String, String> {
    let text = if todo {
        notes::split_lines_to_todos(text)
    } else {
        text.replace("\r\n", "\n")
    };
    if text.trim().is_empty() {
        return Err("请先输入内容".into());
    }
    if text.chars().nth(notes::NOTE_MAX_BODY_CHARS).is_some() {
        return Err(format!(
            "内容超过 {} 字，请分开保存",
            notes::NOTE_MAX_BODY_CHARS
        ));
    }
    Ok(text)
}

pub(super) fn show() {
    let mut edit_after = None;
    run(None, |text, todo, full| {
        let body = draft_body(text, todo)?;
        APP.with(|slot| {
            let mut guard = slot.borrow_mut();
            let rt = guard.as_mut().ok_or("应用已关闭")?;
            let note = rt
                .engine
                .create_note("", &body, None)
                .map_err(|_| "保存失败，请检查存储空间后重试")?;
            sync_notes_view_if_open(rt, None);
            if unified::active(rt) {
                unified::refresh(rt);
            }
            if full {
                edit_after = Some(note.id);
            } else {
                trigger_pill_toast(
                    rt,
                    if todo {
                        "待办已保存"
                    } else {
                        "便签已保存"
                    },
                );
            }
            Ok(())
        })
    });
    if let Some(id) = edit_after {
        unified::open_note(&id, true);
    }
}

pub(super) fn pick_target() -> Option<String> {
    // Engine order is pinned first, then most recently modified.
    let notes = APP.with(|slot| {
        slot.borrow()
            .as_ref()?
            .engine
            .list_notes(NoteFilter::All, "")
            .ok()
    })?;
    let mut target = None;
    run(Some(&notes), |id, _, _| {
        target = Some(id.to_owned());
        Ok(())
    });
    target
}

const CLASS: PCWSTR = w!("ClipIslandQuickCapture");
const EDIT: usize = 101;
const LIST: usize = 102;
const TODO: usize = 103;
const FULL: usize = 104;
const CANCEL: usize = 105;
const SAVE: usize = 106;
const ACTION: u32 = WM_APP + 21;

thread_local! {
    static OPEN: Cell<bool> = const { Cell::new(false) };
    static DARK: Cell<bool> = const { Cell::new(false) };
}

fn color(light: u32, dark: u32) -> COLORREF {
    COLORREF(if DARK.get() { dark } else { light })
}

unsafe fn paint_button(item: &DRAWITEMSTRUCT) {
    let dc = item.hDC;
    let mut rc = item.rcItem;
    let id = item.CtlID as usize;
    let pressed = item.itemState.0 & ODS_SELECTED.0 != 0;
    let bg = if id == SAVE {
        COLORREF(if pressed { 0xb7501a } else { 0xe87020 })
    } else if pressed {
        color(0xdedede, 0x454545)
    } else {
        color(0xf2f2f2, 0x343230)
    };
    let brush = GetStockObject(DC_BRUSH);
    let _ = SetDCBrushColor(dc, color(0xffffff, 0x1d1c1b));
    let _ = FillRect(dc, &rc, HBRUSH(brush.0));
    let old_brush = SelectObject(dc, brush);
    let old_pen = SelectObject(dc, GetStockObject(NULL_PEN));
    let _ = SetDCBrushColor(dc, bg);
    let diameter = (rc.bottom - rc.top) / 2;
    let _ = RoundRect(dc, rc.left, rc.top, rc.right, rc.bottom, diameter, diameter);
    let _ = SelectObject(dc, old_pen);
    let _ = SelectObject(dc, old_brush);
    let _ = SetBkMode(dc, TRANSPARENT);
    let _ = SetTextColor(
        dc,
        if id == SAVE {
            COLORREF(0xffffff)
        } else {
            color(0x222222, 0xf5f5f5)
        },
    );
    let mut buf = [0; 64];
    let n = GetWindowTextW(item.hwndItem, &mut buf).max(0) as usize;
    DrawTextW(
        dc,
        &mut buf[..n],
        &mut rc,
        DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX,
    );
    if item.itemState.0 & windows::Win32::UI::Controls::ODS_FOCUS.0 != 0 {
        let _ = DrawFocusRect(dc, &rc);
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CLOSE => {
            let _ = PostMessageW(hwnd, ACTION, WPARAM(CANCEL), LPARAM(0));
        }
        WM_COMMAND => {
            let id = wp.0 & 0xffff;
            let code = wp.0 >> 16;
            if (id == EDIT && code == EN_CHANGE as usize)
                || ((TODO..=SAVE).contains(&id) && code == 0)
            {
                let _ = PostMessageW(hwnd, ACTION, WPARAM(id), LPARAM(0));
            } else if id == LIST && code == LBN_DBLCLK as usize {
                let _ = PostMessageW(hwnd, ACTION, WPARAM(SAVE), LPARAM(0));
            }
        }
        WM_DRAWITEM if lp.0 != 0 => paint_button(&*(lp.0 as *const DRAWITEMSTRUCT)),
        WM_ERASEBKGND | WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let dc = HDC(wp.0 as _);
            let bg = if msg == WM_CTLCOLOREDIT || msg == WM_CTLCOLORLISTBOX {
                color(0xf8f8f8, 0x282624)
            } else {
                color(0xffffff, 0x1d1c1b)
            };
            let _ = SetBkColor(dc, bg);
            let _ = SetTextColor(dc, color(0x222222, 0xf5f5f5));
            let _ = SetDCBrushColor(dc, bg);
            let brush = GetStockObject(DC_BRUSH);
            if msg != WM_ERASEBKGND {
                return LRESULT(brush.0 as isize);
            }
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let _ = FillRect(dc, &rc, HBRUSH(brush.0));
            return LRESULT(1);
        }
        WM_LBUTTONDOWN => return SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as _), lp),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

struct Host(HWND, HFONT);
impl Drop for Host {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
            let _ = DeleteObject(self.1);
        }
    }
}

unsafe fn build(owner: HWND, pick: bool) -> windows::core::Result<(Host, HWND, HWND, HWND)> {
    let instance = GetModuleHandleW(None)?;
    let _ = RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(proc),
        hInstance: instance.into(),
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        lpszClassName: CLASS,
        ..Default::default()
    });
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as _,
        ..Default::default()
    };
    GetMonitorInfoW(monitor, &mut mi).ok()?;
    let mut dx = 96;
    let mut dy = 96;
    let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
    let r = mi.rcWork;
    let h = if pick { 354 } else { 218 };
    let scale = (dx as f32 / 96.)
        .min((r.right - r.left) as f32 / 460.)
        .min((r.bottom - r.top) as f32 / (h + 20) as f32);
    let px = |v: i32| (v as f32 * scale).round() as i32;
    let title = if pick {
        w!("追加到便签  ·  搜索标题或正文")
    } else {
        w!("快速记录")
    };
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_CONTROLPARENT,
        CLASS,
        title,
        WS_POPUP | WS_CLIPCHILDREN | WS_BORDER,
        (r.left + r.right - px(440)) / 2,
        (r.top + r.bottom - px(h)) / 2,
        px(440),
        px(h),
        owner,
        None,
        instance,
        None,
    )?;
    dwm::apply_window_material(hwnd, DARK.get(), false);
    let font = CreateFontW(
        -px(14),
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
    let host = Host(hwnd, font);
    let child = |id: usize,
                 class: PCWSTR,
                 text: PCWSTR,
                 style: i32,
                 x,
                 y,
                 w,
                 h|
     -> windows::core::Result<HWND> {
        let child = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            text,
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style as u32),
            px(x),
            px(y),
            px(w),
            px(h),
            hwnd,
            HMENU(id as _),
            instance,
            None,
        )?;
        SendMessageW(child, WM_SETFONT, WPARAM(font.0 as _), LPARAM(0));
        Ok(child)
    };
    child(0, w!("STATIC"), title, 0, 18, 13, 400, 24)?;
    let tab = WS_TABSTOP.0 as i32;
    let edit_style = if pick {
        ES_AUTOHSCROLL
    } else {
        ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL
    };
    let edit = child(
        EDIT,
        w!("EDIT"),
        w!(""),
        tab | edit_style,
        18,
        44,
        402,
        if pick { 27 } else { 112 },
    )?;
    if !pick {
        let inset = RECT {
            left: px(10),
            top: px(8),
            right: px(392),
            bottom: px(106),
        };
        SendMessageW(edit, EM_SETRECT, WPARAM(0), LPARAM(&inset as *const _ as _));
    }
    // Never truncate a paste to the note size; check the final converted text on Save.
    SendMessageW(
        edit,
        EM_SETLIMITTEXT,
        WPARAM(if pick { 512 } else { 0 }),
        LPARAM(0),
    );
    let button = |id, text, x, width| {
        child(
            id,
            w!("BUTTON"),
            text,
            tab | BS_OWNERDRAW,
            x,
            h - 48,
            width,
            32,
        )
    };
    let (list, toggle) = if pick {
        let list = child(
            LIST,
            w!("LISTBOX"),
            w!(""),
            tab | LBS_NOTIFY | LBS_NOINTEGRALHEIGHT | WS_VSCROLL.0 as i32,
            18,
            78,
            402,
            214,
        )?;
        SendMessageW(list, LB_SETITEMHEIGHT, WPARAM(0), LPARAM(px(30) as _));
        (list, HWND::default())
    } else {
        let toggle = button(TODO, w!("□ 待办"), 18, 72)?;
        button(FULL, w!("完整编辑"), 98, 82)?;
        (HWND::default(), toggle)
    };
    button(CANCEL, w!("取消"), 192, 68)?;
    button(
        SAVE,
        if pick {
            w!("追加")
        } else {
            w!("保存   Ctrl+Enter")
        },
        268,
        152,
    )?;
    Ok((host, edit, list, toggle))
}

unsafe fn filter(list: HWND, notes: &[Note], query: &str) {
    SendMessageW(list, WM_SETREDRAW, WPARAM(0), LPARAM(0));
    SendMessageW(list, LB_RESETCONTENT, WPARAM(0), LPARAM(0));
    for (index, n) in notes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.matches_query(query))
    {
        let prefix = if n.pinned { "置顶" } else { "最近" };
        let title = n.display_title();
        let subtitle = n.list_subtitle(&title, 28);
        let label = if subtitle.is_empty() {
            format!("  {prefix}    {title}")
        } else {
            format!("  {prefix}    {title}  ·  {subtitle}")
        };
        let label: Vec<_> = label.encode_utf16().chain(Some(0)).collect();
        let pos = SendMessageW(list, LB_ADDSTRING, WPARAM(0), LPARAM(label.as_ptr() as _));
        if pos.0 >= 0 {
            SendMessageW(list, LB_SETITEMDATA, WPARAM(pos.0 as _), LPARAM(index as _));
        }
    }
    SendMessageW(list, LB_SETCURSEL, WPARAM(0), LPARAM(0));
    SendMessageW(list, WM_SETREDRAW, WPARAM(1), LPARAM(0));
    let _ = InvalidateRect(list, None, true);
}

fn run(notes: Option<&[Note]>, mut submit: impl FnMut(&str, bool, bool) -> Result<(), String>) {
    if OPEN.replace(true) {
        return;
    }
    let context = APP.with(|slot| {
        let mut guard = slot.borrow_mut();
        let rt = guard.as_mut()?;
        DARK.set(rt.ui.dark_mode);
        let was_active = std::mem::replace(&mut rt.popup_menu_active, true);
        Some((rt.hwnd, was_active))
    });
    if let Some((owner, was_active)) = context {
        unsafe {
            let previous = GetForegroundWindow();
            if let Ok((host, edit, list, toggle)) = build(owner, notes.is_some()) {
                let hwnd = host.0;
                let mut todo = false;
                if let Some(notes) = notes {
                    filter(list, notes, "");
                }
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(edit);
                let mut msg = MSG::default();
                while IsWindow(hwnd).as_bool() {
                    let status = GetMessageW(&mut msg, None, 0, 0).0;
                    if status <= 0 {
                        if status == 0 {
                            PostQuitMessage(msg.wParam.0 as _);
                        }
                        break;
                    }
                    let in_dialog = msg.hwnd == hwnd || IsChild(hwnd, msg.hwnd).as_bool();
                    let action = if msg.hwnd == hwnd && msg.message == ACTION {
                        msg.wParam.0
                    } else if in_dialog
                        && msg.message == WM_KEYDOWN
                        && !sticky_editor::ime_composing(edit)
                    {
                        let key = msg.wParam.0 as u16;
                        if key == VK_ESCAPE.0 {
                            CANCEL
                        } else if key == VK_RETURN.0
                            && (msg.hwnd == edit || msg.hwnd == list)
                            && (notes.is_some() || GetKeyState(VK_CONTROL.0 as _) < 0)
                        {
                            SAVE
                        } else if notes.is_some()
                            && msg.hwnd == edit
                            && (key == VK_UP.0 || key == VK_DOWN.0)
                        {
                            SendMessageW(list, WM_KEYDOWN, msg.wParam, msg.lParam);
                            continue;
                        } else {
                            0
                        }
                    } else {
                        0
                    };
                    match action {
                        CANCEL => {
                            if notes.is_some()
                                || sticky_editor::read_edit_text(edit).trim().is_empty()
                                || MessageBoxW(
                                    hwnd,
                                    w!("放弃未保存的内容？"),
                                    w!("快速记录"),
                                    MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
                                ) == IDYES
                            {
                                break;
                            }
                        }
                        TODO => {
                            todo = !todo;
                            let _ = SetWindowTextW(
                                toggle,
                                if todo {
                                    w!("✓ 待办")
                                } else {
                                    w!("□ 待办")
                                },
                            );
                            let _ = SetFocus(edit);
                        }
                        EDIT => {
                            if let Some(notes) = notes {
                                filter(list, notes, &sticky_editor::read_edit_text(edit));
                            }
                        }
                        FULL | SAVE => {
                            let content = if let Some(notes) = notes {
                                let pos = SendMessageW(list, LB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
                                if pos < 0 {
                                    continue;
                                }
                                let idx =
                                    SendMessageW(list, LB_GETITEMDATA, WPARAM(pos as _), LPARAM(0))
                                        .0;
                                let Some(n) = notes.get(idx as usize) else {
                                    continue;
                                };
                                n.id.clone()
                            } else {
                                sticky_editor::read_edit_text(edit)
                            };
                            match submit(&content, todo, action == FULL) {
                                Ok(()) => break,
                                Err(msg) => {
                                    let text: Vec<_> = msg.encode_utf16().chain(Some(0)).collect();
                                    MessageBoxW(
                                        hwnd,
                                        PCWSTR(text.as_ptr()),
                                        w!("快速记录"),
                                        MB_OK | MB_ICONWARNING,
                                    );
                                    let _ = SetFocus(edit);
                                }
                            }
                        }
                        _ => {
                            if in_dialog && IsDialogMessageW(hwnd, &msg).as_bool() {
                                continue;
                            }
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                }
                drop(host);
                if IsWindow(previous).as_bool() {
                    let _ = SetForegroundWindow(previous);
                }
            } else {
                MessageBoxW(
                    owner,
                    w!("无法打开便签窗口"),
                    w!("布吉岛"),
                    MB_OK | MB_ICONWARNING,
                );
            }
        }
        APP.with(|slot| {
            if let Some(rt) = slot.borrow_mut().as_mut() {
                rt.popup_menu_active = was_active;
            }
        });
    }
    OPEN.set(false);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capture_preserves_multiline_text_and_rejects_empty_drafts() {
        assert_eq!(draft_body("a\r\n  b", false).unwrap(), "a\n  b");
        assert!(draft_body(" \r\n", false).is_err());
        assert!(draft_body("- [ ]", true).is_err());
    }
    #[test]
    fn todo_capture_checks_size_after_conversion() {
        assert_eq!(
            draft_body("开会\n- [x] 发邮件", true).unwrap(),
            "- [ ] 开会\n- [x] 发邮件"
        );
        assert!(draft_body(&"字".repeat(notes::NOTE_MAX_BODY_CHARS), true).is_err());
    }
}
