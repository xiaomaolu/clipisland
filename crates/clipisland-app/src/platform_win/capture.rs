//! Modern Direct2D floating dialogs for Quick Capture ("快速记录"), Pick Note Target
//! ("追加到便签"), and Todo Split Confirmation ("转为待办便签").
//!
//! Uses embedded `Inter` + `Noto Sans SC` typography, Windows 11 rounded DWM chrome, dark/light
//! `ThemePalette`, borderless dark-themed `EDIT` controls with full Chinese IME support, Direct2D
//! custom note list (zero native `LISTBOX` / `STATIC` / `BS_OWNERDRAW` / `MessageBoxW`), and
//! non-panicking `try_borrow` / `try_borrow_mut` guards across modal message loops.

use super::{sync_notes_view_if_open, trigger_pill_toast, unified, ClipIslandEngine, APP};
use crate::kubai_icons::KubaiIcon;
use crate::platform_win::typography::{with_wide_scratch, TypographyContext};
use crate::platform_win::{d2d_kit, dwm, icons, sticky_editor};
use crate::ui_model::{ThemePalette, UiRadius};
use clipisland_core::notes::{self, Note, NoteFilter};
use std::cell::Cell;
use windows::core::{w, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
    ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_IMMEDIATELY,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, GetDC,
    GetMonitorInfoW, InvalidateRect, MonitorFromPoint, ReleaseDC, SelectObject, SetBkColor,
    SetBkMode, SetTextColor, DT_NOPREFIX, DT_SINGLELINE, DT_TOP, DT_VCENTER, HBRUSH, HDC, HFONT,
    MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    SetWindowTheme, EM_SETLIMITTEXT, EM_SETRECT, WM_MOUSELEAVE,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_CONTROL, VK_DOWN,
    VK_ESCAPE, VK_RETURN, VK_UP,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetCursorPos,
    GetForegroundWindow, GetMessageW, GetWindowLongPtrW, GetWindowTextLengthW, IsChild, IsWindow,
    LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW, SendMessageW, SetCursor,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowTextW, ShowWindow, TranslateMessage,
    CS_DBLCLKS, EN_CHANGE, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE, ES_WANTRETURN,
    GWLP_USERDATA, HMENU, HTCAPTION, IDC_ARROW, IDC_HAND, IDC_IBEAM, MSG, SW_SHOW,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCDESTROY, WM_NCLBUTTONDOWN, WM_PAINT, WM_SETCURSOR, WM_SETFONT, WNDCLASSW, WS_CHILD,
    WS_CLIPCHILDREN, WS_EX_CONTROLPARENT, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_TABSTOP,
    WS_VISIBLE,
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
    run_dialog(DialogMode::QuickCapture, |text, todo, full| {
        let body = draft_body(text, todo)?;
        APP.with(|slot| {
            let Ok(mut guard) = slot.try_borrow_mut() else {
                return Err("窗口正忙，请稍后重试".into());
            };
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
        slot.try_borrow()
            .ok()?
            .as_ref()?
            .engine
            .list_notes(NoteFilter::All, "")
            .ok()
    })?;
    let mut target = None;
    run_dialog(DialogMode::PickNote(&notes), |id, _, _| {
        target = Some(id.to_owned());
        Ok(())
    });
    target
}

/// Shows a modern Direct2D confirmation dialog before splitting multi-line text into a todo note.
pub(super) fn confirm_todo_split(total: usize, preview: &str) -> bool {
    let mut confirmed = false;
    run_dialog(
        DialogMode::ConfirmTodo {
            total,
            preview: preview.to_string(),
        },
        |_, _, _| {
            confirmed = true;
            Ok(())
        },
    );
    confirmed
}

const CLASS: PCWSTR = w!("ClipIslandQuickCaptureD2D");
const EDIT_ID: usize = 101;
const WM_APP_ACTION: u32 = WM_APP + 21;

const ACT_CANCEL: usize = 1;
const ACT_SAVE: usize = 2;
const ACT_FULL: usize = 3;
const ACT_TOGGLE_TODO: usize = 4;
const ACT_EDIT_CHANGED: usize = 5;
const ACT_CLEAR_QUERY: usize = 6;

const DLG_W: f32 = 446.0;
const HEADER_H: f32 = 44.0;
const PAD_X: f32 = 16.0;
const FOOTER_H: f32 = 52.0;
const PICK_SEARCH_TOP: f32 = 48.0;
const PICK_SEARCH_H: f32 = 34.0;
const PICK_LIST_TOP: f32 = 90.0;
const PICK_ROW_H: f32 = 42.0;
const PICK_VISIBLE_ROWS: usize = 5;

thread_local! {
    static OPEN: Cell<bool> = const { Cell::new(false) };
}

struct OpenGuard;
impl OpenGuard {
    fn acquire() -> Option<Self> {
        if OPEN.replace(true) {
            None
        } else {
            Some(Self)
        }
    }
}
impl Drop for OpenGuard {
    fn drop(&mut self) {
        OPEN.set(false);
    }
}

#[derive(Clone, Copy, Debug)]
struct BoxD {
    l: f32,
    t: f32,
    r: f32,
    b: f32,
}

impl BoxD {
    const fn new(l: f32, t: f32, r: f32, b: f32) -> Self {
        Self { l, t, r, b }
    }
    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.l && x <= self.r && y >= self.t && y <= self.b
    }
    fn d2d(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.l,
            top: self.t,
            right: self.r,
            bottom: self.b,
        }
    }
}

enum DialogMode<'a> {
    QuickCapture,
    PickNote(&'a [Note]),
    ConfirmTodo { total: usize, preview: String },
}

struct PickItem {
    id: String,
    pinned: bool,
    title: String,
    subtitle: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HitZone {
    None,
    HeaderDrag,
    CloseBtn,
    SearchClear,
    EditArea,
    PickRow(usize),
    TodoBtn,
    FullBtn,
    CancelBtn,
    SaveBtn,
}

struct DialogLayout {
    w: f32,
    h: f32,
    close_btn: BoxD,
    edit_box: Option<BoxD>,
    clear_btn: Option<BoxD>,
    list_box: Option<BoxD>,
    preview_box: Option<BoxD>,
    todo_btn: Option<BoxD>,
    full_btn: Option<BoxD>,
    cancel_btn: BoxD,
    save_btn: BoxD,
}

fn compute_layout(kind: u8) -> DialogLayout {
    let w = DLG_W;
    let h = match kind {
        0 => 242.0,                                                            // QuickCapture
        1 => PICK_LIST_TOP + PICK_VISIBLE_ROWS as f32 * PICK_ROW_H + 10.0 + FOOTER_H, // PickNote (~362)
        _ => 268.0,                                                            // ConfirmTodo
    };
    let close_btn = BoxD::new(w - 38.0, 10.0, w - 12.0, 34.0);
    let btn_t = h - FOOTER_H + 10.0;
    let btn_b = btn_t + 32.0;

    match kind {
        0 => {
            let edit_box = Some(BoxD::new(PAD_X, 48.0, w - PAD_X, h - FOOTER_H - 18.0));
            let todo_btn = Some(BoxD::new(PAD_X, btn_t, PAD_X + 74.0, btn_b));
            let full_btn = Some(BoxD::new(PAD_X + 82.0, btn_t, PAD_X + 162.0, btn_b));
            let save_btn = BoxD::new(w - PAD_X - 144.0, btn_t, w - PAD_X, btn_b);
            let cancel_btn = BoxD::new(save_btn.l - 8.0 - 76.0, btn_t, save_btn.l - 8.0, btn_b);
            DialogLayout {
                w,
                h,
                close_btn,
                edit_box,
                clear_btn: None,
                list_box: None,
                preview_box: None,
                todo_btn,
                full_btn,
                cancel_btn,
                save_btn,
            }
        }
        1 => {
            let edit_box = Some(BoxD::new(
                PAD_X,
                PICK_SEARCH_TOP,
                w - PAD_X,
                PICK_SEARCH_TOP + PICK_SEARCH_H,
            ));
            let clear_btn = Some(BoxD::new(
                w - PAD_X - 28.0,
                PICK_SEARCH_TOP + 2.0,
                w - PAD_X - 2.0,
                PICK_SEARCH_TOP + PICK_SEARCH_H - 2.0,
            ));
            let list_box = Some(BoxD::new(
                PAD_X,
                PICK_LIST_TOP,
                w - PAD_X,
                PICK_LIST_TOP + PICK_VISIBLE_ROWS as f32 * PICK_ROW_H,
            ));
            let save_btn = BoxD::new(w - PAD_X - 104.0, btn_t, w - PAD_X, btn_b);
            let cancel_btn = BoxD::new(save_btn.l - 8.0 - 72.0, btn_t, save_btn.l - 8.0, btn_b);
            DialogLayout {
                w,
                h,
                close_btn,
                edit_box,
                clear_btn,
                list_box,
                preview_box: None,
                todo_btn: None,
                full_btn: None,
                cancel_btn,
                save_btn,
            }
        }
        _ => {
            let preview_box = Some(BoxD::new(PAD_X, 74.0, w - PAD_X, h - FOOTER_H - 10.0));
            let save_btn = BoxD::new(w - PAD_X - 104.0, btn_t, w - PAD_X, btn_b);
            let cancel_btn = BoxD::new(save_btn.l - 8.0 - 72.0, btn_t, save_btn.l - 8.0, btn_b);
            DialogLayout {
                w,
                h,
                close_btn,
                edit_box: None,
                clear_btn: None,
                list_box: None,
                preview_box,
                todo_btn: None,
                full_btn: None,
                cancel_btn,
                save_btn,
            }
        }
    }
}

struct CaptureD2d {
    _factory: ID2D1Factory,
    rt: ID2D1HwndRenderTarget,
    font_header: IDWriteTextFormat,
    font_title: IDWriteTextFormat,
    font_body: IDWriteTextFormat,
    font_body_wrap: IDWriteTextFormat,
    font_small: IDWriteTextFormat,
    font_btn: IDWriteTextFormat,
    round_stroke: Option<ID2D1StrokeStyle>,
}

struct DialogState {
    kind: u8, // 0 = QuickCapture, 1 = PickNote, 2 = ConfirmTodo
    dark: bool,
    scale: f32,
    layout: DialogLayout,
    font: HFONT,
    edit_brush: HBRUSH,
    edit_hwnd: HWND,
    todo: bool,
    confirm_discard: bool,
    error_msg: Option<String>,
    query: String,
    items: Vec<PickItem>,
    selected_idx: usize,
    scroll: usize,
    confirm_total: usize,
    confirm_preview: String,
    hover: HitZone,
    tracking_mouse: bool,
    d2d: Option<CaptureD2d>,
}

fn state(hwnd: HWND) -> Option<&'static DialogState> {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const DialogState;
        if ptr.is_null() {
            None
        } else {
            Some(&*ptr)
        }
    }
}

fn state_mut(hwnd: HWND) -> Option<&'static mut DialogState> {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DialogState;
        if ptr.is_null() {
            None
        } else {
            Some(&mut *ptr)
        }
    }
}

fn field_bg_rgb(dark: bool) -> [f32; 3] {
    if dark {
        [0.140, 0.148, 0.170]
    } else {
        [0.958, 0.964, 0.976]
    }
}

fn rgb_to_colorref(rgb: [f32; 3]) -> COLORREF {
    let r = (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u32;
    COLORREF(r | (g << 8) | (b << 16))
}

fn blend_over_bg(bg: [f32; 4], fg: [f32; 4]) -> COLORREF {
    let a = fg[3].clamp(0.0, 1.0);
    let r = bg[0] * (1.0 - a) + fg[0] * a;
    let g = bg[1] * (1.0 - a) + fg[1] * a;
    let b = bg[2] * (1.0 - a) + fg[2] * a;
    rgb_to_colorref([r, g, b])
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

unsafe fn draw_str(
    rt: &ID2D1HwndRenderTarget,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: D2D_RECT_F,
    brush: &ID2D1SolidColorBrush,
) {
    with_wide_scratch(text, |wide| {
        rt.DrawText(
            wide,
            fmt,
            &rect,
            brush,
            windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        );
    });
}

unsafe fn draw_btn(
    rt: &ID2D1HwndRenderTarget,
    fmt: &IDWriteTextFormat,
    r: BoxD,
    label: &str,
    bg: [f32; 4],
    fg: [f32; 4],
    border: Option<[f32; 4]>,
) {
    let rr = D2D1_ROUNDED_RECT {
        rect: r.d2d(),
        radiusX: UiRadius::CONTROL,
        radiusY: UiRadius::CONTROL,
    };
    if let Some(b) = mk_brush(rt, bg) {
        rt.FillRoundedRectangle(&rr, &b);
    }
    if let Some(bc) = border {
        if let Some(b) = mk_brush(rt, bc) {
            rt.DrawRoundedRectangle(&rr, &b, 1.0, None);
        }
    }
    if let Some(b) = mk_brush(rt, fg) {
        draw_str(rt, fmt, label, r.d2d(), &b);
    }
}

unsafe fn init_d2d(hwnd: HWND, scale: f32) -> windows::core::Result<CaptureD2d> {
    let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
    let typo = TypographyContext::shared()?;
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let rt = factory.CreateHwndRenderTarget(
        &D2D1_RENDER_TARGET_PROPERTIES {
            dpiX: 96.0 * scale,
            dpiY: 96.0 * scale,
            ..Default::default()
        },
        &D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U {
                width: (rc.right - rc.left).max(1) as u32,
                height: (rc.bottom - rc.top).max(1) as u32,
            },
            presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY,
        },
    )?;
    let mk = |size: f32, weight: DWRITE_FONT_WEIGHT| -> windows::core::Result<IDWriteTextFormat> {
        let f = typo.create_ui_format(weight, size)?;
        let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        typo.apply_ellipsis_trimming(&f);
        Ok(f)
    };
    let font_header = mk(13.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
    let font_title = mk(12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
    let font_body = mk(12.0, DWRITE_FONT_WEIGHT_NORMAL)?;
    let font_body_wrap = typo.create_ui_format(DWRITE_FONT_WEIGHT_NORMAL, 12.0)?;
    let _ = font_body_wrap.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
    let _ = font_body_wrap.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
    let _ = font_body_wrap.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
    let font_small = mk(11.0, DWRITE_FONT_WEIGHT_NORMAL)?;
    let font_btn = mk(12.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
    let _ = font_btn.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
    let round_stroke = icons::create_round_stroke_style(&factory);
    Ok(CaptureD2d {
        _factory: factory,
        rt,
        font_header,
        font_title,
        font_body,
        font_body_wrap,
        font_small,
        font_btn,
        round_stroke,
    })
}

fn hit_test(st: &DialogState, x: f32, y: f32) -> HitZone {
    let l = &st.layout;
    if l.close_btn.contains(x, y) {
        return HitZone::CloseBtn;
    }
    if y < HEADER_H {
        return HitZone::HeaderDrag;
    }
    if let Some(cb) = l.clear_btn {
        if !st.query.is_empty() && cb.contains(x, y) {
            return HitZone::SearchClear;
        }
    }
    if let Some(eb) = l.edit_box {
        if eb.contains(x, y) {
            return HitZone::EditArea;
        }
    }
    if let Some(lb) = l.list_box {
        if lb.contains(x, y) {
            let rel = ((y - lb.t) / PICK_ROW_H).floor() as isize;
            if rel >= 0 && (rel as usize) < PICK_VISIBLE_ROWS {
                let idx = st.scroll + rel as usize;
                if idx < st.items.len() {
                    return HitZone::PickRow(idx);
                }
            }
        }
    }
    if let Some(tb) = l.todo_btn {
        if tb.contains(x, y) {
            return HitZone::TodoBtn;
        }
    }
    if let Some(fb) = l.full_btn {
        if fb.contains(x, y) {
            return HitZone::FullBtn;
        }
    }
    if l.cancel_btn.contains(x, y) {
        return HitZone::CancelBtn;
    }
    if l.save_btn.contains(x, y) {
        return HitZone::SaveBtn;
    }
    HitZone::None
}

unsafe fn paint_dialog(st: &DialogState) -> bool {
    let Some(ref d2d) = st.d2d else {
        return false;
    };
    let rt = &d2d.rt;
    let l = &st.layout;
    let pal = if st.dark {
        ThemePalette::DARK
    } else {
        ThemePalette::LIGHT
    };

    rt.BeginDraw();
    rt.SetTransform(&Matrix3x2::identity());
    rt.Clear(Some(&c(pal.island_bg)));

    let Some(b_ink1) = mk_brush(rt, pal.ink_primary) else {
        return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
    };
    let Some(b_ink2) = mk_brush(rt, pal.ink_secondary) else {
        return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
    };
    let Some(b_ink3) = mk_brush(rt, pal.ink_muted) else {
        return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
    };
    let Some(b_hair) = mk_brush(rt, pal.hairline) else {
        return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
    };
    let Some(b_accent) = mk_brush(rt, pal.accent) else {
        return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
    };
    let Some(b_danger) = mk_brush(rt, pal.status_danger) else {
        return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
    };

    let soft_bg = if st.dark {
        [1.0, 1.0, 1.0, 0.07]
    } else {
        [0.059, 0.090, 0.165, 0.055]
    };
    let soft_hov = if st.dark {
        [1.0, 1.0, 1.0, 0.13]
    } else {
        [0.059, 0.090, 0.165, 0.10]
    };
    let rt_base: ID2D1RenderTarget = rt.clone().into();
    let stroke = d2d.round_stroke.as_ref();

    // Header bar
    let (hdr_icon, hdr_title) = match st.kind {
        0 => (KubaiIcon::FileText, "快速记录"),
        1 => (KubaiIcon::FileText, "追加到便签"),
        _ => (KubaiIcon::ListChecks, "转为待办便签"),
    };
    icons::draw_kubai_icon(&rt_base, hdr_icon, PAD_X, 15.0, 15.0, &b_accent, stroke, false);
    draw_str(
        rt,
        &d2d.font_header,
        hdr_title,
        D2D_RECT_F {
            left: PAD_X + 22.0,
            top: 8.0,
            right: l.close_btn.l - 8.0,
            bottom: 36.0,
        },
        &b_ink1,
    );
    if st.hover == HitZone::CloseBtn {
        if let Some(bh) = mk_brush(rt, soft_hov) {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: l.close_btn.d2d(),
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                },
                &bh,
            );
        }
    }
    icons::draw_kubai_icon(
        &rt_base,
        KubaiIcon::Close,
        (l.close_btn.l + l.close_btn.r - 13.0) * 0.5,
        (l.close_btn.t + l.close_btn.b - 13.0) * 0.5,
        13.0,
        if st.hover == HitZone::CloseBtn { &b_ink1 } else { &b_ink3 },
        stroke,
        false,
    );

    // Input field box (QuickCapture & PickNote)
    if let Some(eb) = l.edit_box {
        let [fr, fg, fb] = field_bg_rgb(st.dark);
        let rr = D2D1_ROUNDED_RECT {
            rect: eb.d2d(),
            radiusX: UiRadius::CONTROL,
            radiusY: UiRadius::CONTROL,
        };
        if let Some(bf) = mk_brush(rt, [fr, fg, fb, 1.0]) {
            rt.FillRoundedRectangle(&rr, &bf);
        }
        let border_col = if st.error_msg.is_some() {
            [pal.status_danger[0], pal.status_danger[1], pal.status_danger[2], 0.80]
        } else {
            [pal.accent[0], pal.accent[1], pal.accent[2], 0.65]
        };
        if let Some(bb) = mk_brush(rt, border_col) {
            rt.DrawRoundedRectangle(&rr, &bb, 1.15, None);
        }
        if st.kind == 1 {
            icons::draw_kubai_icon(
                &rt_base,
                KubaiIcon::Search,
                eb.l + 10.0,
                eb.t + 10.0,
                14.0,
                &b_ink3,
                stroke,
                false,
            );
            if !st.query.is_empty() {
                if let Some(cb) = l.clear_btn {
                    icons::draw_kubai_icon(
                        &rt_base,
                        KubaiIcon::Close,
                        (cb.l + cb.r - 12.0) * 0.5,
                        (cb.t + cb.b - 12.0) * 0.5,
                        12.0,
                        if st.hover == HitZone::SearchClear { &b_ink1 } else { &b_ink3 },
                        stroke,
                        false,
                    );
                }
            }
        }
    }

    // Inline error or discard-confirm hint in QuickCapture
    if st.kind == 0 {
        let hint_y = l.h - FOOTER_H - 16.0;
        let hint_rect = D2D_RECT_F {
            left: PAD_X,
            top: hint_y,
            right: l.w - PAD_X,
            bottom: hint_y + 16.0,
        };
        if let Some(ref err) = st.error_msg {
            draw_str(rt, &d2d.font_small, err, hint_rect, &b_danger);
        } else if st.confirm_discard {
            draw_str(
                rt,
                &d2d.font_small,
                "有未保存内容，再按 Esc 或点击「确认放弃」将关闭",
                hint_rect,
                &b_danger,
            );
        }
    }

    // PickNote custom Direct2D list
    if let Some(lb) = l.list_box {
        if st.items.is_empty() {
            let empty_msg = if st.query.trim().is_empty() {
                "暂无可追加的便签"
            } else {
                "未找到匹配的便签，请换个关键词"
            };
            let _ = d2d.font_body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            draw_str(rt, &d2d.font_body, empty_msg, lb.d2d(), &b_ink3);
            let _ = d2d.font_body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        } else {
            let need_sb = st.items.len() > PICK_VISIBLE_ROWS;
            let row_r = lb.r - if need_sb { 7.0 } else { 0.0 };
            let end = (st.scroll + PICK_VISIBLE_ROWS).min(st.items.len());
            for (vis_i, item) in st.items[st.scroll..end].iter().enumerate() {
                let actual = st.scroll + vis_i;
                let top = lb.t + vis_i as f32 * PICK_ROW_H;
                let row_rect = D2D_RECT_F {
                    left: lb.l,
                    top: top + 2.0,
                    right: row_r,
                    bottom: top + PICK_ROW_H - 2.0,
                };
                let rr = D2D1_ROUNDED_RECT {
                    rect: row_rect,
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                };
                let selected = actual == st.selected_idx;
                let hovered = st.hover == HitZone::PickRow(actual);
                if selected {
                    if let Some(bs) = mk_brush(
                        rt,
                        [
                            pal.accent[0],
                            pal.accent[1],
                            pal.accent[2],
                            if st.dark { 0.18 } else { 0.12 },
                        ],
                    ) {
                        rt.FillRoundedRectangle(&rr, &bs);
                    }
                    if let Some(bsb) =
                        mk_brush(rt, [pal.accent[0], pal.accent[1], pal.accent[2], 0.45])
                    {
                        rt.DrawRoundedRectangle(&rr, &bsb, 1.0, None);
                    }
                } else if hovered {
                    if let Some(bh) = mk_brush(rt, pal.row_hover) {
                        rt.FillRoundedRectangle(&rr, &bh);
                    }
                }

                let mut tx = row_rect.left + 10.0;
                if item.pinned {
                    icons::draw_kubai_icon(
                        &rt_base,
                        KubaiIcon::Pin,
                        tx,
                        row_rect.top + 7.5,
                        11.5,
                        &b_accent,
                        stroke,
                        false,
                    );
                    tx += 16.0;
                }
                let has_sub = !item.subtitle.is_empty();
                if has_sub {
                    draw_str(
                        rt,
                        &d2d.font_title,
                        &item.title,
                        D2D_RECT_F {
                            left: tx,
                            top: row_rect.top + 3.0,
                            right: row_rect.right - 10.0,
                            bottom: row_rect.top + 20.0,
                        },
                        &b_ink1,
                    );
                    draw_str(
                        rt,
                        &d2d.font_small,
                        &item.subtitle,
                        D2D_RECT_F {
                            left: row_rect.left + 10.0,
                            top: row_rect.top + 20.0,
                            right: row_rect.right - 10.0,
                            bottom: row_rect.bottom - 2.0,
                        },
                        &b_ink3,
                    );
                } else {
                    draw_str(
                        rt,
                        &d2d.font_title,
                        &item.title,
                        D2D_RECT_F {
                            left: tx,
                            top: row_rect.top,
                            right: row_rect.right - 10.0,
                            bottom: row_rect.bottom,
                        },
                        &b_ink1,
                    );
                }
            }

            if need_sb {
                let track_top = lb.t + 2.0;
                let track_h = (lb.b - lb.t - 4.0).max(24.0);
                let total = st.items.len() as f32;
                let thumb_h =
                    ((PICK_VISIBLE_ROWS as f32 / total) * track_h).clamp(22.0, track_h * 0.8);
                let max_s = (st.items.len() - PICK_VISIBLE_ROWS) as f32;
                let frac = (st.scroll as f32 / max_s.max(1.0)).clamp(0.0, 1.0);
                let thumb_y = track_top + frac * (track_h - thumb_h);
                let thumb_rgba = if st.dark {
                    [1.0, 1.0, 1.0, 0.24]
                } else {
                    [0.06, 0.09, 0.16, 0.20]
                };
                if let Some(bt) = mk_brush(rt, thumb_rgba) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: lb.r - 3.5,
                                top: thumb_y,
                                right: lb.r,
                                bottom: thumb_y + thumb_h,
                            },
                            radiusX: 1.75,
                            radiusY: 1.75,
                        },
                        &bt,
                    );
                }
            }
        }
    }

    // ConfirmTodo summary + preview card
    if st.kind == 2 {
        let summary = format!("将按行拆分为 {} 条待办并新建便签：", st.confirm_total);
        draw_str(
            rt,
            &d2d.font_body,
            &summary,
            D2D_RECT_F {
                left: PAD_X,
                top: 46.0,
                right: l.w - PAD_X,
                bottom: 68.0,
            },
            &b_ink2,
        );
        if let Some(pb) = l.preview_box {
            let [fr, fg, fb] = field_bg_rgb(st.dark);
            let rr = D2D1_ROUNDED_RECT {
                rect: pb.d2d(),
                radiusX: UiRadius::CONTROL,
                radiusY: UiRadius::CONTROL,
            };
            if let Some(bf) = mk_brush(rt, [fr, fg, fb, 1.0]) {
                rt.FillRoundedRectangle(&rr, &bf);
            }
            rt.DrawRoundedRectangle(&rr, &b_hair, 1.0, None);
            draw_str(
                rt,
                &d2d.font_body_wrap,
                &st.confirm_preview,
                D2D_RECT_F {
                    left: pb.l + 10.0,
                    top: pb.t + 8.0,
                    right: pb.r - 10.0,
                    bottom: pb.b - 8.0,
                },
                &b_ink1,
            );
        }
    }

    // Footer divider
    let div_y = l.h - FOOTER_H;
    rt.DrawLine(
        D2D_POINT_2F { x: PAD_X, y: div_y },
        D2D_POINT_2F {
            x: l.w - PAD_X,
            y: div_y,
        },
        &b_hair,
        1.0,
        None,
    );

    // Footer buttons
    if let Some(tb) = l.todo_btn {
        let bg = if st.todo {
            [pal.accent[0], pal.accent[1], pal.accent[2], if st.hover == HitZone::TodoBtn { 0.24 } else { 0.16 }]
        } else if st.hover == HitZone::TodoBtn {
            soft_hov
        } else {
            soft_bg
        };
        let fg = if st.todo { pal.accent } else { pal.ink_secondary };
        let border = if st.todo {
            Some([pal.accent[0], pal.accent[1], pal.accent[2], 0.48])
        } else {
            None
        };
        draw_btn(
            rt,
            &d2d.font_btn,
            tb,
            if st.todo { "✓ 待办" } else { "□ 待办" },
            bg,
            fg,
            border,
        );
    }
    if let Some(fb) = l.full_btn {
        draw_btn(
            rt,
            &d2d.font_btn,
            fb,
            "完整编辑",
            if st.hover == HitZone::FullBtn { soft_hov } else { soft_bg },
            pal.ink_primary,
            None,
        );
    }

    let cancel_label = if st.confirm_discard { "确认放弃" } else { "取消" };
    let (cancel_bg, cancel_fg) = if st.confirm_discard {
        (
            [
                pal.status_danger[0],
                pal.status_danger[1],
                pal.status_danger[2],
                if st.hover == HitZone::CancelBtn { 0.92 } else { 0.84 },
            ],
            [1.0, 1.0, 1.0, 1.0],
        )
    } else {
        (
            if st.hover == HitZone::CancelBtn { soft_hov } else { soft_bg },
            pal.ink_primary,
        )
    };
    draw_btn(rt, &d2d.font_btn, l.cancel_btn, cancel_label, cancel_bg, cancel_fg, None);

    let save_enabled = st.kind != 1 || !st.items.is_empty();
    let save_label = match st.kind {
        0 => "保存  Ctrl+Enter",
        1 => "追加",
        _ => "确认创建",
    };
    let save_bg = if !save_enabled {
        soft_bg
    } else if st.hover == HitZone::SaveBtn {
        [pal.accent[0], pal.accent[1], pal.accent[2], 0.88]
    } else {
        pal.accent
    };
    let save_fg = if save_enabled {
        [1.0, 1.0, 1.0, 1.0]
    } else {
        pal.ink_muted
    };
    draw_btn(rt, &d2d.font_btn, l.save_btn, save_label, save_bg, save_fg, None);

    d2d_kit::is_device_lost(&rt.EndDraw(None, None))
}

unsafe extern "system" fn edit_subclass_proc(
    edit: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    host_raw: usize,
) -> LRESULT {
    let res = DefSubclassProc(edit, msg, wp, lp);
    if msg == WM_PAINT && GetWindowTextLengthW(edit) == 0 && !sticky_editor::ime_composing(edit) {
        let host = HWND(host_raw as *mut _);
        if let Some(st) = state(host) {
            let hdc = GetDC(edit);
            if !hdc.0.is_null() {
                let mut rc = RECT::default();
                let _ = GetClientRect(edit, &mut rc);
                let old_font = SelectObject(hdc, st.font);
                let _ = SetBkMode(hdc, TRANSPARENT);
                let pal = if st.dark {
                    ThemePalette::DARK
                } else {
                    ThemePalette::LIGHT
                };
                let _ = SetTextColor(
                    hdc,
                    rgb_to_colorref([pal.ink_muted[0], pal.ink_muted[1], pal.ink_muted[2]]),
                );
                let (cue_text, flags) = if st.kind == 1 {
                    rc.left += 2;
                    ("搜索便签标题或正文…", DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX)
                } else {
                    rc.left += (10.0 * st.scale).round() as i32;
                    rc.top += (8.0 * st.scale).round() as i32;
                    ("记录想法，或每行一条待办…", DT_SINGLELINE | DT_TOP | DT_NOPREFIX)
                };
                let mut cue: Vec<u16> = cue_text.encode_utf16().collect();
                let _ = DrawTextW(hdc, &mut cue, &mut rc, flags);
                let _ = SelectObject(hdc, old_font);
                let _ = ReleaseDC(edit, hdc);
            }
        }
    }
    res
}

unsafe extern "system" fn dlg_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_CLOSE => {
            let _ = PostMessageW(hwnd, WM_APP_ACTION, WPARAM(ACT_CANCEL), LPARAM(0));
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let mut need_recreate = false;
            if let Some(st) = state(hwnd) {
                if paint_dialog(st) {
                    need_recreate = true;
                }
            }
            let _ = EndPaint(hwnd, &ps);
            if need_recreate {
                if let Some(st) = state_mut(hwnd) {
                    if let Some(old) = st.d2d.take() {
                        let target: ID2D1RenderTarget = old.rt.clone().into();
                        d2d_kit::release_render_target_brushes(&target);
                        icons::release_factory_cache(&old._factory);
                    }
                    st.d2d = init_d2d(hwnd, st.scale).ok();
                }
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            if let Some(st) = state(hwnd) {
                let hdc = HDC(wp.0 as *mut _);
                let pal = if st.dark {
                    ThemePalette::DARK
                } else {
                    ThemePalette::LIGHT
                };
                let _ = SetBkColor(hdc, rgb_to_colorref(field_bg_rgb(st.dark)));
                let _ = SetTextColor(
                    hdc,
                    rgb_to_colorref([
                        pal.ink_primary[0],
                        pal.ink_primary[1],
                        pal.ink_primary[2],
                    ]),
                );
                return LRESULT(st.edit_brush.0 as isize);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_COMMAND => {
            let id = wp.0 & 0xFFFF;
            let code = (wp.0 >> 16) as u32;
            if id == EDIT_ID && code == EN_CHANGE {
                let _ = PostMessageW(hwnd, WM_APP_ACTION, WPARAM(ACT_EDIT_CHANGED), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut need_track = false;
            let mut dirty = false;
            if let Some(st) = state_mut(hwnd) {
                if !st.tracking_mouse {
                    st.tracking_mouse = true;
                    need_track = true;
                }
                let x = (lp.0 & 0xFFFF) as i16 as f32 / st.scale;
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / st.scale;
                let next = hit_test(st, x, y);
                if st.hover != next {
                    st.hover = next;
                    dirty = true;
                }
            }
            if need_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            if dirty {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if let Some(st) = state_mut(hwnd) {
                st.tracking_mouse = false;
                if st.hover != HitZone::None {
                    st.hover = HitZone::None;
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let hit_child = (lp.0 & 0xFFFF) as u16;
            if hit_child == 1 {
                let cur_id = state(hwnd)
                    .map(|st| match st.hover {
                        HitZone::None | HitZone::HeaderDrag => IDC_ARROW,
                        HitZone::EditArea => IDC_IBEAM,
                        _ => IDC_HAND,
                    })
                    .unwrap_or(IDC_ARROW);
                if let Ok(cur) = LoadCursorW(None, cur_id) {
                    SetCursor(cur);
                    return LRESULT(1);
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) as i16) as i32;
            if let Some(st) = state_mut(hwnd) {
                if st.kind == 1 {
                    let max_s = st.items.len().saturating_sub(PICK_VISIBLE_ROWS);
                    if max_s > 0 {
                        let next = if delta > 0 {
                            st.scroll.saturating_sub(1)
                        } else {
                            (st.scroll + 1).min(max_s)
                        };
                        if next != st.scroll {
                            st.scroll = next;
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let mut drag_header = false;
            let mut focus_edit = None;
            let mut post_act = 0usize;
            if let Some(st) = state_mut(hwnd) {
                let x = (lp.0 & 0xFFFF) as i16 as f32 / st.scale;
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / st.scale;
                match hit_test(st, x, y) {
                    HitZone::HeaderDrag => drag_header = true,
                    HitZone::CloseBtn | HitZone::CancelBtn => post_act = ACT_CANCEL,
                    HitZone::SearchClear => post_act = ACT_CLEAR_QUERY,
                    HitZone::EditArea => {
                        if !st.edit_hwnd.0.is_null() {
                            focus_edit = Some(st.edit_hwnd);
                        }
                    }
                    HitZone::PickRow(idx) => {
                        st.selected_idx = idx;
                        let _ = InvalidateRect(hwnd, None, false);
                        if !st.edit_hwnd.0.is_null() {
                            focus_edit = Some(st.edit_hwnd);
                        }
                    }
                    HitZone::TodoBtn => post_act = ACT_TOGGLE_TODO,
                    HitZone::FullBtn => post_act = ACT_FULL,
                    HitZone::SaveBtn => post_act = ACT_SAVE,
                    HitZone::None => {}
                }
            }
            if drag_header {
                return SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as _), lp);
            }
            if let Some(edit) = focus_edit {
                let _ = SetFocus(edit);
            }
            if post_act != 0 {
                let _ = PostMessageW(hwnd, WM_APP_ACTION, WPARAM(post_act), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let mut double_picked = false;
            if let Some(st) = state_mut(hwnd) {
                let x = (lp.0 & 0xFFFF) as i16 as f32 / st.scale;
                let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / st.scale;
                if let HitZone::PickRow(idx) = hit_test(st, x, y) {
                    st.selected_idx = idx;
                    double_picked = true;
                }
            }
            if double_picked {
                let _ = PostMessageW(hwnd, WM_APP_ACTION, WPARAM(ACT_SAVE), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DialogState;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if !ptr.is_null() {
                let st = Box::from_raw(ptr);
                if !st.edit_hwnd.0.is_null() && IsWindow(st.edit_hwnd).as_bool() {
                    let _ = RemoveWindowSubclass(st.edit_hwnd, Some(edit_subclass_proc), 1);
                }
                if let Some(ref d2d) = st.d2d {
                    let target: ID2D1RenderTarget = d2d.rt.clone().into();
                    d2d_kit::release_render_target_brushes(&target);
                    icons::release_factory_cache(&d2d._factory);
                }
                if !st.font.0.is_null() {
                    let _ = DeleteObject(st.font);
                }
                if !st.edit_brush.0.is_null() {
                    let _ = DeleteObject(st.edit_brush);
                }
                drop(st);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn filter_notes(notes: &[Note], query: &str) -> Vec<PickItem> {
    notes
        .iter()
        .filter(|n| n.matches_query(query))
        .map(|n| {
            let title = n.display_title();
            let subtitle = n.list_subtitle(&title, 44);
            PickItem {
                id: n.id.clone(),
                pinned: n.pinned,
                title,
                subtitle,
            }
        })
        .collect()
}

fn run_dialog(
    mode: DialogMode<'_>,
    mut submit: impl FnMut(&str, bool, bool) -> Result<(), String>,
) {
    let Some(_open_guard) = OpenGuard::acquire() else {
        return;
    };
    let context = APP.with(|slot| {
        let Ok(mut guard) = slot.try_borrow_mut() else {
            return None;
        };
        let rt = guard.as_mut()?;
        let dark = rt.ui.dark_mode;
        let was_active = std::mem::replace(&mut rt.popup_menu_active, true);
        Some((rt.hwnd, dark, was_active))
    });
    let Some((owner, dark, was_active)) = context else {
        return;
    };

    let (kind, notes_slice, confirm_total, confirm_preview) = match mode {
        DialogMode::QuickCapture => (0u8, None, 0usize, String::new()),
        DialogMode::PickNote(notes) => (1u8, Some(notes), 0usize, String::new()),
        DialogMode::ConfirmTodo { total, preview } => (2u8, None, total, preview),
    };

    unsafe {
        let previous = GetForegroundWindow();
        if let Ok(hwnd) = build_dialog(owner, dark, kind, notes_slice, confirm_total, confirm_preview) {
            let edit = state(hwnd).map(|s| s.edit_hwnd).unwrap_or_default();
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            if !edit.0.is_null() {
                let _ = SetFocus(edit);
            } else {
                let _ = SetFocus(hwnd);
            }
            let _ = InvalidateRect(hwnd, None, false);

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
                let mut action = 0usize;
                if msg.hwnd == hwnd && msg.message == WM_APP_ACTION {
                    action = msg.wParam.0;
                } else if in_dialog
                    && msg.message == WM_KEYDOWN
                    && (edit.0.is_null() || !sticky_editor::ime_composing(edit))
                {
                    let key = msg.wParam.0 as u16;
                    if key == VK_ESCAPE.0 {
                        action = ACT_CANCEL;
                    } else if key == VK_RETURN.0
                        && (kind != 0 || GetKeyState(VK_CONTROL.0 as _) < 0)
                    {
                        action = ACT_SAVE;
                    } else if kind == 1 && (key == VK_UP.0 || key == VK_DOWN.0) {
                        if let Some(st) = state_mut(hwnd) {
                            let len = st.items.len();
                            if len > 0 {
                                if key == VK_UP.0 {
                                    st.selected_idx = st.selected_idx.saturating_sub(1);
                                    if st.selected_idx < st.scroll {
                                        st.scroll = st.selected_idx;
                                    }
                                } else {
                                    st.selected_idx = (st.selected_idx + 1).min(len - 1);
                                    if st.selected_idx >= st.scroll + PICK_VISIBLE_ROWS {
                                        st.scroll = st.selected_idx + 1 - PICK_VISIBLE_ROWS;
                                    }
                                }
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                        continue;
                    }
                } else if in_dialog && msg.message == WM_CHAR && msg.wParam.0 == 27 {
                    continue;
                }

                match action {
                    ACT_CANCEL => {
                        if kind == 0 {
                            let has_text = !edit.0.is_null()
                                && !sticky_editor::read_edit_text(edit).trim().is_empty();
                            let already_armed = state(hwnd).is_some_and(|st| st.confirm_discard);
                            if has_text && !already_armed {
                                if let Some(st) = state_mut(hwnd) {
                                    st.confirm_discard = true;
                                    st.error_msg = None;
                                }
                                let _ = InvalidateRect(hwnd, None, false);
                                if !edit.0.is_null() {
                                    let _ = SetFocus(edit);
                                }
                                continue;
                            }
                        }
                        break;
                    }
                    ACT_TOGGLE_TODO => {
                        if let Some(st) = state_mut(hwnd) {
                            st.todo = !st.todo;
                            st.error_msg = None;
                        }
                        let _ = InvalidateRect(hwnd, None, false);
                        if !edit.0.is_null() {
                            let _ = SetFocus(edit);
                        }
                    }
                    ACT_CLEAR_QUERY => {
                        if !edit.0.is_null() {
                            let _ = SetWindowTextW(edit, w!(""));
                            let _ = SetFocus(edit);
                        }
                    }
                    ACT_EDIT_CHANGED => {
                        if let Some(notes) = notes_slice {
                            let q = if !edit.0.is_null() {
                                sticky_editor::read_edit_text(edit)
                            } else {
                                String::new()
                            };
                            let filtered = filter_notes(notes, &q);
                            if let Some(st) = state_mut(hwnd) {
                                st.query = q;
                                st.items = filtered;
                                st.selected_idx = 0;
                                st.scroll = 0;
                            }
                            let _ = InvalidateRect(hwnd, None, false);
                        } else if let Some(st) = state_mut(hwnd) {
                            if st.error_msg.is_some() || st.confirm_discard {
                                st.error_msg = None;
                                st.confirm_discard = false;
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                    }
                    ACT_FULL | ACT_SAVE => {
                        let todo_flag = state(hwnd).is_some_and(|st| st.todo);
                        let payload = match kind {
                            0 => {
                                if !edit.0.is_null() {
                                    sticky_editor::read_edit_text(edit)
                                } else {
                                    String::new()
                                }
                            }
                            1 => {
                                let picked = state(hwnd)
                                    .and_then(|st| st.items.get(st.selected_idx).map(|it| it.id.clone()));
                                let Some(id) = picked else {
                                    continue;
                                };
                                id
                            }
                            _ => String::new(),
                        };
                        match submit(&payload, todo_flag, action == ACT_FULL) {
                            Ok(()) => break,
                            Err(err) => {
                                if let Some(st) = state_mut(hwnd) {
                                    st.error_msg = Some(err);
                                    st.confirm_discard = false;
                                }
                                let _ = InvalidateRect(hwnd, None, false);
                                if !edit.0.is_null() {
                                    let _ = SetFocus(edit);
                                }
                            }
                        }
                    }
                    _ => {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            }
            if IsWindow(hwnd).as_bool() {
                let _ = DestroyWindow(hwnd);
            }
            if IsWindow(previous).as_bool() {
                let _ = SetForegroundWindow(previous);
            }
        }
    }

    APP.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some(rt) = guard.as_mut() {
                rt.popup_menu_active = was_active;
            }
        }
    });
}

unsafe fn build_dialog(
    owner: HWND,
    dark: bool,
    kind: u8,
    notes_slice: Option<&[Note]>,
    confirm_total: usize,
    confirm_preview: String,
) -> windows::core::Result<HWND> {
    let instance = GetModuleHandleW(None)?;
    let _ = RegisterClassW(&WNDCLASSW {
        style: CS_DBLCLKS,
        lpfnWndProc: Some(dlg_wnd_proc),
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
    let mut dx = 96u32;
    let mut dy = 96u32;
    let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
    let layout = compute_layout(kind);
    let r = mi.rcWork;
    let scale = (dx as f32 / 96.0)
        .min(((r.right - r.left) as f32 / (layout.w + 20.0)).max(0.5))
        .min(((r.bottom - r.top) as f32 / (layout.h + 20.0)).max(0.5));
    let px = |v: f32| (v * scale).round() as i32;
    let w_px = px(layout.w);
    let h_px = px(layout.h);
    let pos_x = (r.left + r.right - w_px) / 2;
    let pos_y = (r.top + r.bottom - h_px) / 2;

    let title = match kind {
        0 => w!("快速记录"),
        1 => w!("追加到便签"),
        _ => w!("转为待办便签"),
    };
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_CONTROLPARENT,
        CLASS,
        title,
        WS_POPUP | WS_CLIPCHILDREN,
        pos_x,
        pos_y,
        w_px,
        h_px,
        owner,
        None,
        instance,
        None,
    )?;

    let pal = if dark {
        ThemePalette::DARK
    } else {
        ThemePalette::LIGHT
    };
    dwm::apply_window_material(hwnd, dark, false);
    dwm::apply_window_border_color(hwnd, blend_over_bg(pal.island_bg, pal.island_border));

    let font = CreateFontW(
        -px(13.5),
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
    let edit_brush = CreateSolidBrush(rgb_to_colorref(field_bg_rgb(dark)));

    let edit_hwnd = if let Some(eb) = layout.edit_box {
        let (ex, ey, ew, eh, style, limit) = if kind == 1 {
            (
                eb.l + 30.0,
                eb.t + 8.0,
                (eb.r - eb.l - 58.0).max(80.0),
                18.0,
                WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32,
                512usize,
            )
        } else {
            (
                eb.l + 2.0,
                eb.t + 2.0,
                (eb.r - eb.l - 4.0).max(80.0),
                (eb.b - eb.t - 4.0).max(40.0),
                WS_CHILD.0
                    | WS_VISIBLE.0
                    | WS_TABSTOP.0
                    | (ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL) as u32,
                0usize,
            )
        };
        let ed = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WINDOW_STYLE(style),
            px(ex),
            px(ey),
            px(ew),
            px(eh),
            hwnd,
            HMENU(EDIT_ID as _),
            instance,
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                let _ = DestroyWindow(hwnd);
                if !font.0.is_null() {
                    let _ = DeleteObject(font);
                }
                if !edit_brush.0.is_null() {
                    let _ = DeleteObject(edit_brush);
                }
                return Err(e);
            }
        };
        let _ = SendMessageW(ed, WM_SETFONT, WPARAM(font.0 as _), LPARAM(0));
        let _ = SendMessageW(ed, EM_SETLIMITTEXT, WPARAM(limit), LPARAM(0));
        if kind == 0 {
            let inset = RECT {
                left: px(10.0),
                top: px(8.0),
                right: px((ew - 10.0).max(20.0)),
                bottom: px((eh - 8.0).max(20.0)),
            };
            let _ = SendMessageW(ed, EM_SETRECT, WPARAM(0), LPARAM(&inset as *const _ as _));
        }
        let _ = SetWindowTheme(
            ed,
            if dark {
                w!("DarkMode_Explorer")
            } else {
                w!("Explorer")
            },
            PCWSTR::null(),
        );
        let _ = SetWindowSubclass(ed, Some(edit_subclass_proc), 1, hwnd.0 as usize);
        ed
    } else {
        HWND::default()
    };

    let items = notes_slice.map(|n| filter_notes(n, "")).unwrap_or_default();
    let d2d = init_d2d(hwnd, scale).ok();
    let st = Box::new(DialogState {
        kind,
        dark,
        scale,
        layout,
        font,
        edit_brush,
        edit_hwnd,
        todo: false,
        confirm_discard: false,
        error_msg: None,
        query: String::new(),
        items,
        selected_idx: 0,
        scroll: 0,
        confirm_total,
        confirm_preview,
        hover: HitZone::None,
        tracking_mouse: false,
        d2d,
    });
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(st) as isize);
    Ok(hwnd)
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
    #[test]
    fn d2d_dialog_layouts_have_no_overlapping_controls() {
        for kind in 0u8..=2 {
            let l = compute_layout(kind);
            assert!(l.cancel_btn.r < l.save_btn.l);
            assert!(l.save_btn.r <= l.w - PAD_X + 0.5);
            if let Some(tb) = l.todo_btn {
                let fb = l.full_btn.unwrap();
                assert!(tb.r < fb.l);
                assert!(fb.r < l.cancel_btn.l);
            }
            if let Some(lb) = l.list_box {
                assert!(lb.b < l.cancel_btn.t);
            }
        }
    }
}
