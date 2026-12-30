//! Embedded "便签" management view inside the Settings window (v0.5.22 / v0.5.23).
//!
//! Hosted as a child HWND covering the settings content viewport (mirroring `zone_editor_view.rs`).
//! Supports:
//! - `全部` note list with search, quick create, single-layer popup edit, `.md` export, version
//!   history drawer (last 10 versions + 1-click restore), pin to desktop, and 30-day trash.
//! - `待办汇总` cross-note open todo aggregate view (high-priority `!` items sorted first),
//!   with direct check-off, `!` priority toggle, and jump-to-note edit.
//! - `回收站` with restore, permanent delete, and empty-trash 2-click confirmation.
//! - Header `导出 ZIP` for full Markdown backup of all active notes.

use crate::kubai_icons::KubaiIcon;
use crate::platform_win::d2d_kit;
use crate::platform_win::icons;
pub use crate::platform_win::messages::WM_SETTINGS_ACTION_NOTES;
use crate::platform_win::typography::{with_wide_scratch, TypographyContext};
use crate::ui_model::{ThemePalette, UiRadius};
use chrono::{DateTime, Local, Utc};
use clipisland_core::notes::{NoteCounts, NoteFilter, TodoAggregateItem, NOTE_TRASH_RETENTION_DAYS};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::core::{w, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
    ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ELLIPSE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, InvalidateRect, SetBkColor,
    SetTextColor, HBRUSH, HDC, HFONT, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{SetWindowTheme, EM_SETLIMITTEXT, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetDlgItem, GetWindowLongPtrW,
    GetWindowTextLengthW, GetWindowTextW, IsWindow, KillTimer, LoadCursorW, MoveWindow,
    PostMessageW, RegisterClassW, SendMessageW, SetCursor, SetTimer, SetWindowLongPtrW,
    SetWindowTextW, ShowWindow, ES_AUTOHSCROLL, GWLP_USERDATA, HMENU, IDC_ARROW, IDC_HAND,
    SW_HIDE, SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_COMMAND, WM_CTLCOLOREDIT, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT, WM_SETCURSOR,
    WM_SETFONT, WM_SIZE, WM_TIMER, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    WS_TABSTOP, WS_VISIBLE,
};

const NOTES_VIEW_CLASS: PCWSTR = w!("ClipIslandNotesViewClass");
const ID_SEARCH: i32 = 501;
const EN_CHANGE: u32 = 0x0300;
const EM_SETCUEBANNER: u32 = 0x1501;
const TIMER_CONFIRM_RESET: usize = 9101;
const SEARCH_MAX_CHARS: usize = 120;

const ROW_H: f32 = 74.0;
const ROW_GAP: f32 = 8.0;
const ROW_STRIDE: f32 = ROW_H + ROW_GAP;
const TODO_ROW_H: f32 = 56.0;
const TODO_ROW_GAP: f32 = 6.0;
const TODO_ROW_STRIDE: f32 = TODO_ROW_H + TODO_ROW_GAP;
const LIST_TOP: f32 = 136.0;
const VERSION_LIST_TOP: f32 = 62.0;
const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone)]
pub struct NoteListItem {
    pub id: String,
    pub display_title: String,
    pub preview: String,
    pub todo_done: usize,
    pub todo_total: usize,
    pub high_priority_todos: usize,
    pub has_source_clip: bool,
    pub on_desktop: bool,
    pub updated_at: i64,
    pub deleted_at: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct NoteVersionItem {
    pub id: String,
    pub saved_at: i64,
    pub char_count: usize,
    pub preview: String,
}

#[derive(Debug, Clone)]
pub struct NoteVersionsSnapshot {
    pub note_id: String,
    pub note_title: String,
    pub versions: Vec<NoteVersionItem>,
}

#[derive(Debug, Clone, Default)]
pub struct NotesSnapshot {
    pub filter: NoteFilter,
    pub query: String,
    pub counts: NoteCounts,
    pub items: Vec<NoteListItem>,
    pub todos: Vec<TodoAggregateItem>,
    pub feedback: Option<String>,
}

#[derive(Debug, Clone)]
pub enum NotesCommand {
    Refresh {
        filter: NoteFilter,
        query: String,
    },
    CreateAndEdit {
        owner_hwnd_raw: isize,
        dark: bool,
    },
    EditNote {
        note_id: String,
        owner_hwnd_raw: isize,
        dark: bool,
    },
    PinToDesktop {
        note_id: String,
    },
    TrashNote {
        note_id: String,
    },
    RestoreNote {
        note_id: String,
    },
    DeleteForever {
        note_id: String,
    },
    EmptyTrash,
    ExportAllZip,
    ExportNoteMd {
        note_id: String,
    },
    LoadVersions {
        note_id: String,
    },
    RestoreVersion {
        note_id: String,
        version_id: String,
    },
    ToggleTodoChecked {
        note_id: String,
        line_idx: usize,
    },
    ToggleTodoPriority {
        note_id: String,
        line_idx: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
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

    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.l && x <= self.r && y >= self.t && y <= self.b
    }

    fn w(&self) -> f32 {
        (self.r - self.l).max(0.0)
    }

    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.l,
            top: self.t,
            right: self.r,
            bottom: self.b,
        }
    }
}

#[derive(Clone, Debug)]
struct NotesLayout {
    pad_x: f32,
    right: f32,
    new_btn: BoxD,
    export_zip_btn: BoxD,
    back_btn: BoxD,
    search_box: BoxD,
    search_edit: BoxD,
    search_clear: BoxD,
    chip_all: BoxD,
    chip_todos: BoxD,
    chip_trash: BoxD,
    empty_trash_btn: BoxD,
    feedback_rect: BoxD,
    list_top: f32,
    version_list_top: f32,
    list_bottom: f32,
}

fn compute_layout(cw: f32, ch: f32) -> NotesLayout {
    let pad_x = if cw < 420.0 { 14.0 } else { 24.0 };
    let right = (cw - pad_x).max(pad_x + 200.0);
    let new_btn = BoxD::new(right - 90.0, 17.0, right, 43.0);
    let export_zip_btn = BoxD::new(new_btn.l - 8.0 - 74.0, 17.0, new_btn.l - 8.0, 43.0);
    let back_btn = BoxD::new(pad_x, 17.0, pad_x + 68.0, 43.0);
    let search_box = BoxD::new(pad_x, 60.0, right, 92.0);
    let search_edit = BoxD::new(pad_x + 30.0, 67.0, (right - 30.0).max(pad_x + 80.0), 85.0);
    let search_clear = BoxD::new(right - 28.0, 62.0, right - 2.0, 90.0);

    let chip_gap = 6.0;
    let chip_t = 100.0;
    let chip_b = 126.0;
    let chip_all = BoxD::new(pad_x, chip_t, pad_x + 68.0, chip_b);
    let chip_todos = BoxD::new(
        chip_all.r + chip_gap,
        chip_t,
        chip_all.r + chip_gap + 96.0,
        chip_b,
    );
    let chip_trash = BoxD::new(
        chip_todos.r + chip_gap,
        chip_t,
        chip_todos.r + chip_gap + 76.0,
        chip_b,
    );
    let empty_trash_btn = BoxD::new(right - 84.0, chip_t, right, chip_b);
    let feedback_rect = BoxD::new((chip_trash.r + 8.0).min(right - 4.0), chip_t, right, chip_b);

    let list_top = LIST_TOP;
    let version_list_top = VERSION_LIST_TOP;
    let list_bottom = (ch - 10.0).max(list_top + 40.0);

    NotesLayout {
        pad_x,
        right,
        new_btn,
        export_zip_btn,
        back_btn,
        search_box,
        search_edit,
        search_clear,
        chip_all,
        chip_todos,
        chip_trash,
        empty_trash_btn,
        feedback_rect,
        list_top,
        version_list_top,
        list_bottom,
    }
}

#[derive(Clone, Copy, Debug)]
struct ActiveRowRects {
    card: BoxD,
    history_btn: BoxD,
    export_btn: BoxD,
    pin_btn: BoxD,
    trash_btn: BoxD,
    text_right: f32,
}

fn active_row_rects(layout: &NotesLayout, idx: usize) -> ActiveRowRects {
    let top = layout.list_top + idx as f32 * ROW_STRIDE;
    let card = BoxD::new(layout.pad_x, top, layout.right, top + ROW_H);
    let bt = top + 11.0;
    let bb = bt + 26.0;
    let gap = 5.0;
    let trash_btn = BoxD::new(card.r - 12.0 - 42.0, bt, card.r - 12.0, bb);
    let pin_btn = BoxD::new(trash_btn.l - gap - 62.0, bt, trash_btn.l - gap, bb);
    let export_btn = BoxD::new(pin_btn.l - gap - 42.0, bt, pin_btn.l - gap, bb);
    let history_btn = BoxD::new(export_btn.l - gap - 42.0, bt, export_btn.l - gap, bb);
    ActiveRowRects {
        card,
        history_btn,
        export_btn,
        pin_btn,
        trash_btn,
        text_right: (history_btn.l - 10.0).max(card.l + 70.0),
    }
}

#[derive(Clone, Copy, Debug)]
struct TodoRowRects {
    card: BoxD,
    check_hit: BoxD,
    prio_btn: BoxD,
    open_btn: BoxD,
    text_left: f32,
    text_right: f32,
}

fn todo_row_rects(layout: &NotesLayout, idx: usize) -> TodoRowRects {
    let top = layout.list_top + idx as f32 * TODO_ROW_STRIDE;
    let card = BoxD::new(layout.pad_x, top, layout.right, top + TODO_ROW_H);
    let check_hit = BoxD::new(card.l + 8.0, top + 10.0, card.l + 38.0, top + TODO_ROW_H - 10.0);
    let bt = top + 15.0;
    let bb = bt + 26.0;
    let open_btn = BoxD::new(card.r - 12.0 - 46.0, bt, card.r - 12.0, bb);
    let prio_btn = BoxD::new(open_btn.l - 6.0 - 28.0, bt, open_btn.l - 6.0, bb);
    TodoRowRects {
        card,
        check_hit,
        prio_btn,
        open_btn,
        text_left: check_hit.r + 4.0,
        text_right: (prio_btn.l - 10.0).max(check_hit.r + 40.0),
    }
}

#[derive(Clone, Copy, Debug)]
struct TrashRowRects {
    card: BoxD,
    restore_btn: BoxD,
    delete_btn: BoxD,
    text_right: f32,
}

fn trash_row_rects(layout: &NotesLayout, idx: usize) -> TrashRowRects {
    let top = layout.list_top + idx as f32 * ROW_STRIDE;
    let card = BoxD::new(layout.pad_x, top, layout.right, top + ROW_H);
    let bt = top + 11.0;
    let bb = bt + 26.0;
    let delete_btn = BoxD::new(card.r - 12.0 - 68.0, bt, card.r - 12.0, bb);
    let restore_btn = BoxD::new(delete_btn.l - 6.0 - 52.0, bt, delete_btn.l - 6.0, bb);
    TrashRowRects {
        card,
        restore_btn,
        delete_btn,
        text_right: (restore_btn.l - 10.0).max(card.l + 80.0),
    }
}

#[derive(Clone, Copy, Debug)]
struct VersionRowRects {
    card: BoxD,
    restore_btn: BoxD,
    text_right: f32,
}

fn version_row_rects(layout: &NotesLayout, idx: usize) -> VersionRowRects {
    let top = layout.version_list_top + idx as f32 * ROW_STRIDE;
    let card = BoxD::new(layout.pad_x, top, layout.right, top + ROW_H);
    let bt = top + 24.0;
    let bb = bt + 26.0;
    let restore_btn = BoxD::new(card.r - 12.0 - 78.0, bt, card.r - 12.0, bb);
    VersionRowRects {
        card,
        restore_btn,
        text_right: (restore_btn.l - 10.0).max(card.l + 80.0),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NotesHit {
    NewNote,
    ExportAllZip,
    ClearSearch,
    Filter(NoteFilter),
    EmptyTrash,
    RowEdit(usize),
    RowHistory(usize),
    RowExportMd(usize),
    RowPin(usize),
    RowTrash(usize),
    RowRestore(usize),
    RowDeleteForever(usize),
    RowCard(usize),
    TodoCheck(usize),
    TodoPriority(usize),
    TodoOpenNote(usize),
    VersionBack,
    VersionRestore(usize),
    None,
}

#[allow(clippy::too_many_arguments)]
fn hit_test(
    layout: &NotesLayout,
    in_versions: bool,
    versions_len: usize,
    filter: NoteFilter,
    has_query: bool,
    trash_count: usize,
    items_len: usize,
    todos_len: usize,
    scroll_y: f32,
    x: f32,
    y: f32,
) -> NotesHit {
    if in_versions {
        if layout.back_btn.contains(x, y) {
            return NotesHit::VersionBack;
        }
        if y < layout.version_list_top || y > layout.list_bottom {
            return NotesHit::None;
        }
        let list_y = y + scroll_y;
        for idx in 0..versions_len {
            let r = version_row_rects(layout, idx);
            if r.card.contains(x, list_y) {
                if r.restore_btn.contains(x, list_y) {
                    return NotesHit::VersionRestore(idx);
                }
                return NotesHit::None;
            }
        }
        return NotesHit::None;
    }

    if layout.new_btn.contains(x, y) {
        return NotesHit::NewNote;
    }
    if layout.export_zip_btn.contains(x, y) {
        return NotesHit::ExportAllZip;
    }
    if has_query && layout.search_clear.contains(x, y) {
        return NotesHit::ClearSearch;
    }
    if layout.chip_all.contains(x, y) {
        return NotesHit::Filter(NoteFilter::All);
    }
    if layout.chip_todos.contains(x, y) {
        return NotesHit::Filter(NoteFilter::OpenTodos);
    }
    if layout.chip_trash.contains(x, y) {
        return NotesHit::Filter(NoteFilter::Trash);
    }
    if filter == NoteFilter::Trash && trash_count > 0 && layout.empty_trash_btn.contains(x, y) {
        return NotesHit::EmptyTrash;
    }
    if y < layout.list_top || y > layout.list_bottom {
        return NotesHit::None;
    }
    let list_y = y + scroll_y;
    match filter {
        NoteFilter::OpenTodos => {
            for idx in 0..todos_len {
                let r = todo_row_rects(layout, idx);
                if r.card.contains(x, list_y) {
                    if r.check_hit.contains(x, list_y) {
                        return NotesHit::TodoCheck(idx);
                    }
                    if r.prio_btn.contains(x, list_y) {
                        return NotesHit::TodoPriority(idx);
                    }
                    if r.open_btn.contains(x, list_y) {
                        return NotesHit::TodoOpenNote(idx);
                    }
                    return NotesHit::TodoOpenNote(idx);
                }
            }
        }
        NoteFilter::Trash => {
            for idx in 0..items_len {
                let r = trash_row_rects(layout, idx);
                if r.card.contains(x, list_y) {
                    if r.restore_btn.contains(x, list_y) {
                        return NotesHit::RowRestore(idx);
                    }
                    if r.delete_btn.contains(x, list_y) {
                        return NotesHit::RowDeleteForever(idx);
                    }
                    return NotesHit::RowCard(idx);
                }
            }
        }
        NoteFilter::All => {
            for idx in 0..items_len {
                let r = active_row_rects(layout, idx);
                if r.card.contains(x, list_y) {
                    if r.history_btn.contains(x, list_y) {
                        return NotesHit::RowHistory(idx);
                    }
                    if r.export_btn.contains(x, list_y) {
                        return NotesHit::RowExportMd(idx);
                    }
                    if r.pin_btn.contains(x, list_y) {
                        return NotesHit::RowPin(idx);
                    }
                    if r.trash_btn.contains(x, list_y) {
                        return NotesHit::RowTrash(idx);
                    }
                    return NotesHit::RowEdit(idx);
                }
            }
        }
    }
    NotesHit::None
}

fn total_content_height(count: usize, stride: f32, gap: f32) -> f32 {
    if count == 0 {
        0.0
    } else {
        count as f32 * stride - gap + 8.0
    }
}

fn active_list_metrics(st: &NotesViewState, layout: &NotesLayout) -> (f32, f32, f32) {
    if let Some(ref v) = st.versions {
        let top = layout.version_list_top;
        let vp_h = (layout.list_bottom - top).max(1.0);
        let total = total_content_height(v.versions.len(), ROW_STRIDE, ROW_GAP);
        (top, vp_h, (total - vp_h).max(0.0))
    } else if st.snap.filter == NoteFilter::OpenTodos {
        let top = layout.list_top;
        let vp_h = (layout.list_bottom - top).max(1.0);
        let total = total_content_height(st.snap.todos.len(), TODO_ROW_STRIDE, TODO_ROW_GAP);
        (top, vp_h, (total - vp_h).max(0.0))
    } else {
        let top = layout.list_top;
        let vp_h = (layout.list_bottom - top).max(1.0);
        let total = total_content_height(st.snap.items.len(), ROW_STRIDE, ROW_GAP);
        (top, vp_h, (total - vp_h).max(0.0))
    }
}

#[derive(Clone, PartialEq, Eq)]
enum ConfirmAction {
    EmptyTrash,
    DeleteForever(String),
}

struct NotesD2d {
    _factory: ID2D1Factory,
    typo: TypographyContext,
    rt: ID2D1HwndRenderTarget,
    font_title: IDWriteTextFormat,
    font_body: IDWriteTextFormat,
    font_bold: IDWriteTextFormat,
    font_small: IDWriteTextFormat,
    font_btn_center: IDWriteTextFormat,
    round_stroke: Option<ID2D1StrokeStyle>,
}

struct NotesViewState {
    settings_hwnd: HWND,
    owner_hwnd: HWND,
    dark: bool,
    scale: f32,
    font: HFONT,
    field_brush: HBRUSH,
    snap: NotesSnapshot,
    versions: Option<NoteVersionsSnapshot>,
    scroll_y: f32,
    hover: NotesHit,
    tracking_mouse: bool,
    suppress_search_change: bool,
    confirm: Option<ConfirmAction>,
    d2d: Option<NotesD2d>,
}

thread_local! {
    static NOTES_HWND: RefCell<Option<HWND>> = const { RefCell::new(None) };
    static PENDING_COMMANDS: RefCell<Vec<NotesCommand>> = const { RefCell::new(Vec::new()) };
    static LAST_QUERY_STATE: RefCell<(NoteFilter, String)> = const { RefCell::new((NoteFilter::All, String::new())) };
}

pub fn is_open() -> bool {
    NOTES_HWND.with(|s| {
        let valid = s
            .borrow()
            .map(|h| unsafe { IsWindow(h).as_bool() })
            .unwrap_or(false);
        if !valid && s.borrow().is_some() {
            *s.borrow_mut() = None;
        }
        valid
    })
}

pub fn drain_commands() -> Vec<NotesCommand> {
    PENDING_COMMANDS.with(|q| std::mem::take(&mut *q.borrow_mut()))
}

pub fn current_query_state() -> (NoteFilter, String) {
    LAST_QUERY_STATE.with(|s| s.borrow().clone())
}

fn push_command(owner_hwnd: HWND, cmd: NotesCommand) {
    PENDING_COMMANDS.with(|q| q.borrow_mut().push(cmd));
    unsafe {
        if !owner_hwnd.0.is_null() && IsWindow(owner_hwnd).as_bool() {
            let _ = PostMessageW(owner_hwnd, WM_SETTINGS_ACTION_NOTES, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn open(settings_hwnd: HWND, owner_hwnd: HWND, dark: bool, nav_w: f32, top_bar_h: f32) {
    if is_open() {
        sync_bounds(settings_hwnd, nav_w, top_bar_h);
        set_dark(dark);
        return;
    }
    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else {
            return;
        };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(notes_wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: NOTES_VIEW_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let scale = GetDpiForWindow(settings_hwnd).max(96) as f32 / 96.0;
        let mut crc = RECT::default();
        let _ = GetClientRect(settings_hwnd, &mut crc);
        let child_x = (nav_w * scale).round() as i32;
        let child_y = (top_bar_h * scale).round() as i32;
        let child_w = ((crc.right - crc.left) - child_x).max(1);
        let child_h = ((crc.bottom - crc.top) - child_y).max(1);

        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            NOTES_VIEW_CLASS,
            w!("布吉岛便签"),
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
            child_x,
            child_y,
            child_w,
            child_h,
            settings_hwnd,
            None,
            hinst,
            None,
        ) else {
            return;
        };

        let font = CreateFontW(
            -(13.0 * scale).round() as i32,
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
        let field_brush = CreateSolidBrush(rgb_to_colorref(search_bg_rgb(dark)));
        let (init_filter, init_query) = current_query_state();

        let st = Box::new(NotesViewState {
            settings_hwnd,
            owner_hwnd,
            dark,
            scale,
            font,
            field_brush,
            snap: NotesSnapshot {
                filter: init_filter,
                query: init_query.clone(),
                ..Default::default()
            },
            versions: None,
            scroll_y: 0.0,
            hover: NotesHit::None,
            tracking_mouse: false,
            suppress_search_change: true,
            confirm: None,
            d2d: init_notes_d2d(hwnd).ok(),
        });
        let ptr = Box::into_raw(st);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        NOTES_HWND.with(|s| *s.borrow_mut() = Some(hwnd));

        create_search_edit(hwnd, &init_query, font, dark);
        position_search_edit(hwnd);
        (*ptr).suppress_search_change = false;

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = InvalidateRect(hwnd, None, false);
        push_command(
            owner_hwnd,
            NotesCommand::Refresh {
                filter: init_filter,
                query: init_query,
            },
        );
    }
}

pub fn close(settings_hwnd: HWND) {
    let hwnd = NOTES_HWND.with(|s| s.borrow_mut().take());
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
            if IsWindow(hwnd).as_bool() {
                let _ = DestroyWindow(hwnd);
            }
            if !settings_hwnd.0.is_null() && IsWindow(settings_hwnd).as_bool() {
                let _ = InvalidateRect(settings_hwnd, None, false);
            }
        }
    }
}

pub fn sync_bounds(settings_hwnd: HWND, nav_w: f32, top_bar_h: f32) {
    let Some(hwnd) = NOTES_HWND.with(|s| *s.borrow()) else {
        return;
    };
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            NOTES_HWND.with(|s| *s.borrow_mut() = None);
            return;
        }
        let scale = GetDpiForWindow(settings_hwnd).max(96) as f32 / 96.0;
        let mut crc = RECT::default();
        let _ = GetClientRect(settings_hwnd, &mut crc);
        let x = (nav_w * scale).round() as i32;
        let y = (top_bar_h * scale).round() as i32;
        let w = ((crc.right - crc.left) - x).max(1);
        let h = ((crc.bottom - crc.top) - y).max(1);
        if let Some(st) = state_mut(hwnd) {
            st.scale = scale;
            if let Some(ref d2d) = st.d2d {
                let dpi = (scale * 96.0).round();
                if dpi > 0.0 {
                    d2d.rt.SetDpi(dpi, dpi);
                }
            }
        }
        let _ = MoveWindow(hwnd, x, y, w, h, true);
    }
}

pub fn set_dark(dark: bool) {
    let Some(hwnd) = NOTES_HWND.with(|s| *s.borrow()) else {
        return;
    };
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        let changed = if let Some(st) = state_mut(hwnd) {
            if st.dark == dark {
                false
            } else {
                st.dark = dark;
                let old = st.field_brush;
                st.field_brush = CreateSolidBrush(rgb_to_colorref(search_bg_rgb(dark)));
                if !old.0.is_null() {
                    let _ = DeleteObject(old);
                }
                true
            }
        } else {
            false
        };
        if changed {
            if let Ok(edit) = GetDlgItem(hwnd, ID_SEARCH) {
                let theme = if dark {
                    w!("DarkMode_Explorer")
                } else {
                    w!("Explorer")
                };
                let _ = SetWindowTheme(edit, theme, PCWSTR::null());
                let _ = InvalidateRect(edit, None, true);
            }
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

pub fn update_snapshot(snap: NotesSnapshot) {
    let Some(hwnd) = NOTES_HWND.with(|s| *s.borrow()) else {
        return;
    };
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        let (cw, ch) = content_size_dip(hwnd);
        let layout = compute_layout(cw, ch);
        if let Some(st) = state_mut(hwnd) {
            let keep_feedback = snap.feedback.is_some();
            let prev_feedback = st.snap.feedback.clone();
            st.snap.filter = snap.filter;
            st.snap.counts = snap.counts;
            st.snap.items = snap.items;
            st.snap.todos = snap.todos;
            st.snap.feedback = if keep_feedback {
                snap.feedback
            } else {
                prev_feedback
            };
            if let Some(ref c) = st.confirm {
                let still_valid = match c {
                    ConfirmAction::EmptyTrash => {
                        st.snap.filter == NoteFilter::Trash && st.snap.counts.trash > 0
                    }
                    ConfirmAction::DeleteForever(id) => {
                        st.snap.filter == NoteFilter::Trash
                            && st.snap.items.iter().any(|it| &it.id == id)
                    }
                };
                if !still_valid {
                    st.confirm = None;
                    let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
                }
            }
            let (_, _, max_s) = active_list_metrics(st, &layout);
            st.scroll_y = st.scroll_y.clamp(0.0, max_s);
        }
        let _ = InvalidateRect(hwnd, None, false);
    }
}

/// Switches the Notes page into the inline Version History overlay for one note.
pub fn update_versions(snap: NoteVersionsSnapshot) {
    let Some(hwnd) = NOTES_HWND.with(|s| *s.borrow()) else {
        return;
    };
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        if let Some(st) = state_mut(hwnd) {
            st.versions = Some(snap);
            st.scroll_y = 0.0;
            st.hover = NotesHit::None;
            st.confirm = None;
            let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
        }
        if let Ok(ctl) = GetDlgItem(hwnd, ID_SEARCH) {
            let _ = ShowWindow(ctl, SW_HIDE);
        }
        let _ = InvalidateRect(hwnd, None, false);
    }
}

fn exit_versions_view(hwnd: HWND) {
    unsafe {
        if let Some(st) = state_mut(hwnd) {
            if st.versions.take().is_some() {
                st.scroll_y = 0.0;
                st.hover = NotesHit::None;
            }
        }
        if let Ok(ctl) = GetDlgItem(hwnd, ID_SEARCH) {
            let _ = ShowWindow(ctl, SW_SHOW);
        }
        let _ = InvalidateRect(hwnd, None, false);
    }
}

fn search_bg_rgb(dark: bool) -> [f32; 3] {
    if dark {
        [0.116, 0.124, 0.144]
    } else {
        [1.0, 1.0, 1.0]
    }
}

fn rgb_to_colorref(rgb: [f32; 3]) -> COLORREF {
    let r = (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u32;
    COLORREF(r | (g << 8) | (b << 16))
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

fn state(hwnd: HWND) -> Option<&'static NotesViewState> {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const NotesViewState;
        if ptr.is_null() {
            None
        } else {
            Some(&*ptr)
        }
    }
}

fn state_mut(hwnd: HWND) -> Option<&'static mut NotesViewState> {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut NotesViewState;
        if ptr.is_null() {
            None
        } else {
            Some(&mut *ptr)
        }
    }
}

fn content_size_dip(hwnd: HWND) -> (f32, f32) {
    let scale = state(hwnd).map(|s| s.scale).unwrap_or(1.0).max(0.5);
    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        (
            (rc.right - rc.left).max(1) as f32 / scale,
            (rc.bottom - rc.top).max(1) as f32 / scale,
        )
    }
}

unsafe fn init_notes_d2d(hwnd: HWND) -> windows::core::Result<NotesD2d> {
    let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
    let typo = TypographyContext::shared()?;
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let rt = factory.CreateHwndRenderTarget(
        &D2D1_RENDER_TARGET_PROPERTIES::default(),
        &D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U {
                width: (rc.right - rc.left).max(1) as u32,
                height: (rc.bottom - rc.top).max(1) as u32,
            },
            ..Default::default()
        },
    )?;
    let dpi = GetDpiForWindow(hwnd);
    if dpi > 0 {
        rt.SetDpi(dpi as f32, dpi as f32);
    }
    let mk = |size: f32, weight: DWRITE_FONT_WEIGHT| -> windows::core::Result<IDWriteTextFormat> {
        let f = typo.create_ui_format(weight, size)?;
        let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        typo.apply_ellipsis_trimming(&f);
        Ok(f)
    };
    let font_title = mk(16.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
    let font_body = mk(12.0, DWRITE_FONT_WEIGHT_NORMAL)?;
    let font_bold = mk(13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
    let font_small = mk(11.0, DWRITE_FONT_WEIGHT_NORMAL)?;
    let font_btn_center = mk(11.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
    let _ = font_btn_center.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
    let round_stroke = icons::create_round_stroke_style(&factory);
    Ok(NotesD2d {
        _factory: factory,
        typo,
        rt,
        font_title,
        font_body,
        font_bold,
        font_small,
        font_btn_center,
        round_stroke,
    })
}

unsafe fn create_search_edit(parent: HWND, initial: &str, font: HFONT, dark: bool) {
    let wide: Vec<u16> = OsStr::new(initial).encode_wide().chain(Some(0)).collect();
    let edit = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("EDIT"),
        PCWSTR(wide.as_ptr()),
        WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32),
        0,
        0,
        10,
        10,
        parent,
        HMENU(ID_SEARCH as isize as *mut core::ffi::c_void),
        GetModuleHandleW(None).unwrap_or_default(),
        None,
    )
    .unwrap_or_default();
    if !edit.is_invalid() {
        let _ = SendMessageW(edit, WM_SETFONT, WPARAM(font.0 as isize as usize), LPARAM(1));
        let _ = SendMessageW(edit, EM_SETLIMITTEXT, WPARAM(SEARCH_MAX_CHARS), LPARAM(0));
        let cue: Vec<u16> = OsStr::new("搜索便签标题、正文或待办…")
            .encode_wide()
            .chain(Some(0))
            .collect();
        let _ = SendMessageW(
            edit,
            EM_SETCUEBANNER,
            WPARAM(1),
            LPARAM(cue.as_ptr() as isize),
        );
        let theme = if dark {
            w!("DarkMode_Explorer")
        } else {
            w!("Explorer")
        };
        let _ = SetWindowTheme(edit, theme, PCWSTR::null());
    }
}

unsafe fn position_search_edit(hwnd: HWND) {
    let scale = state(hwnd).map(|s| s.scale).unwrap_or(1.0);
    let (cw, ch) = content_size_dip(hwnd);
    let layout = compute_layout(cw, ch);
    if let Ok(ctl) = GetDlgItem(hwnd, ID_SEARCH) {
        let r = layout.search_edit;
        let _ = MoveWindow(
            ctl,
            (r.l * scale).round() as i32,
            (r.t * scale).round() as i32,
            (r.w().max(24.0) * scale).round() as i32,
            ((r.b - r.t).max(16.0) * scale).round() as i32,
            true,
        );
    }
}

fn read_search_text(hwnd: HWND) -> String {
    unsafe {
        let Ok(ctl) = GetDlgItem(hwnd, ID_SEARCH) else {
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

fn set_search_text(hwnd: HWND, text: &str) {
    unsafe {
        if let Some(st) = state_mut(hwnd) {
            st.suppress_search_change = true;
        }
        if let Ok(ctl) = GetDlgItem(hwnd, ID_SEARCH) {
            let wide: Vec<u16> = OsStr::new(text).encode_wide().chain(Some(0)).collect();
            let _ = SetWindowTextW(ctl, PCWSTR(wide.as_ptr()));
        }
        if let Some(st) = state_mut(hwnd) {
            st.suppress_search_change = false;
        }
    }
}

fn format_note_time(ts_ms: i64, now_ms: i64) -> String {
    let Some(dt_utc) = DateTime::from_timestamp_millis(ts_ms) else {
        return String::new();
    };
    let Some(now_utc) = DateTime::from_timestamp_millis(now_ms) else {
        return String::new();
    };
    let dt = dt_utc.with_timezone(&Local);
    let now = now_utc.with_timezone(&Local);
    if dt.date_naive() == now.date_naive() {
        format!("今天 {}", dt.format("%H:%M"))
    } else if now.date_naive().pred_opt() == Some(dt.date_naive()) {
        format!("昨天 {}", dt.format("%H:%M"))
    } else {
        dt.format("%m-%d %H:%M").to_string()
    }
}

fn build_meta_line(item: &NoteListItem, now_ms: i64) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(5);
    if let Some(deleted_at) = item.deleted_at {
        let elapsed_days = (now_ms - deleted_at).max(0) / DAY_MS;
        let remain = (NOTE_TRASH_RETENTION_DAYS - elapsed_days).max(0);
        parts.push(format!("回收站 · 剩余 {remain} 天"));
    } else {
        parts.push(format_note_time(item.updated_at, now_ms));
    }
    if item.todo_total > 0 {
        parts.push(format!("待办 {}/{}", item.todo_done, item.todo_total));
    }
    if item.high_priority_todos > 0 && item.deleted_at.is_none() {
        parts.push(format!("! 高优 {}", item.high_priority_todos));
    }
    if item.on_desktop && item.deleted_at.is_none() {
        parts.push("桌面已显示".to_string());
    }
    if item.has_source_clip {
        parts.push("来自剪贴板".to_string());
    }
    parts.join(" · ")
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

fn paint_notes_view(st: &NotesViewState) -> bool {
    let Some(ref d2d) = st.d2d else {
        return false;
    };
    unsafe {
        let rt = &d2d.rt;
        let sz = rt.GetSize();
        let cw = sz.width.max(1.0);
        let ch = sz.height.max(1.0);
        let layout = compute_layout(cw, ch);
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
        let card_bg = if st.dark {
            [1.0, 1.0, 1.0, 0.045]
        } else {
            [1.0, 1.0, 1.0, 0.92]
        };
        let Some(b_card) = mk_brush(rt, card_bg) else {
            return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
        };
        let row_border = if st.dark {
            [1.0, 1.0, 1.0, 0.08]
        } else {
            [0.059, 0.090, 0.165, 0.08]
        };
        let b_border = mk_brush(rt, row_border);
        let b_hov = mk_brush(rt, pal.row_hover);
        let soft_btn_bg = if st.dark {
            [1.0, 1.0, 1.0, 0.08]
        } else {
            [0.059, 0.090, 0.165, 0.055]
        };
        let soft_btn_hov = if st.dark {
            [1.0, 1.0, 1.0, 0.14]
        } else {
            [0.059, 0.090, 0.165, 0.10]
        };
        let now_ms = Utc::now().timestamp_millis();

        // -----------------------------------------------------------------
        // Mode A: Inline Version History Overlay
        // -----------------------------------------------------------------
        if let Some(ref vers) = st.versions {
            draw_btn(
                rt,
                &d2d.font_btn_center,
                layout.back_btn,
                "← 返回",
                if st.hover == NotesHit::VersionBack {
                    soft_btn_hov
                } else {
                    soft_btn_bg
                },
                pal.ink_primary,
                None,
            );
            let hdr = format!("{} · 历史版本 ({}/10)", vers.note_title, vers.versions.len());
            draw_str(
                rt,
                &d2d.font_title,
                &hdr,
                D2D_RECT_F {
                    left: layout.back_btn.r + 12.0,
                    top: 18.0,
                    right: layout.right,
                    bottom: 46.0,
                },
                &b_ink1,
            );
            rt.DrawLine(
                D2D_POINT_2F {
                    x: layout.pad_x,
                    y: 50.0,
                },
                D2D_POINT_2F {
                    x: layout.right,
                    y: 50.0,
                },
                &b_hair,
                1.0,
                None,
            );

            let clip_rect = D2D_RECT_F {
                left: 0.0,
                top: layout.version_list_top,
                right: cw,
                bottom: layout.list_bottom,
            };
            rt.PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            rt.SetTransform(&Matrix3x2::translation(0.0, -st.scroll_y));

            if vers.versions.is_empty() {
                let _ = d2d.font_body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                draw_str(
                    rt,
                    &d2d.font_body,
                    "该便签尚无历史版本（每次编辑保存会自动留存最近 10 个版本）",
                    D2D_RECT_F {
                        left: layout.pad_x,
                        top: layout.version_list_top + 48.0,
                        right: layout.right,
                        bottom: layout.version_list_top + 88.0,
                    },
                    &b_ink3,
                );
                let _ = d2d.font_body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            } else {
                for (idx, v) in vers.versions.iter().enumerate() {
                    let r = version_row_rects(&layout, idx);
                    if r.card.b < layout.version_list_top + st.scroll_y - 4.0
                        || r.card.t > layout.list_bottom + st.scroll_y + 4.0
                    {
                        continue;
                    }
                    let rr = D2D1_ROUNDED_RECT {
                        rect: r.card.d2d(),
                        radiusX: UiRadius::CARD,
                        radiusY: UiRadius::CARD,
                    };
                    rt.FillRoundedRectangle(&rr, &b_card);
                    if st.hover == NotesHit::VersionRestore(idx) {
                        if let Some(ref bh) = b_hov {
                            rt.FillRoundedRectangle(&rr, bh);
                        }
                    }
                    if let Some(ref bb) = b_border {
                        rt.DrawRoundedRectangle(&rr, bb, 1.0, None);
                    }
                    let text_l = r.card.l + 14.0;
                    let title_line = format!(
                        "版本 #{} · {} · {} 字",
                        vers.versions.len() - idx,
                        format_note_time(v.saved_at, now_ms),
                        v.char_count
                    );
                    draw_str(
                        rt,
                        &d2d.font_bold,
                        &title_line,
                        D2D_RECT_F {
                            left: text_l,
                            top: r.card.t + 12.0,
                            right: r.text_right,
                            bottom: r.card.t + 32.0,
                        },
                        &b_ink1,
                    );
                    let prev = if v.preview.is_empty() {
                        "（空内容）"
                    } else {
                        v.preview.as_str()
                    };
                    draw_str(
                        rt,
                        &d2d.font_body,
                        prev,
                        D2D_RECT_F {
                            left: text_l,
                            top: r.card.t + 36.0,
                            right: r.text_right,
                            bottom: r.card.t + 60.0,
                        },
                        &b_ink2,
                    );
                    draw_btn(
                        rt,
                        &d2d.font_btn_center,
                        r.restore_btn,
                        "恢复此版本",
                        if st.hover == NotesHit::VersionRestore(idx) {
                            pal.accent
                        } else {
                            [pal.accent[0], pal.accent[1], pal.accent[2], 0.14]
                        },
                        if st.hover == NotesHit::VersionRestore(idx) {
                            [1.0, 1.0, 1.0, 1.0]
                        } else {
                            pal.accent
                        },
                        None,
                    );
                }
            }

            rt.SetTransform(&Matrix3x2::identity());
            rt.PopAxisAlignedClip();
            draw_scrollbar(rt, st, &layout, cw);
            let _ = &d2d.typo;
            return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
        }

        // -----------------------------------------------------------------
        // Mode B: Main Notes / Todo Aggregate / Trash View
        // -----------------------------------------------------------------
        draw_str(
            rt,
            &d2d.font_title,
            "便签",
            D2D_RECT_F {
                left: layout.pad_x,
                top: 18.0,
                right: (layout.export_zip_btn.l - 12.0).max(layout.pad_x + 48.0),
                bottom: 46.0,
            },
            &b_ink1,
        );
        draw_btn(
            rt,
            &d2d.font_btn_center,
            layout.export_zip_btn,
            "导出 ZIP",
            if st.hover == NotesHit::ExportAllZip {
                soft_btn_hov
            } else {
                soft_btn_bg
            },
            pal.ink_primary,
            None,
        );
        let new_bg = if st.hover == NotesHit::NewNote {
            [pal.accent[0], pal.accent[1], pal.accent[2], 0.88]
        } else {
            pal.accent
        };
        draw_btn(
            rt,
            &d2d.font_btn_center,
            layout.new_btn,
            "+ 新建便签",
            new_bg,
            [1.0, 1.0, 1.0, 1.0],
            None,
        );
        rt.DrawLine(
            D2D_POINT_2F {
                x: layout.pad_x,
                y: 50.0,
            },
            D2D_POINT_2F {
                x: layout.right,
                y: 50.0,
            },
            &b_hair,
            1.0,
            None,
        );

        // 2. Search box chrome
        let s_rr = D2D1_ROUNDED_RECT {
            rect: layout.search_box.d2d(),
            radiusX: UiRadius::CONTROL,
            radiusY: UiRadius::CONTROL,
        };
        let [sr, sg, sb] = search_bg_rgb(st.dark);
        if let Some(b_sbg) = mk_brush(rt, [sr, sg, sb, 1.0]) {
            rt.FillRoundedRectangle(&s_rr, &b_sbg);
        }
        let s_border = if st.dark {
            [1.0, 1.0, 1.0, 0.14]
        } else {
            [0.059, 0.090, 0.165, 0.14]
        };
        if let Some(b_sb) = mk_brush(rt, s_border) {
            rt.DrawRoundedRectangle(&s_rr, &b_sb, 1.0, None);
        }
        let rt_base: ID2D1RenderTarget = rt.clone().into();
        icons::draw_kubai_icon(
            &rt_base,
            KubaiIcon::Search,
            layout.search_box.l + 10.0,
            layout.search_box.t + 9.0,
            14.0,
            &b_ink3,
            d2d.round_stroke.as_ref(),
            false,
        );
        if !st.snap.query.is_empty() {
            let clr_brush = if st.hover == NotesHit::ClearSearch {
                &b_ink1
            } else {
                &b_ink3
            };
            icons::draw_kubai_icon(
                &rt_base,
                KubaiIcon::Close,
                layout.search_clear.l + 6.0,
                layout.search_clear.t + 7.5,
                13.0,
                clr_brush,
                d2d.round_stroke.as_ref(),
                false,
            );
        }

        // 3. Filter chips row
        let chips = [
            (
                NoteFilter::All,
                layout.chip_all,
                format!("全部 ({})", st.snap.counts.all),
            ),
            (
                NoteFilter::OpenTodos,
                layout.chip_todos,
                format!("待办汇总 ({})", st.snap.counts.open_todo_items),
            ),
            (
                NoteFilter::Trash,
                layout.chip_trash,
                format!("回收站 ({})", st.snap.counts.trash),
            ),
        ];
        for (filter, rect, label) in chips {
            let active = st.snap.filter == filter;
            let hovered = st.hover == NotesHit::Filter(filter);
            let bg = if active {
                pal.accent
            } else if hovered {
                pal.row_hover
            } else {
                pal.row_selected
            };
            let fg = if active {
                [1.0, 1.0, 1.0, 1.0]
            } else {
                pal.ink_secondary
            };
            draw_btn(rt, &d2d.font_btn_center, rect, &label, bg, fg, None);
        }

        if st.snap.filter == NoteFilter::Trash && st.snap.counts.trash > 0 {
            let confirming = matches!(st.confirm, Some(ConfirmAction::EmptyTrash));
            let hovered = st.hover == NotesHit::EmptyTrash;
            let bg = if confirming {
                pal.status_danger
            } else if hovered {
                [
                    pal.status_danger[0],
                    pal.status_danger[1],
                    pal.status_danger[2],
                    0.22,
                ]
            } else {
                [
                    pal.status_danger[0],
                    pal.status_danger[1],
                    pal.status_danger[2],
                    0.12,
                ]
            };
            let fg = if confirming {
                [1.0, 1.0, 1.0, 1.0]
            } else {
                pal.status_danger
            };
            draw_btn(
                rt,
                &d2d.font_btn_center,
                layout.empty_trash_btn,
                if confirming { "确认清空？" } else { "清空回收站" },
                bg,
                fg,
                None,
            );
        } else if let Some(ref fb) = st.snap.feedback {
            let _ = d2d.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
            draw_str(rt, &d2d.font_small, fb, layout.feedback_rect.d2d(), &b_accent);
            let _ = d2d.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        }

        // 4. Scrollable content viewport
        let clip_rect = D2D_RECT_F {
            left: 0.0,
            top: layout.list_top,
            right: cw,
            bottom: layout.list_bottom,
        };
        rt.PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        rt.SetTransform(&Matrix3x2::translation(0.0, -st.scroll_y));

        if st.snap.filter == NoteFilter::OpenTodos {
            if st.snap.todos.is_empty() {
                let msg = if !st.snap.query.trim().is_empty() {
                    "没有匹配的待办事项"
                } else {
                    "暂无未完成待办（在便签中输入「- [ ] ! 任务」可标记高优置顶）"
                };
                let _ = d2d.font_body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                draw_str(
                    rt,
                    &d2d.font_body,
                    msg,
                    D2D_RECT_F {
                        left: layout.pad_x,
                        top: layout.list_top + 48.0,
                        right: layout.right,
                        bottom: layout.list_top + 88.0,
                    },
                    &b_ink3,
                );
                let _ = d2d.font_body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            } else {
                let prio_col = pal.status_danger;
                let prio_soft = [prio_col[0], prio_col[1], prio_col[2], 0.16];
                let b_prio = mk_brush(rt, prio_col);
                let b_prio_soft = mk_brush(rt, prio_soft);

                for (idx, todo) in st.snap.todos.iter().enumerate() {
                    let r = todo_row_rects(&layout, idx);
                    if r.card.b < layout.list_top + st.scroll_y - 4.0
                        || r.card.t > layout.list_bottom + st.scroll_y + 4.0
                    {
                        continue;
                    }
                    let rr = D2D1_ROUNDED_RECT {
                        rect: r.card.d2d(),
                        radiusX: UiRadius::CARD,
                        radiusY: UiRadius::CARD,
                    };
                    let is_hov = matches!(
                        st.hover,
                        NotesHit::TodoCheck(i)
                            | NotesHit::TodoPriority(i)
                            | NotesHit::TodoOpenNote(i)
                            if i == idx
                    );
                    rt.FillRoundedRectangle(&rr, &b_card);
                    if is_hov {
                        if let Some(ref bh) = b_hov {
                            rt.FillRoundedRectangle(&rr, bh);
                        }
                    }
                    if let Some(ref bb) = b_border {
                        rt.DrawRoundedRectangle(&rr, bb, 1.0, None);
                    }
                    // High-priority left bar
                    if todo.high_priority {
                        if let Some(ref bp) = b_prio {
                            let srr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: r.card.l + 1.0,
                                    top: r.card.t + 10.0,
                                    right: r.card.l + 4.0,
                                    bottom: r.card.b - 10.0,
                                },
                                radiusX: 1.5,
                                radiusY: 1.5,
                            };
                            rt.FillRoundedRectangle(&srr, bp);
                        }
                    }
                    // Clickable checkbox circle
                    let cx = (r.check_hit.l + r.check_hit.r) * 0.5;
                    let cy = (r.card.t + r.card.b) * 0.5;
                    let check_hov = st.hover == NotesHit::TodoCheck(idx);
                    if check_hov {
                        if let Some(b_ch) = mk_brush(rt, [pal.accent[0], pal.accent[1], pal.accent[2], 0.16]) {
                            rt.FillEllipse(
                                &D2D1_ELLIPSE {
                                    point: D2D_POINT_2F { x: cx, y: cy },
                                    radiusX: 11.0,
                                    radiusY: 11.0,
                                },
                                &b_ch,
                            );
                        }
                    }
                    let ring_brush = if check_hov {
                        &b_accent
                    } else if todo.high_priority {
                        b_prio.as_ref().unwrap_or(&b_ink3)
                    } else {
                        &b_ink3
                    };
                    rt.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: cx, y: cy },
                            radiusX: 7.0,
                            radiusY: 7.0,
                        },
                        ring_brush,
                        if todo.high_priority || check_hov { 1.7 } else { 1.4 },
                        None,
                    );

                    // Title + optional `!` badge
                    let mut text_x = r.text_left;
                    if todo.high_priority {
                        let badge = D2D_RECT_F {
                            left: text_x,
                            top: r.card.t + 10.0,
                            right: text_x + 16.0,
                            bottom: r.card.t + 26.0,
                        };
                        if let Some(ref bs) = b_prio_soft {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: badge,
                                    radiusX: 4.0,
                                    radiusY: 4.0,
                                },
                                bs,
                            );
                        }
                        if let Some(ref bp) = b_prio {
                            draw_str(rt, &d2d.font_btn_center, "!", badge, bp);
                        }
                        text_x += 20.0;
                    }
                    draw_str(
                        rt,
                        &d2d.font_bold,
                        &todo.text,
                        D2D_RECT_F {
                            left: text_x,
                            top: r.card.t + 8.0,
                            right: r.text_right,
                            bottom: r.card.t + 29.0,
                        },
                        &b_ink1,
                    );
                    let src_label = format!("来自：{}", todo.note_title);
                    draw_str(
                        rt,
                        &d2d.font_small,
                        &src_label,
                        D2D_RECT_F {
                            left: r.text_left,
                            top: r.card.t + 30.0,
                            right: r.text_right,
                            bottom: r.card.t + 48.0,
                        },
                        &b_ink3,
                    );

                    // Right action buttons: `!` priority toggle + `打开`
                    let p_bg = if todo.high_priority {
                        prio_soft
                    } else if st.hover == NotesHit::TodoPriority(idx) {
                        soft_btn_hov
                    } else {
                        soft_btn_bg
                    };
                    let p_fg = if todo.high_priority {
                        prio_col
                    } else {
                        pal.ink_secondary
                    };
                    draw_btn(rt, &d2d.font_btn_center, r.prio_btn, "!", p_bg, p_fg, None);
                    draw_btn(
                        rt,
                        &d2d.font_btn_center,
                        r.open_btn,
                        "打开",
                        if st.hover == NotesHit::TodoOpenNote(idx) {
                            soft_btn_hov
                        } else {
                            soft_btn_bg
                        },
                        pal.ink_primary,
                        None,
                    );
                }
            }
        } else if st.snap.items.is_empty() {
            let msg = if !st.snap.query.trim().is_empty() {
                "没有匹配的便签"
            } else {
                match st.snap.filter {
                    NoteFilter::All => "还没有便签，点右上角「+ 新建便签」或在岛内右键发送",
                    NoteFilter::OpenTodos => "没有未完成的待办便签",
                    NoteFilter::Trash => "回收站为空（删除的便签会在此保留 30 天）",
                }
            };
            let _ = d2d.font_body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            draw_str(
                rt,
                &d2d.font_body,
                msg,
                D2D_RECT_F {
                    left: layout.pad_x,
                    top: layout.list_top + 48.0,
                    right: layout.right,
                    bottom: layout.list_top + 88.0,
                },
                &b_ink3,
            );
            let _ = d2d.font_body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        } else {
            for (idx, item) in st.snap.items.iter().enumerate() {
                let top = layout.list_top + idx as f32 * ROW_STRIDE;
                if top + ROW_H < layout.list_top + st.scroll_y - 4.0
                    || top > layout.list_bottom + st.scroll_y + 4.0
                {
                    continue;
                }
                let card = BoxD::new(layout.pad_x, top, layout.right, top + ROW_H);
                let rr = D2D1_ROUNDED_RECT {
                    rect: card.d2d(),
                    radiusX: UiRadius::CARD,
                    radiusY: UiRadius::CARD,
                };
                let is_row_hover = matches!(
                    st.hover,
                    NotesHit::RowEdit(i)
                        | NotesHit::RowHistory(i)
                        | NotesHit::RowExportMd(i)
                        | NotesHit::RowPin(i)
                        | NotesHit::RowTrash(i)
                        | NotesHit::RowRestore(i)
                        | NotesHit::RowDeleteForever(i)
                        | NotesHit::RowCard(i)
                        if i == idx
                );
                rt.FillRoundedRectangle(&rr, &b_card);
                if is_row_hover {
                    if let Some(ref bh) = b_hov {
                        rt.FillRoundedRectangle(&rr, bh);
                    }
                }
                if let Some(ref bb) = b_border {
                    rt.DrawRoundedRectangle(&rr, bb, 1.0, None);
                }

                // Subtle 3px left accent strip for high-priority / desktop-linked / open-todo notes
                let has_open = item.todo_total > item.todo_done;
                if item.deleted_at.is_none()
                    && (item.high_priority_todos > 0 || item.on_desktop || has_open)
                {
                    let strip_col = if item.high_priority_todos > 0 {
                        pal.status_danger
                    } else if item.on_desktop {
                        pal.accent
                    } else {
                        [pal.accent[0], pal.accent[1], pal.accent[2], 0.45]
                    };
                    if let Some(b_strip) = mk_brush(rt, strip_col) {
                        let srr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: card.l + 1.0,
                                top: card.t + 12.0,
                                right: card.l + 4.0,
                                bottom: card.b - 12.0,
                            },
                            radiusX: 1.5,
                            radiusY: 1.5,
                        };
                        rt.FillRoundedRectangle(&srr, &b_strip);
                    }
                }

                let text_l = card.l + 14.0;
                let preview_text = if item.preview.is_empty() {
                    "（空便签）"
                } else {
                    item.preview.as_str()
                };
                let meta_text = build_meta_line(item, now_ms);

                if st.snap.filter == NoteFilter::Trash {
                    let r = trash_row_rects(&layout, idx);
                    draw_str(
                        rt,
                        &d2d.font_bold,
                        &item.display_title,
                        D2D_RECT_F {
                            left: text_l,
                            top: top + 10.0,
                            right: r.text_right,
                            bottom: top + 30.0,
                        },
                        &b_ink1,
                    );
                    draw_btn(
                        rt,
                        &d2d.font_btn_center,
                        r.restore_btn,
                        "恢复",
                        if st.hover == NotesHit::RowRestore(idx) {
                            soft_btn_hov
                        } else {
                            soft_btn_bg
                        },
                        pal.ink_primary,
                        None,
                    );
                    let confirming = matches!(
                        &st.confirm,
                        Some(ConfirmAction::DeleteForever(id)) if id == &item.id
                    );
                    let del_bg = if confirming {
                        pal.status_danger
                    } else if st.hover == NotesHit::RowDeleteForever(idx) {
                        [
                            pal.status_danger[0],
                            pal.status_danger[1],
                            pal.status_danger[2],
                            0.22,
                        ]
                    } else {
                        [
                            pal.status_danger[0],
                            pal.status_danger[1],
                            pal.status_danger[2],
                            0.12,
                        ]
                    };
                    draw_btn(
                        rt,
                        &d2d.font_btn_center,
                        r.delete_btn,
                        if confirming { "确认删除" } else { "彻底删除" },
                        del_bg,
                        if confirming {
                            [1.0, 1.0, 1.0, 1.0]
                        } else {
                            pal.status_danger
                        },
                        None,
                    );
                } else {
                    let r = active_row_rects(&layout, idx);
                    draw_str(
                        rt,
                        &d2d.font_bold,
                        &item.display_title,
                        D2D_RECT_F {
                            left: text_l,
                            top: top + 10.0,
                            right: r.text_right,
                            bottom: top + 30.0,
                        },
                        &b_ink1,
                    );
                    draw_btn(
                        rt,
                        &d2d.font_btn_center,
                        r.history_btn,
                        "历史",
                        if st.hover == NotesHit::RowHistory(idx) {
                            soft_btn_hov
                        } else {
                            soft_btn_bg
                        },
                        pal.ink_secondary,
                        None,
                    );
                    draw_btn(
                        rt,
                        &d2d.font_btn_center,
                        r.export_btn,
                        "导出",
                        if st.hover == NotesHit::RowExportMd(idx) {
                            soft_btn_hov
                        } else {
                            soft_btn_bg
                        },
                        pal.ink_secondary,
                        None,
                    );
                    let pin_bg = if item.on_desktop {
                        [pal.accent[0], pal.accent[1], pal.accent[2], 0.14]
                    } else if st.hover == NotesHit::RowPin(idx) {
                        soft_btn_hov
                    } else {
                        soft_btn_bg
                    };
                    let pin_fg = if item.on_desktop {
                        pal.accent
                    } else {
                        pal.ink_secondary
                    };
                    draw_btn(
                        rt,
                        &d2d.font_btn_center,
                        r.pin_btn,
                        if item.on_desktop { "已在桌面" } else { "放到桌面" },
                        pin_bg,
                        pin_fg,
                        None,
                    );
                    draw_btn(
                        rt,
                        &d2d.font_btn_center,
                        r.trash_btn,
                        "删除",
                        if st.hover == NotesHit::RowTrash(idx) {
                            [
                                pal.status_danger[0],
                                pal.status_danger[1],
                                pal.status_danger[2],
                                0.18,
                            ]
                        } else {
                            soft_btn_bg
                        },
                        if st.hover == NotesHit::RowTrash(idx) {
                            pal.status_danger
                        } else {
                            pal.ink_secondary
                        },
                        None,
                    );
                }

                draw_str(
                    rt,
                    &d2d.font_body,
                    preview_text,
                    D2D_RECT_F {
                        left: text_l,
                        top: top + 33.0,
                        right: card.r - 14.0,
                        bottom: top + 51.0,
                    },
                    &b_ink2,
                );
                draw_str(
                    rt,
                    &d2d.font_small,
                    &meta_text,
                    D2D_RECT_F {
                        left: text_l,
                        top: top + 51.0,
                        right: card.r - 14.0,
                        bottom: top + 68.0,
                    },
                    &b_ink3,
                );
            }
        }

        rt.SetTransform(&Matrix3x2::identity());
        rt.PopAxisAlignedClip();
        draw_scrollbar(rt, st, &layout, cw);

        let _ = &d2d.typo;
        d2d_kit::is_device_lost(&rt.EndDraw(None, None))
    }
}

unsafe fn draw_scrollbar(
    rt: &ID2D1HwndRenderTarget,
    st: &NotesViewState,
    layout: &NotesLayout,
    cw: f32,
) {
    let (top, vp_h, max_s) = active_list_metrics(st, layout);
    if max_s <= 0.5 {
        return;
    }
    let total_h = (vp_h + max_s).max(vp_h);
    let max_thumb = (vp_h * 0.75).max(1.0);
    let thumb_h = ((vp_h / total_h) * vp_h).clamp(28.0_f32.min(max_thumb), max_thumb);
    let frac = (st.scroll_y / max_s).clamp(0.0, 1.0);
    let thumb_y = top + frac * (vp_h - thumb_h);
    let thumb_rgba = if st.dark {
        [1.0, 1.0, 1.0, 0.22]
    } else {
        [0.06, 0.09, 0.16, 0.18]
    };
    if let Some(b_thumb) = mk_brush(rt, thumb_rgba) {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cw - 6.0,
                    top: thumb_y,
                    right: cw - 2.0,
                    bottom: thumb_y + thumb_h,
                },
                radiusX: 2.0,
                radiusY: 2.0,
            },
            &b_thumb,
        );
    }
}

unsafe fn arm_confirm_timer(hwnd: HWND) {
    let _ = SetTimer(hwnd, TIMER_CONFIRM_RESET, 3000, None);
}

unsafe fn handle_click(hwnd: HWND, hit: NotesHit) {
    let Some(st) = state_mut(hwnd) else {
        return;
    };
    let owner = st.owner_hwnd;
    let settings_raw = st.settings_hwnd.0 as isize;
    let dark = st.dark;
    match hit {
        NotesHit::VersionBack => {
            exit_versions_view(hwnd);
        }
        NotesHit::VersionRestore(idx) => {
            if let Some(ref vers) = st.versions {
                if let Some(v) = vers.versions.get(idx) {
                    let note_id = vers.note_id.clone();
                    let version_id = v.id.clone();
                    exit_versions_view(hwnd);
                    push_command(owner, NotesCommand::RestoreVersion { note_id, version_id });
                }
            }
        }
        NotesHit::NewNote => {
            st.confirm = None;
            let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
            push_command(
                owner,
                NotesCommand::CreateAndEdit {
                    owner_hwnd_raw: settings_raw,
                    dark,
                },
            );
        }
        NotesHit::ExportAllZip => {
            st.confirm = None;
            let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
            push_command(owner, NotesCommand::ExportAllZip);
        }
        NotesHit::ClearSearch => {
            st.snap.query.clear();
            st.scroll_y = 0.0;
            let filter = st.snap.filter;
            LAST_QUERY_STATE.with(|s| *s.borrow_mut() = (filter, String::new()));
            set_search_text(hwnd, "");
            if let Ok(ctl) = GetDlgItem(hwnd, ID_SEARCH) {
                let _ = SetFocus(ctl);
            }
            push_command(
                owner,
                NotesCommand::Refresh {
                    filter,
                    query: String::new(),
                },
            );
            let _ = InvalidateRect(hwnd, None, false);
        }
        NotesHit::Filter(next) => {
            if st.snap.filter != next {
                st.snap.filter = next;
                st.snap.feedback = None;
                st.scroll_y = 0.0;
                st.confirm = None;
                let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
                let query = st.snap.query.clone();
                LAST_QUERY_STATE.with(|s| *s.borrow_mut() = (next, query.clone()));
                push_command(
                    owner,
                    NotesCommand::Refresh {
                        filter: next,
                        query,
                    },
                );
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        NotesHit::EmptyTrash => {
            if matches!(st.confirm, Some(ConfirmAction::EmptyTrash)) {
                st.confirm = None;
                let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
                push_command(owner, NotesCommand::EmptyTrash);
            } else {
                st.confirm = Some(ConfirmAction::EmptyTrash);
                arm_confirm_timer(hwnd);
            }
            let _ = InvalidateRect(hwnd, None, false);
        }
        NotesHit::RowEdit(idx) => {
            if let Some(item) = st.snap.items.get(idx) {
                let note_id = item.id.clone();
                push_command(
                    owner,
                    NotesCommand::EditNote {
                        note_id,
                        owner_hwnd_raw: settings_raw,
                        dark,
                    },
                );
            }
        }
        NotesHit::RowHistory(idx) => {
            if let Some(item) = st.snap.items.get(idx) {
                let note_id = item.id.clone();
                push_command(owner, NotesCommand::LoadVersions { note_id });
            }
        }
        NotesHit::RowExportMd(idx) => {
            if let Some(item) = st.snap.items.get(idx) {
                let note_id = item.id.clone();
                push_command(owner, NotesCommand::ExportNoteMd { note_id });
            }
        }
        NotesHit::RowPin(idx) => {
            if let Some(item) = st.snap.items.get(idx) {
                let note_id = item.id.clone();
                push_command(owner, NotesCommand::PinToDesktop { note_id });
            }
        }
        NotesHit::RowTrash(idx) => {
            if let Some(item) = st.snap.items.get(idx) {
                let note_id = item.id.clone();
                push_command(owner, NotesCommand::TrashNote { note_id });
            }
        }
        NotesHit::RowRestore(idx) => {
            if let Some(item) = st.snap.items.get(idx) {
                let note_id = item.id.clone();
                push_command(owner, NotesCommand::RestoreNote { note_id });
            }
        }
        NotesHit::RowDeleteForever(idx) => {
            if let Some(item) = st.snap.items.get(idx) {
                let note_id = item.id.clone();
                let confirmed = matches!(
                    &st.confirm,
                    Some(ConfirmAction::DeleteForever(id)) if id == &note_id
                );
                if confirmed {
                    st.confirm = None;
                    let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
                    push_command(owner, NotesCommand::DeleteForever { note_id });
                } else {
                    st.confirm = Some(ConfirmAction::DeleteForever(note_id));
                    arm_confirm_timer(hwnd);
                }
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        NotesHit::TodoCheck(idx) => {
            if let Some(todo) = st.snap.todos.get(idx) {
                push_command(
                    owner,
                    NotesCommand::ToggleTodoChecked {
                        note_id: todo.note_id.clone(),
                        line_idx: todo.line_idx,
                    },
                );
            }
        }
        NotesHit::TodoPriority(idx) => {
            if let Some(todo) = st.snap.todos.get(idx) {
                push_command(
                    owner,
                    NotesCommand::ToggleTodoPriority {
                        note_id: todo.note_id.clone(),
                        line_idx: todo.line_idx,
                    },
                );
            }
        }
        NotesHit::TodoOpenNote(idx) => {
            if let Some(todo) = st.snap.todos.get(idx) {
                push_command(
                    owner,
                    NotesCommand::EditNote {
                        note_id: todo.note_id.clone(),
                        owner_hwnd_raw: settings_raw,
                        dark,
                    },
                );
            }
        }
        NotesHit::RowCard(_) | NotesHit::None => {
            if st.confirm.is_some() {
                st.confirm = None;
                let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
    }
}

unsafe extern "system" fn notes_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            let mut need_recreate = false;
            if let Some(st) = state(hwnd) {
                if paint_notes_view(st) {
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
                    st.d2d = init_notes_d2d(hwnd).ok();
                }
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let w = (lparam.0 & 0xFFFF) as i32;
            let h = ((lparam.0 >> 16) & 0xFFFF) as i32;
            if w > 0 && h > 0 {
                if let Some(st) = state_mut(hwnd) {
                    if let Some(ref d2d) = st.d2d {
                        let _ = d2d.rt.Resize(&D2D_SIZE_U {
                            width: w as u32,
                            height: h as u32,
                        });
                    }
                    let (cw, ch) = (w as f32 / st.scale, h as f32 / st.scale);
                    let layout = compute_layout(cw, ch);
                    let (_, _, max_s) = active_list_metrics(st, &layout);
                    st.scroll_y = st.scroll_y.clamp(0.0, max_s);
                }
                position_search_edit(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            if let Some(st) = state(hwnd) {
                let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
                let pal = if st.dark {
                    ThemePalette::DARK
                } else {
                    ThemePalette::LIGHT
                };
                let _ = SetBkColor(hdc, rgb_to_colorref(search_bg_rgb(st.dark)));
                let _ = SetTextColor(
                    hdc,
                    rgb_to_colorref([pal.ink_primary[0], pal.ink_primary[1], pal.ink_primary[2]]),
                );
                return LRESULT(st.field_brush.0 as isize);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if id == ID_SEARCH && code == EN_CHANGE {
                let suppressed = state(hwnd).map(|s| s.suppress_search_change).unwrap_or(false);
                if !suppressed {
                    let query = read_search_text(hwnd);
                    let refresh = state_mut(hwnd).map(|st| {
                        st.snap.query = query.clone();
                        st.snap.feedback = None;
                        st.scroll_y = 0.0;
                        let filter = st.snap.filter;
                        LAST_QUERY_STATE.with(|s| *s.borrow_mut() = (filter, query.clone()));
                        (st.owner_hwnd, filter, query)
                    });
                    if let Some((owner, filter, query)) = refresh {
                        push_command(owner, NotesCommand::Refresh { filter, query });
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if (wparam.0 & 0xFFFF) as u32 == VK_ESCAPE.0 as u32 {
                if state(hwnd).is_some_and(|s| s.versions.is_some()) {
                    exit_versions_view(hwnd);
                    return LRESULT(0);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let (cw, ch) = content_size_dip(hwnd);
            let layout = compute_layout(cw, ch);
            let mut need_track = false;
            let mut dirty = false;
            if let Some(st) = state_mut(hwnd) {
                if !st.tracking_mouse {
                    st.tracking_mouse = true;
                    need_track = true;
                }
                let x = (lparam.0 & 0xFFFF) as i16 as f32 / st.scale;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / st.scale;
                let next = hit_test(
                    &layout,
                    st.versions.is_some(),
                    st.versions.as_ref().map(|v| v.versions.len()).unwrap_or(0),
                    st.snap.filter,
                    !st.snap.query.is_empty(),
                    st.snap.counts.trash,
                    st.snap.items.len(),
                    st.snap.todos.len(),
                    st.scroll_y,
                    x,
                    y,
                );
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
                if st.hover != NotesHit::None {
                    st.hover = NotesHit::None;
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let hit_child = (lparam.0 & 0xFFFF) as u16;
            if hit_child == 1 {
                let hovered = state(hwnd).map(|s| s.hover).unwrap_or(NotesHit::None);
                let cursor_id = if matches!(hovered, NotesHit::None | NotesHit::RowCard(_)) {
                    IDC_ARROW
                } else {
                    IDC_HAND
                };
                if let Ok(cur) = LoadCursorW(None, cursor_id) {
                    SetCursor(cur);
                    return LRESULT(1);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as f32;
            let (cw, ch) = content_size_dip(hwnd);
            let layout = compute_layout(cw, ch);
            if let Some(st) = state_mut(hwnd) {
                let (_, _, max_s) = active_list_metrics(st, &layout);
                if max_s > 0.0 {
                    let step = (delta / 120.0) * 56.0;
                    let next = (st.scroll_y - step).clamp(0.0, max_s);
                    if (next - st.scroll_y).abs() > 0.25 {
                        st.scroll_y = next;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (cw, ch) = content_size_dip(hwnd);
            let layout = compute_layout(cw, ch);
            let hit = state(hwnd)
                .map(|st| {
                    let x = (lparam.0 & 0xFFFF) as i16 as f32 / st.scale;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / st.scale;
                    hit_test(
                        &layout,
                        st.versions.is_some(),
                        st.versions.as_ref().map(|v| v.versions.len()).unwrap_or(0),
                        st.snap.filter,
                        !st.snap.query.is_empty(),
                        st.snap.counts.trash,
                        st.snap.items.len(),
                        st.snap.todos.len(),
                        st.scroll_y,
                        x,
                        y,
                    )
                })
                .unwrap_or(NotesHit::None);
            let _ = SetFocus(hwnd);
            handle_click(hwnd, hit);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_CONFIRM_RESET {
                let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
                if let Some(st) = state_mut(hwnd) {
                    if st.confirm.take().is_some() {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut NotesViewState;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if !ptr.is_null() {
                let st = Box::from_raw(ptr);
                if let Some(ref d2d) = st.d2d {
                    let target: ID2D1RenderTarget = d2d.rt.clone().into();
                    d2d_kit::release_render_target_brushes(&target);
                    icons::release_factory_cache(&d2d._factory);
                }
                if !st.font.0.is_null() {
                    let _ = DeleteObject(st.font);
                }
                if !st.field_brush.0.is_null() {
                    let _ = DeleteObject(st.field_brush);
                }
                drop(st);
            }
            NOTES_HWND.with(|s| {
                if s.borrow().map(|h| h == hwnd).unwrap_or(false) {
                    *s.borrow_mut() = None;
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_fits_narrow_compact_and_wide_without_overlap() {
        for (cw, ch) in [(380.0f32, 596.0), (508.0, 640.0), (594.0, 640.0)] {
            let l = compute_layout(cw, ch);
            assert!(l.export_zip_btn.l > l.pad_x + 40.0);
            assert!(l.export_zip_btn.r < l.new_btn.l);
            assert!(l.search_edit.r < l.search_clear.l + 1.0);
            assert!(l.chip_all.r <= l.chip_todos.l);
            assert!(l.chip_todos.r <= l.chip_trash.l);
            assert!(l.chip_trash.r <= l.empty_trash_btn.l + 1.0, "cw={cw}");

            let ar = active_row_rects(&l, 0);
            assert!(ar.text_right <= ar.history_btn.l);
            assert!(ar.history_btn.r <= ar.export_btn.l);
            assert!(ar.export_btn.r <= ar.pin_btn.l);
            assert!(ar.pin_btn.r <= ar.trash_btn.l);
            assert!(ar.trash_btn.r <= ar.card.r);

            let tor = todo_row_rects(&l, 0);
            assert!(tor.check_hit.r < tor.text_left);
            assert!(tor.text_right <= tor.prio_btn.l);
            assert!(tor.prio_btn.r <= tor.open_btn.l);
            assert!(tor.open_btn.r <= tor.card.r);

            let tr = trash_row_rects(&l, 0);
            assert!(tr.text_right <= tr.restore_btn.l);
            assert!(tr.restore_btn.r <= tr.delete_btn.l);
            assert!(tr.delete_btn.r <= tr.card.r);

            let vr = version_row_rects(&l, 0);
            assert!(vr.text_right <= vr.restore_btn.l);
            assert!(vr.restore_btn.r <= vr.card.r);
        }
    }

    #[test]
    fn hit_test_dispatches_all_views_and_actions() {
        let l = compute_layout(594.0, 640.0);
        let mid = |b: BoxD| ((b.l + b.r) * 0.5, (b.t + b.b) * 0.5);

        let (x, y) = mid(l.new_btn);
        assert_eq!(
            hit_test(&l, false, 0, NoteFilter::All, false, 0, 0, 0, 0.0, x, y),
            NotesHit::NewNote
        );
        let (x, y) = mid(l.export_zip_btn);
        assert_eq!(
            hit_test(&l, false, 0, NoteFilter::All, false, 0, 0, 0, 0.0, x, y),
            NotesHit::ExportAllZip
        );

        // Active note row
        let ar = active_row_rects(&l, 1);
        let (x, y) = mid(ar.history_btn);
        assert_eq!(
            hit_test(&l, false, 0, NoteFilter::All, false, 0, 3, 0, 0.0, x, y),
            NotesHit::RowHistory(1)
        );
        let (x, y) = mid(ar.export_btn);
        assert_eq!(
            hit_test(&l, false, 0, NoteFilter::All, false, 0, 3, 0, 0.0, x, y),
            NotesHit::RowExportMd(1)
        );
        let (x, y) = mid(ar.pin_btn);
        assert_eq!(
            hit_test(&l, false, 0, NoteFilter::All, false, 0, 3, 0, 0.0, x, y),
            NotesHit::RowPin(1)
        );

        // Todo aggregate row
        let tor = todo_row_rects(&l, 0);
        let (x, y) = mid(tor.check_hit);
        assert_eq!(
            hit_test(&l, false, 0, NoteFilter::OpenTodos, false, 0, 0, 2, 0.0, x, y),
            NotesHit::TodoCheck(0)
        );
        let (x, y) = mid(tor.prio_btn);
        assert_eq!(
            hit_test(&l, false, 0, NoteFilter::OpenTodos, false, 0, 0, 2, 0.0, x, y),
            NotesHit::TodoPriority(0)
        );
        let (x, y) = mid(tor.open_btn);
        assert_eq!(
            hit_test(&l, false, 0, NoteFilter::OpenTodos, false, 0, 0, 2, 0.0, x, y),
            NotesHit::TodoOpenNote(0)
        );

        // Version history overlay
        let (x, y) = mid(l.back_btn);
        assert_eq!(
            hit_test(&l, true, 3, NoteFilter::All, false, 0, 0, 0, 0.0, x, y),
            NotesHit::VersionBack
        );
        let vr = version_row_rects(&l, 2);
        let (x, y) = mid(vr.restore_btn);
        assert_eq!(
            hit_test(&l, true, 3, NoteFilter::All, false, 0, 0, 0, 0.0, x, y),
            NotesHit::VersionRestore(2)
        );
    }
}
