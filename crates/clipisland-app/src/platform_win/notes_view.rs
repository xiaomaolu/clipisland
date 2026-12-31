//! Embedded "便签" management view inside the Settings window (v0.5.31 split-pane Markdown).
//!
//! Hosted as a child HWND covering the settings content viewport (mirroring `zone_editor_view.rs`).
//! Supports:
//! - `全部` responsive split-pane view (`cw >= 520` DIP): left scrollable note list + right live
//!   Direct2D/DirectWrite rendered Markdown preview & true in-place `WS_CHILD` multiline editor
//!   (direct checkbox toggle, clickable links, 500 ms debounced autosave, formatting toolbar,
//!   `Ctrl+B` / `Ctrl+I` / `Ctrl+Shift+T`, `Enter` list continuation, zero popup windows).
//! - Narrow viewports (`cw < 520` DIP) gracefully switch between full-width list and detail pane.
//! - `待办汇总` cross-note open todo aggregate view (high-priority `!` items sorted first),
//!   with direct check-off, `!` priority toggle, and instant jump to the note in the right pane.
//! - `回收站` with restore, permanent delete, and empty-trash 2-click confirmation.
//! - Inline 10-slot version history drawer with 1-click restore, single `.md` export, and full
//!   `.zip` backup.

use crate::kubai_icons::KubaiIcon;
use crate::platform_win::d2d_kit;
use crate::platform_win::drag_drop::open_url_in_browser;
use crate::platform_win::icons;
use crate::platform_win::markdown_render::{
    render_markdown_box, MdHitTarget, MdRenderOutcome, MdRenderStyle,
};
pub use crate::platform_win::messages::WM_SETTINGS_ACTION_NOTES;
use crate::platform_win::sticky_editor;
use crate::platform_win::typography::{with_wide_scratch, TypographyContext};
use crate::platform_win::widget_card_view::{draw_rich_format_glyph, StickyFormatOp};
use crate::ui_model::{ThemePalette, UiRadius};
use chrono::{DateTime, Local, Utc};
use clipisland_core::notes::{NoteCounts, NoteFilter, TodoAggregateItem, NOTE_TRASH_RETENTION_DAYS};
use clipisland_core::widgets::{DesktopWidgetConfig, WIDGET_MAX_BODY_CHARS};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::core::{w, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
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
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, InvalidateRect,
    ScreenToClient, SetBkColor, SetTextColor, HBRUSH, HDC, HFONT, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{SetWindowTheme, EM_SETLIMITTEXT, EM_SETSEL, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetDlgItem,
    GetParent, GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, IsWindow, KillTimer,
    LoadCursorW, MoveWindow, PostMessageW, RegisterClassW, SendMessageW, SetCursor, SetTimer,
    SetWindowLongPtrW, SetWindowTextW, ShowWindow, CS_DBLCLKS, ES_AUTOHSCROLL, ES_AUTOVSCROLL,
    ES_MULTILINE, ES_NOHIDESEL, ES_WANTRETURN, GWLP_USERDATA, GWLP_WNDPROC, HMENU, IDC_ARROW,
    IDC_HAND, IDC_IBEAM, SW_HIDE, SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CHAR,
    WM_COMMAND,
    WM_CTLCOLOREDIT, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT, WM_SETCURSOR, WM_SETFONT, WM_SIZE, WM_TIMER, WNDCLASSW,
    WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

const NOTES_VIEW_CLASS: PCWSTR = w!("ClipIslandNotesViewClass");
const ID_SEARCH: i32 = 501;
const ID_BODY_EDIT: i32 = 502;
const EN_SETFOCUS: u32 = 0x0100;
const EN_KILLFOCUS: u32 = 0x0200;
const EN_CHANGE: u32 = 0x0300;
const TIMER_CONFIRM_RESET: usize = 9101;
const TIMER_BODY_AUTOSAVE: usize = 9102;
const BODY_AUTOSAVE_MS: u32 = 500;
const WM_APP_COMMIT_BODY_EDIT: u32 = WM_APP + 0x52;
const SEARCH_MAX_CHARS: usize = 120;

const SPLIT_MIN_W: f32 = 520.0;
const COMPACT_ROW_H: f32 = 66.0;
const COMPACT_ROW_GAP: f32 = 8.0;
const COMPACT_ROW_STRIDE: f32 = COMPACT_ROW_H + COMPACT_ROW_GAP;
const ROW_H: f32 = 74.0;
const ROW_GAP: f32 = 8.0;
const ROW_STRIDE: f32 = ROW_H + ROW_GAP;
const TODO_ROW_H: f32 = 56.0;
const TODO_ROW_GAP: f32 = 6.0;
const TODO_ROW_STRIDE: f32 = TODO_ROW_H + TODO_ROW_GAP;
const LIST_TOP: f32 = 130.0;
const VERSION_LIST_TOP: f32 = 62.0;
const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone)]
pub struct NoteListItem {
    pub id: String,
    pub display_title: String,
    pub preview: String,
    pub body: String,
    pub pinned: bool,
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
    pub desktop_note_ids: std::collections::HashSet<String>,
    pub feedback: Option<String>,
}

#[derive(Debug, Clone)]
pub enum NotesCommand {
    Refresh {
        filter: NoteFilter,
        query: String,
    },
    CreateNote,
    TogglePinNote {
        note_id: String,
    },
    CopyNote {
        note_id: String,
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

    fn h(&self) -> f32 {
        (self.b - self.t).max(0.0)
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
    split: bool,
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
    left_pane: BoxD,
    split_divider_x: f32,
    detail_pane: BoxD,
}

fn compute_layout(cw: f32, ch: f32) -> NotesLayout {
    let split = cw >= SPLIT_MIN_W;
    let pad_x = if cw < 420.0 {
        14.0
    } else if cw < 560.0 {
        16.0
    } else {
        22.0
    };
    let right = (cw - pad_x).max(pad_x + 200.0);
    let new_btn = BoxD::new(right - 88.0, 16.0, right, 42.0);
    let export_zip_btn = BoxD::new(new_btn.l - 8.0 - 74.0, 16.0, new_btn.l - 8.0, 42.0);
    let back_btn = BoxD::new(pad_x, 16.0, pad_x + 68.0, 42.0);
    let search_box = BoxD::new(pad_x, 56.0, right, 86.0);
    let search_edit = BoxD::new(pad_x + 30.0, 62.0, (right - 28.0).max(pad_x + 80.0), 80.0);
    let search_clear = BoxD::new(right - 26.0, 58.0, right - 2.0, 84.0);

    let chip_gap = 6.0;
    let chip_t = 94.0;
    let chip_b = 120.0;
    let chip_all = BoxD::new(pad_x, chip_t, pad_x + 66.0, chip_b);
    let chip_todos = BoxD::new(
        chip_all.r + chip_gap,
        chip_t,
        chip_all.r + chip_gap + 94.0,
        chip_b,
    );
    let chip_trash = BoxD::new(
        chip_todos.r + chip_gap,
        chip_t,
        chip_todos.r + chip_gap + 74.0,
        chip_b,
    );
    let empty_trash_btn = BoxD::new(right - 84.0, chip_t, right, chip_b);
    let feedback_rect = BoxD::new((chip_trash.r + 8.0).min(right - 4.0), chip_t, right, chip_b);

    let list_top = LIST_TOP;
    let version_list_top = VERSION_LIST_TOP;
    let list_bottom = (ch - 12.0).max(list_top + 60.0);

    let content_w = (right - pad_x).max(200.0);
    let (left_pane, split_divider_x, detail_pane) = if split {
        let left_w = (content_w * 0.37).clamp(192.0, 260.0);
        let lp = BoxD::new(pad_x, list_top, pad_x + left_w, list_bottom);
        let div_x = lp.r + 7.0;
        let dp = BoxD::new(lp.r + 14.0, list_top, right, list_bottom);
        (lp, div_x, dp)
    } else {
        let full = BoxD::new(pad_x, list_top, right, list_bottom);
        (full, pad_x, full)
    };

    NotesLayout {
        split,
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
        left_pane,
        split_divider_x,
        detail_pane,
    }
}

#[derive(Clone, Debug)]
struct DetailRects {
    pane: BoxD,
    back_btn: Option<BoxD>,
    title_rect: BoxD,
    meta_rect: Option<BoxD>,
    pin_note_btn: BoxD,
    // Preview mode buttons
    edit_btn: BoxD,
    copy_btn: BoxD,
    pin_btn: BoxD,
    history_btn: BoxD,
    export_btn: BoxD,
    trash_btn: BoxD,
    // Edit mode rich-text formatting icon bar
    fmt_btns: Vec<(BoxD, StickyFormatOp)>,
    autosave_hint_rect: Option<BoxD>,
    done_btn: BoxD,
    divider_y: f32,
    body_rect: BoxD,
}

fn compute_detail_rects(pane: BoxD, show_narrow_back: bool) -> DetailRects {
    let inner_l = pane.l + 14.0;
    let inner_r = (pane.r - 14.0).max(inner_l + 120.0);
    let inner_w = inner_r - inner_l;
    let (back_btn, title_l) = if show_narrow_back {
        let b = BoxD::new(inner_l, pane.t + 9.0, inner_l + 54.0, pane.t + 33.0);
        (Some(b), b.r + 8.0)
    } else {
        (None, inner_l)
    };
    let pin_note_btn = BoxD::new(inner_r - 24.0, pane.t + 9.0, inner_r, pane.t + 33.0);
    let avail_title_w = (pin_note_btn.l - 6.0 - title_l).max(60.0);
    let (title_r, meta_rect) = if avail_title_w >= 195.0 {
        let mr = BoxD::new(pin_note_btn.l - 6.0 - 92.0, pane.t + 10.0, pin_note_btn.l - 6.0, pane.t + 33.0);
        (mr.l - 8.0, Some(mr))
    } else {
        (pin_note_btn.l - 6.0, None)
    };
    let title_rect = BoxD::new(title_l, pane.t + 9.0, title_r.max(title_l + 40.0), pane.t + 34.0);

    // Row 2 Preview action toolbar (responsive widths so zero overlap at every viewport width)
    let tb_t = pane.t + 38.0;
    let tb_b = pane.t + 62.0;
    let (gap, w_edit, w_copy, w_pin, w_hist, w_exp, w_trash) = if inner_w >= 282.0 {
        (5.0, 44.0, 40.0, 60.0, 36.0, 36.0, 36.0)
    } else {
        (4.0, 40.0, 36.0, 56.0, 32.0, 32.0, 32.0)
    };
    let edit_btn = BoxD::new(inner_l, tb_t, inner_l + w_edit, tb_b);
    let copy_btn = BoxD::new(edit_btn.r + gap, tb_t, edit_btn.r + gap + w_copy, tb_b);
    let pin_btn = BoxD::new(copy_btn.r + gap, tb_t, copy_btn.r + gap + w_pin, tb_b);
    let history_btn = BoxD::new(pin_btn.r + gap, tb_t, pin_btn.r + gap + w_hist, tb_b);
    let export_btn = BoxD::new(history_btn.r + gap, tb_t, history_btn.r + gap + w_exp, tb_b);
    let trash_btn = BoxD::new((inner_r - w_trash).max(export_btn.r + 2.0), tb_t, inner_r, tb_b);

    // Row 2 Edit mode rich-text formatting icon bar
    let done_btn = BoxD::new((inner_r - 48.0).max(inner_l + 48.0), tb_t, inner_r, tb_b);
    let all_ops = [
        StickyFormatOp::Bold,
        StickyFormatOp::Italic,
        StickyFormatOp::Strike,
        StickyFormatOp::Heading,
        StickyFormatOp::Bullet,
        StickyFormatOp::Todo,
        StickyFormatOp::Code,
        StickyFormatOp::Link,
    ];
    let fbtn_w = 24.0;
    let fgap = 4.0;
    let mut fx = inner_l;
    let mut fmt_btns = Vec::with_capacity(all_ops.len());
    for op in all_ops {
        if fx + fbtn_w > done_btn.l - 6.0 {
            break;
        }
        fmt_btns.push((BoxD::new(fx, tb_t, fx + fbtn_w, tb_b), op));
        fx += fbtn_w + fgap;
    }
    let fmt_right = fmt_btns.last().map(|(b, _)| b.r).unwrap_or(inner_l);
    let autosave_hint_rect = if done_btn.l - fmt_right >= 66.0 {
        Some(BoxD::new(fmt_right + 6.0, tb_t, done_btn.l - 6.0, tb_b))
    } else {
        None
    };

    let divider_y = pane.t + 69.0;
    let body_top = pane.t + 76.0;
    let body_bot = (pane.b - 12.0).max(body_top + 40.0);
    let body_rect = BoxD::new(inner_l, body_top, inner_r, body_bot);

    DetailRects {
        pane,
        back_btn,
        title_rect,
        meta_rect,
        pin_note_btn,
        edit_btn,
        copy_btn,
        pin_btn,
        history_btn,
        export_btn,
        trash_btn,
        fmt_btns,
        autosave_hint_rect,
        done_btn,
        divider_y,
        body_rect,
    }
}

fn compact_note_row_rect(layout: &NotesLayout, idx: usize) -> BoxD {
    let top = layout.left_pane.t + idx as f32 * COMPACT_ROW_STRIDE;
    BoxD::new(layout.left_pane.l, top, layout.left_pane.r, top + COMPACT_ROW_H)
}

#[derive(Clone, Copy, Debug)]
struct TodoRowRects {
    card: BoxD,
    check_hit: BoxD,
    prio_btn: BoxD,
    desktop_btn: BoxD,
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
    let desktop_btn = BoxD::new(open_btn.l - 102.0, bt, open_btn.l - 6.0, bb);
    let prio_btn = BoxD::new(desktop_btn.l - 34.0, bt, desktop_btn.l - 6.0, bb);
    TodoRowRects {
        card,
        check_hit,
        prio_btn,
        desktop_btn,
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
    SearchBox,
    ClearSearch,
    Filter(NoteFilter),
    EmptyTrash,
    // Left list (All filter)
    ListSelect(usize),
    // Right detail pane (All filter)
    DetailBack,
    DetailPinNote,
    DetailEdit,
    DetailCopy,
    DetailDone,
    DetailPin,
    DetailHistory,
    DetailExportMd,
    DetailTrash,
    DetailFmt(StickyFormatOp),
    DetailCheckbox(usize),
    DetailLink,
    DetailBody,
    // Trash filter
    RowRestore(usize),
    RowDeleteForever(usize),
    RowCard(usize),
    // Todos filter
    TodoCheck(usize),
    TodoPriority(usize),
    TodoDesktop(usize),
    TodoOpenNote(usize),
    // Versions overlay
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
    has_selected: bool,
    narrow_detail_open: bool,
    editing_body: bool,
    detail_md: &MdRenderOutcome,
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
    if layout.search_box.contains(x, y) {
        return NotesHit::SearchBox;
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

    match filter {
        NoteFilter::OpenTodos => {
            let list_y = y + scroll_y;
            for idx in 0..todos_len {
                let r = todo_row_rects(layout, idx);
                if r.card.contains(x, list_y) {
                    if r.check_hit.contains(x, list_y) {
                        return NotesHit::TodoCheck(idx);
                    }
                    if r.prio_btn.contains(x, list_y) {
                        return NotesHit::TodoPriority(idx);
                    }
                    if r.desktop_btn.contains(x, list_y) {
                        return NotesHit::TodoDesktop(idx);
                    }
                    return NotesHit::TodoOpenNote(idx);
                }
            }
        }
        NoteFilter::Trash => {
            let list_y = y + scroll_y;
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
            let show_detail = layout.split || (narrow_detail_open && has_selected);
            let show_list = layout.split || !show_detail;

            if show_detail && has_selected && layout.detail_pane.contains(x, y) {
                let dr = compute_detail_rects(layout.detail_pane, !layout.split);
                if let Some(bb) = dr.back_btn {
                    if bb.contains(x, y) {
                        return NotesHit::DetailBack;
                    }
                }
                if dr.pin_note_btn.contains(x, y) {
                    return NotesHit::DetailPinNote;
                }
                if editing_body {
                    for &(b, op) in &dr.fmt_btns {
                        if b.contains(x, y) {
                            return NotesHit::DetailFmt(op);
                        }
                    }
                    if dr.done_btn.contains(x, y) {
                        return NotesHit::DetailDone;
                    }
                    return NotesHit::None;
                } else {
                    if dr.edit_btn.contains(x, y) {
                        return NotesHit::DetailEdit;
                    }
                    if dr.copy_btn.contains(x, y) {
                        return NotesHit::DetailCopy;
                    }
                    if dr.pin_btn.contains(x, y) {
                        return NotesHit::DetailPin;
                    }
                    if dr.history_btn.contains(x, y) {
                        return NotesHit::DetailHistory;
                    }
                    if dr.export_btn.contains(x, y) {
                        return NotesHit::DetailExportMd;
                    }
                    if dr.trash_btn.contains(x, y) {
                        return NotesHit::DetailTrash;
                    }
                    if dr.body_rect.contains(x, y) {
                        match detail_md.hit_test(x, y) {
                            Some(MdHitTarget::Checkbox(line_idx)) => {
                                return NotesHit::DetailCheckbox(*line_idx);
                            }
                            Some(MdHitTarget::Link(_)) => {
                                return NotesHit::DetailLink;
                            }
                            None => return NotesHit::DetailBody,
                        }
                    }
                    return NotesHit::None;
                }
            }

            if show_list && layout.left_pane.contains(x, y) {
                let list_y = y + scroll_y;
                for idx in 0..items_len {
                    let card = compact_note_row_rect(layout, idx);
                    if card.contains(x, list_y) {
                        return NotesHit::ListSelect(idx);
                    }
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
    } else if st.snap.filter == NoteFilter::All {
        let top = layout.left_pane.t;
        let vp_h = layout.left_pane.h().max(1.0);
        let total = total_content_height(st.snap.items.len(), COMPACT_ROW_STRIDE, COMPACT_ROW_GAP);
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
    font_detail_title: IDWriteTextFormat,
    font_body: IDWriteTextFormat,
    font_bold: IDWriteTextFormat,
    font_small: IDWriteTextFormat,
    font_btn_center: IDWriteTextFormat,
    round_stroke: Option<ID2D1StrokeStyle>,
}

struct NotesViewState {
    owner_hwnd: HWND,
    dark: bool,
    scale: f32,
    font: HFONT,
    body_font: HFONT,
    field_brush: HBRUSH,
    editor_brush: HBRUSH,
    old_body_edit_proc: isize,
    snap: NotesSnapshot,
    versions: Option<NoteVersionsSnapshot>,
    selected_note_id: Option<String>,
    pending_select_note: Option<String>,
    narrow_detail_open: bool,
    editing_body: bool,
    editing_note_id: Option<String>,
    editing_last_saved: String,
    editing_version_recorded: bool,
    save_failed: bool,
    suppress_search_change: bool,
    suppress_body_change: bool,
    search_focused: bool,
    scroll_y: f32,
    detail_scroll_y: f32,
    detail_md_outcome: MdRenderOutcome,
    hover: NotesHit,
    tracking_mouse: bool,
    confirm: Option<ConfirmAction>,
    d2d: Option<NotesD2d>,
}

// Only for a settings window that is forcibly closed before a failed save can
// be retried. Never persist plaintext drafts next to the encrypted database.
struct RecoveryDraft {
    body: String,
    baseline: String,
}

thread_local! {
    static RECOVERY: RefCell<std::collections::HashMap<String, RecoveryDraft>> = RefCell::new(Default::default());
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

fn selected_item(st: &NotesViewState) -> Option<&NoteListItem> {
    if st.snap.filter != NoteFilter::All {
        return None;
    }
    let id = st.selected_note_id.as_deref()?;
    st.snap.items.iter().find(|it| it.id == id)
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
            style: CS_DBLCLKS,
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

        let font = create_ui_font(13.0 * scale);
        let body_font = create_ui_font(13.5 * scale);
        let field_brush = CreateSolidBrush(rgb_to_colorref(search_bg_rgb(dark)));
        let editor_brush = CreateSolidBrush(rgb_to_colorref(editor_bg_rgb(dark)));
        let (init_filter, init_query) = current_query_state();

        let st = Box::new(NotesViewState {
            owner_hwnd,
            dark,
            scale,
            font,
            body_font,
            field_brush,
            editor_brush,
            old_body_edit_proc: 0,
            snap: NotesSnapshot {
                filter: init_filter,
                query: init_query.clone(),
                ..Default::default()
            },
            versions: None,
            selected_note_id: None,
            pending_select_note: None,
            narrow_detail_open: false,
            editing_body: false,
            editing_note_id: None,
            editing_last_saved: String::new(),
            editing_version_recorded: false,
            save_failed: false,
            suppress_search_change: true,
            suppress_body_change: true,
            search_focused: false,
            scroll_y: 0.0,
            detail_scroll_y: 0.0,
            detail_md_outcome: MdRenderOutcome::default(),
            hover: NotesHit::None,
            tracking_mouse: false,
            confirm: None,
            d2d: init_notes_d2d(hwnd).ok(),
        });
        let ptr = Box::into_raw(st);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        NOTES_HWND.with(|s| *s.borrow_mut() = Some(hwnd));

        create_search_edit(hwnd, &init_query, font, dark);
        create_body_edit(hwnd, body_font, dark);
        position_child_edits(hwnd);
        (*ptr).suppress_search_change = false;
        (*ptr).suppress_body_change = false;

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
            if IsWindow(hwnd).as_bool() {
                if !save_body_edit(hwnd, true) {
                    retain_draft(hwnd);
                }
                let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
                let _ = KillTimer(hwnd, TIMER_BODY_AUTOSAVE);
                restore_body_edit_proc(hwnd);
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
                let old_f = st.field_brush;
                st.field_brush = CreateSolidBrush(rgb_to_colorref(search_bg_rgb(dark)));
                if !old_f.0.is_null() {
                    let _ = DeleteObject(old_f);
                }
                let old_e = st.editor_brush;
                st.editor_brush = CreateSolidBrush(rgb_to_colorref(editor_bg_rgb(dark)));
                if !old_e.0.is_null() {
                    let _ = DeleteObject(old_e);
                }
                true
            }
        } else {
            false
        };
        if changed {
            let theme = if dark {
                w!("DarkMode_Explorer")
            } else {
                w!("Explorer")
            };
            for id in [ID_SEARCH, ID_BODY_EDIT] {
                if let Ok(edit) = GetDlgItem(hwnd, id) {
                    let _ = SetWindowTheme(edit, theme, PCWSTR::null());
                    let _ = InvalidateRect(edit, None, true);
                }
            }
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

/// Selects `note_id` in the right pane and immediately enters in-place edit mode (used after
/// clicking `+ 新建便签`).
pub fn select_and_edit_note(note_id: &str) {
    select_note(note_id, true);
}

pub fn select_note(note_id: &str, edit: bool) {
    let Some(hwnd) = NOTES_HWND.with(|s| *s.borrow()) else {
        return;
    };
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        if !save_body_edit(hwnd, true) { return; }
        if let Some(st) = state_mut(hwnd) {
            st.versions = None;
            st.snap.filter = NoteFilter::All;
            st.snap.query.clear();
            st.selected_note_id = Some(note_id.to_string());
            st.narrow_detail_open = true;
            st.detail_scroll_y = 0.0;
            LAST_QUERY_STATE.with(|s| *s.borrow_mut() = (NoteFilter::All, String::new()));
        }
        set_search_text(hwnd, "");
        if let Some(st) = state_mut(hwnd) {
            st.search_focused = false;
        }
        position_child_edits(hwnd);
        if edit { enter_body_edit(hwnd); }
        let _ = InvalidateRect(hwnd, None, false);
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
        let mut need_close_edit = false;
        if let Some(st) = state_mut(hwnd) {
            let keep_feedback = snap.feedback.is_some();
            let prev_feedback = st.snap.feedback.clone();
            st.snap.filter = snap.filter;
            st.snap.counts = snap.counts;
            st.snap.items = snap.items;
            st.snap.todos = snap.todos;
            st.snap.desktop_note_ids = snap.desktop_note_ids;
            st.snap.feedback = if keep_feedback {
                snap.feedback
            } else {
                prev_feedback
            };

            if st.snap.filter == NoteFilter::All {
                if let Some(pending) = st.pending_select_note.take() {
                    if st.snap.items.iter().any(|it| it.id == pending) {
                        st.selected_note_id = Some(pending);
                        st.detail_scroll_y = 0.0;
                    }
                }
                let still_exists = st
                    .selected_note_id
                    .as_deref()
                    .is_some_and(|id| st.snap.items.iter().any(|it| it.id == id));
                if !still_exists {
                    st.selected_note_id = st.snap.items.first().map(|it| it.id.clone());
                    st.detail_scroll_y = 0.0;
                    if st.selected_note_id.is_none() {
                        st.narrow_detail_open = false;
                    }
                    if st.editing_body {
                        need_close_edit = true;
                    }
                }
            } else if st.editing_body {
                need_close_edit = true;
            }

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
        if need_close_edit {
            retain_draft(hwnd);
            discard_body_edit(hwnd);
        } else if !state(hwnd).is_some_and(|st| st.editing_body) {
            position_child_edits(hwnd);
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
        if !save_body_edit(hwnd, true) { return; }
        if let Some(st) = state_mut(hwnd) {
            st.versions = Some(snap);
            st.search_focused = false;
            st.scroll_y = 0.0;
            st.hover = NotesHit::None;
            st.confirm = None;
            let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
        }
        if let Ok(ctl) = GetDlgItem(hwnd, ID_SEARCH) {
            let _ = ShowWindow(ctl, SW_HIDE);
        }
        if let Ok(ctl) = GetDlgItem(hwnd, ID_BODY_EDIT) {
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
        position_child_edits(hwnd);
        let _ = InvalidateRect(hwnd, None, false);
    }
}

unsafe fn retain_draft(hwnd: HWND) {
    let Some(st) = state(hwnd) else { return };
    let Some(id) = st.editing_note_id.clone() else { return };
    let baseline = st.editing_last_saved.clone();
    let Ok(edit) = GetDlgItem(hwnd, ID_BODY_EDIT) else { return };
    let body = DesktopWidgetConfig::normalize_body_newlines(&sticky_editor::read_edit_text(edit));
    if body != baseline {
        RECOVERY.with(|drafts| drafts.borrow_mut().insert(id, RecoveryDraft { body, baseline }));
    }
}

unsafe fn enter_body_edit(hwnd: HWND) {
    let Some(st) = state_mut(hwnd) else {
        return;
    };
    if st.editing_body || st.versions.is_some() || st.snap.filter != NoteFilter::All {
        return;
    }
    let Some(item) = selected_item(st).cloned() else {
        return;
    };
    let normalized = DesktopWidgetConfig::normalize_body_newlines(&item.body);
    let draft = RECOVERY.with(|drafts| drafts.borrow_mut().remove(&item.id));
    st.save_failed = draft.is_some();
    let (content, baseline) = if let Some(draft) = draft {
        st.snap.feedback = Some("已恢复未保存草稿".into());
        (draft.body, draft.baseline)
    } else {
        st.snap.feedback = None;
        (normalized.clone(), normalized)
    };
    let crlf = content.replace('\n', "\r\n");
    let wide: Vec<u16> = crlf.encode_utf16().chain(Some(0)).collect();

    st.editing_body = true;
    st.editing_note_id = Some(item.id.clone());
    st.editing_last_saved = baseline;
    st.editing_version_recorded = false;
    st.narrow_detail_open = true;
    st.suppress_body_change = true;

    if let Ok(edit) = GetDlgItem(hwnd, ID_BODY_EDIT) {
        let _ = SetWindowTextW(edit, PCWSTR(wide.as_ptr()));
        position_child_edits(hwnd);
        let _ = ShowWindow(edit, SW_SHOW);
        let _ = SetFocus(edit);
        let end_u16 = wide.len().saturating_sub(1);
        let _ = SendMessageW(edit, EM_SETSEL, WPARAM(end_u16), LPARAM(end_u16 as isize));
    }
    if let Some(st) = state_mut(hwnd) {
        st.suppress_body_change = false;
    }
    let _ = InvalidateRect(hwnd, None, false);
}

unsafe fn discard_body_edit(hwnd: HWND) {
    let _ = KillTimer(hwnd, TIMER_BODY_AUTOSAVE);
    if let Some(st) = state_mut(hwnd) {
        st.editing_body = false;
        st.editing_note_id = None;
        st.editing_last_saved.clear();
        st.editing_version_recorded = false;
    }
    if let Ok(edit) = GetDlgItem(hwnd, ID_BODY_EDIT) {
        let _ = ShowWindow(edit, SW_HIDE);
    }
}

/// Only advance the saved body and history baseline after SQLite succeeds.
unsafe fn save_body_edit(hwnd: HWND, finish: bool) -> bool {
    let _ = KillTimer(hwnd, TIMER_BODY_AUTOSAVE);
    let Some(st) = state(hwnd).filter(|st| st.editing_body) else { return true };
    let Some(note_id) = st.editing_note_id.clone() else { return false };
    let owner = st.owner_hwnd;
    let last_saved = st.editing_last_saved.clone();
    let recorded = st.editing_version_recorded;
    let Ok(edit) = GetDlgItem(hwnd, ID_BODY_EDIT) else { return false };
    let body = DesktopWidgetConfig::clean_edited_body(&sticky_editor::read_edit_text(edit));
    let changed = body != DesktopWidgetConfig::clean_edited_body(&last_saved);
    if changed || (finish && recorded) {
        let result = if body.chars().nth(WIDGET_MAX_BODY_CHARS).is_some() {
            Err("超过上限，请缩短正文")
        } else {
            super::island_window::save_notes_editor(&note_id, &last_saved, &body, !recorded, finish)
        };
        if let Err(message) = result {
            if let Some(st) = state_mut(hwnd) {
                st.save_failed = true;
                st.snap.feedback = Some(message.to_string());
            }
            let _ = InvalidateRect(hwnd, None, false);
            return false;
        }
        if let Some(st) = state_mut(hwnd) {
            st.editing_last_saved = body.clone();
            st.editing_version_recorded = true;
            st.save_failed = false;
            st.snap.feedback = Some("已保存".to_string());
            if let Some(item) = st.snap.items.iter_mut().find(|it| it.id == note_id) {
                item.body = body;
            }
        }
    }
    if finish {
        discard_body_edit(hwnd);
        if changed || recorded {
            let (filter, query) = current_query_state();
            push_command(owner, NotesCommand::Refresh { filter, query });
        }
    }
    let _ = InvalidateRect(hwnd, None, false);
    true
}

unsafe fn create_ui_font(px_height: f32) -> HFONT {
    CreateFontW(
        -(px_height.round().max(11.0) as i32),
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
    )
}

fn search_bg_rgb(dark: bool) -> [f32; 3] {
    if dark {
        [0.116, 0.124, 0.144]
    } else {
        [1.0, 1.0, 1.0]
    }
}

fn editor_bg_rgb(dark: bool) -> [f32; 3] {
    if dark {
        [0.106, 0.114, 0.133]
    } else {
        [0.992, 0.994, 0.998]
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
    let font_detail_title = mk(14.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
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
        font_detail_title,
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
        WINDOW_STYLE(WS_CHILD.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32),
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
        let theme = if dark {
            w!("DarkMode_Explorer")
        } else {
            w!("Explorer")
        };
        let _ = SetWindowTheme(edit, theme, PCWSTR::null());
    }
}

unsafe fn create_body_edit(parent: HWND, font: HFONT, dark: bool) {
    let style = WINDOW_STYLE(
        WS_CHILD.0
            | WS_TABSTOP.0
            | WS_VSCROLL.0
            | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN | ES_NOHIDESEL) as u32,
    );
    let edit = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("EDIT"),
        w!(""),
        style,
        0,
        0,
        10,
        10,
        parent,
        HMENU(ID_BODY_EDIT as isize as *mut core::ffi::c_void),
        GetModuleHandleW(None).unwrap_or_default(),
        None,
    )
    .unwrap_or_default();
    if !edit.is_invalid() {
        let _ = SendMessageW(edit, WM_SETFONT, WPARAM(font.0 as isize as usize), LPARAM(1));
        let _ = SendMessageW(
            edit,
            EM_SETLIMITTEXT,
            // EDIT counts CRLF and surrogate pairs in UTF-16 units. Validate
            // the normalized text on save instead of clipping an incoming paste.
            WPARAM(0),
            LPARAM(0),
        );
        let theme = if dark {
            w!("DarkMode_Explorer")
        } else {
            w!("Explorer")
        };
        let _ = SetWindowTheme(edit, theme, PCWSTR::null());
        let old = GetWindowLongPtrW(edit, GWLP_WNDPROC);
        if let Some(st) = state_mut(parent) {
            st.old_body_edit_proc = old;
        }
        let proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
            body_edit_subclass_proc;
        let _ = SetWindowLongPtrW(edit, GWLP_WNDPROC, proc as usize as isize);
    }
}

unsafe fn restore_body_edit_proc(parent: HWND) {
    let old = state_mut(parent)
        .map(|st| {
            let v = st.old_body_edit_proc;
            st.old_body_edit_proc = 0;
            v
        })
        .unwrap_or(0);
    if old != 0 {
        if let Ok(edit) = GetDlgItem(parent, ID_BODY_EDIT) {
            if IsWindow(edit).as_bool() {
                let _ = SetWindowLongPtrW(edit, GWLP_WNDPROC, old);
            }
        }
    }
}

unsafe fn position_child_edits(hwnd: HWND) {
    let scale = state(hwnd).map(|s| s.scale).unwrap_or(1.0);
    let (cw, ch) = content_size_dip(hwnd);
    let layout = compute_layout(cw, ch);
    let show_search = state(hwnd)
        .is_some_and(|st| st.versions.is_none() && (st.search_focused || !st.snap.query.is_empty()));
    if let Ok(ctl) = GetDlgItem(hwnd, ID_SEARCH) {
        let r = layout.search_edit;
        let _ = MoveWindow(
            ctl,
            (r.l * scale).round() as i32,
            (r.t * scale).round() as i32,
            (r.w().max(24.0) * scale).round() as i32,
            (r.h().max(16.0) * scale).round() as i32,
            true,
        );
        let _ = ShowWindow(ctl, if show_search { SW_SHOW } else { SW_HIDE });
    }
    let show_body = state(hwnd).is_some_and(|st| {
        st.editing_body && st.versions.is_none() && st.snap.filter == NoteFilter::All
    });
    if let Ok(edit) = GetDlgItem(hwnd, ID_BODY_EDIT) {
        if show_body {
            let dr = compute_detail_rects(layout.detail_pane, !layout.split);
            let r = dr.body_rect;
            let _ = MoveWindow(
                edit,
                (r.l * scale).round() as i32,
                (r.t * scale).round() as i32,
                (r.w().max(40.0) * scale).round() as i32,
                (r.h().max(32.0) * scale).round() as i32,
                true,
            );
            let _ = ShowWindow(edit, SW_SHOW);
        } else {
            let _ = ShowWindow(edit, SW_HIDE);
        }
    }
}

type WindowsWndProc = Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>;

unsafe extern "system" fn body_edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let parent = GetParent(hwnd).unwrap_or_default();
    if msg == WM_KEYDOWN {
        match sticky_editor::handle_rich_keydown(hwnd, wparam.0 as u32) {
            sticky_editor::RichKeyAction::Commit => {
                if !parent.0.is_null() {
                    let _ = PostMessageW(parent, WM_APP_COMMIT_BODY_EDIT, WPARAM(0), LPARAM(0));
                }
                return LRESULT(0);
            }
            sticky_editor::RichKeyAction::Consumed => return LRESULT(0),
            sticky_editor::RichKeyAction::PassThrough => {}
        }
    } else if msg == WM_CHAR && (wparam.0 == 0x0a || sticky_editor::should_swallow_rich_char(wparam.0)) {
        return LRESULT(0);
    }
    let old = state(parent).map(|s| s.old_body_edit_proc).unwrap_or(0);
    if old != 0 {
        let proc: WindowsWndProc = Some(std::mem::transmute::<
            isize,
            unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
        >(old));
        CallWindowProcW(proc, hwnd, msg, wparam, lparam)
    } else {
        DefWindowProcW(hwnd, msg, wparam, lparam)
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
        parts.push("桌面".to_string());
    }
    if item.has_source_clip {
        parts.push("剪贴板".to_string());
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

fn paint_notes_view(st: &mut NotesViewState) -> bool {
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
        let detail_bg = {
            let [r, g, b] = editor_bg_rgb(st.dark);
            [r, g, b, 1.0]
        };
        let Some(b_card) = mk_brush(rt, card_bg) else {
            return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
        };
        let b_detail_bg = mk_brush(rt, detail_bg);
        let row_border = if st.dark {
            [1.0, 1.0, 1.0, 0.08]
        } else {
            [0.059, 0.090, 0.165, 0.08]
        };
        let b_border = mk_brush(rt, row_border);
        let b_hov = mk_brush(rt, pal.row_hover);
        let b_sel = mk_brush(rt, [pal.accent[0], pal.accent[1], pal.accent[2], 0.12]);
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
                    top: 16.0,
                    right: layout.right,
                    bottom: 44.0,
                },
                &b_ink1,
            );
            rt.DrawLine(
                D2D_POINT_2F {
                    x: layout.pad_x,
                    y: 48.0,
                },
                D2D_POINT_2F {
                    x: layout.right,
                    y: 48.0,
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
            draw_list_scrollbar(rt, st, &layout, cw - 6.0);
            return d2d_kit::is_device_lost(&rt.EndDraw(None, None));
        }

        // -----------------------------------------------------------------
        // Mode B: Header + Search + Filter Chips
        // -----------------------------------------------------------------
        draw_str(
            rt,
            &d2d.font_title,
            "便签",
            D2D_RECT_F {
                left: layout.pad_x,
                top: 16.0,
                right: (layout.export_zip_btn.l - 12.0).max(layout.pad_x + 48.0),
                bottom: 44.0,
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
                y: 48.0,
            },
            D2D_POINT_2F {
                x: layout.right,
                y: 48.0,
            },
            &b_hair,
            1.0,
            None,
        );

        // Search box chrome
        let s_rr = D2D1_ROUNDED_RECT {
            rect: layout.search_box.d2d(),
            radiusX: UiRadius::CONTROL,
            radiusY: UiRadius::CONTROL,
        };
        let [sr, sg, sb] = search_bg_rgb(st.dark);
        if let Some(b_sbg) = mk_brush(rt, [sr, sg, sb, 1.0]) {
            rt.FillRoundedRectangle(&s_rr, &b_sbg);
        }
        let s_border = if st.search_focused {
            [pal.accent[0], pal.accent[1], pal.accent[2], 0.78]
        } else if st.dark {
            [1.0, 1.0, 1.0, 0.14]
        } else {
            [0.059, 0.090, 0.165, 0.14]
        };
        if let Some(b_sb) = mk_brush(rt, s_border) {
            rt.DrawRoundedRectangle(&s_rr, &b_sb, if st.search_focused { 1.2 } else { 1.0 }, None);
        }
        let rt_base: ID2D1RenderTarget = rt.clone().into();
        icons::draw_kubai_icon(
            &rt_base,
            KubaiIcon::Search,
            layout.search_box.l + 10.0,
            layout.search_box.t + 8.0,
            14.0,
            &b_ink3,
            d2d.round_stroke.as_ref(),
            false,
        );
        if st.snap.query.is_empty() && !st.search_focused {
            draw_str(
                rt,
                &d2d.font_body,
                "搜索便签标题、正文或待办…",
                layout.search_edit.d2d(),
                &b_ink3,
            );
        }
        if !st.snap.query.is_empty() {
            let clr_brush = if st.hover == NotesHit::ClearSearch {
                &b_ink1
            } else {
                &b_ink3
            };
            icons::draw_kubai_icon(
                &rt_base,
                KubaiIcon::Close,
                layout.search_clear.l + 5.0,
                layout.search_clear.t + 6.5,
                13.0,
                clr_brush,
                d2d.round_stroke.as_ref(),
                false,
            );
        }

        // Filter chips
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

        // -----------------------------------------------------------------
        // Mode C: Main Content Area
        // -----------------------------------------------------------------
        let mut new_md_outcome: Option<MdRenderOutcome> = None;
        let mut clamped_detail_scroll: Option<f32> = None;

        match st.snap.filter {
            NoteFilter::OpenTodos => {
                let clip_rect = D2D_RECT_F {
                    left: 0.0,
                    top: layout.list_top,
                    right: cw,
                    bottom: layout.list_bottom,
                };
                rt.PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                rt.SetTransform(&Matrix3x2::translation(0.0, -st.scroll_y));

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
                                | NotesHit::TodoDesktop(i)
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
                        let cx = (r.check_hit.l + r.check_hit.r) * 0.5;
                        let cy = (r.card.t + r.card.b) * 0.5;
                        let check_hov = st.hover == NotesHit::TodoCheck(idx);
                        if check_hov {
                            if let Some(b_ch) =
                                mk_brush(rt, [pal.accent[0], pal.accent[1], pal.accent[2], 0.16])
                            {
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
                            if todo.high_priority || check_hov {
                                1.7
                            } else {
                                1.4
                            },
                            None,
                        );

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
                        let on_desktop = st.snap.desktop_note_ids.contains(&todo.note_id);
                        draw_btn(
                            rt,
                            &d2d.font_btn_center,
                            r.desktop_btn,
                            if on_desktop { "已在桌面" } else { "便签贴到桌面" },
                            if st.hover == NotesHit::TodoDesktop(idx) {
                                soft_btn_hov
                            } else {
                                soft_btn_bg
                            },
                            if on_desktop { pal.accent } else { pal.ink_secondary },
                            None,
                        );
                        draw_btn(
                            rt,
                            &d2d.font_btn_center,
                            r.open_btn,
                            "查看",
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
                rt.SetTransform(&Matrix3x2::identity());
                rt.PopAxisAlignedClip();
                draw_list_scrollbar(rt, st, &layout, cw - 6.0);
            }
            NoteFilter::Trash => {
                let clip_rect = D2D_RECT_F {
                    left: 0.0,
                    top: layout.list_top,
                    right: cw,
                    bottom: layout.list_bottom,
                };
                rt.PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                rt.SetTransform(&Matrix3x2::translation(0.0, -st.scroll_y));

                if st.snap.items.is_empty() {
                    let msg = if !st.snap.query.trim().is_empty() {
                        "没有匹配的已删除便签"
                    } else {
                        "回收站为空（删除的便签会在此保留 30 天）"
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
                        let r = trash_row_rects(&layout, idx);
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
                            NotesHit::RowRestore(i)
                                | NotesHit::RowDeleteForever(i)
                                | NotesHit::RowCard(i)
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
                        let text_l = r.card.l + 14.0;
                        draw_str(
                            rt,
                            &d2d.font_bold,
                            &item.display_title,
                            D2D_RECT_F {
                                left: text_l,
                                top: r.card.t + 10.0,
                                right: r.text_right,
                                bottom: r.card.t + 30.0,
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
                        let preview_text = if item.preview.is_empty() {
                            "（空便签）"
                        } else {
                            item.preview.as_str()
                        };
                        draw_str(
                            rt,
                            &d2d.font_body,
                            preview_text,
                            D2D_RECT_F {
                                left: text_l,
                                top: r.card.t + 33.0,
                                right: r.card.r - 14.0,
                                bottom: r.card.t + 51.0,
                            },
                            &b_ink2,
                        );
                        let meta_text = build_meta_line(item, now_ms);
                        draw_str(
                            rt,
                            &d2d.font_small,
                            &meta_text,
                            D2D_RECT_F {
                                left: text_l,
                                top: r.card.t + 51.0,
                                right: r.card.r - 14.0,
                                bottom: r.card.t + 68.0,
                            },
                            &b_ink3,
                        );
                    }
                }
                rt.SetTransform(&Matrix3x2::identity());
                rt.PopAxisAlignedClip();
                draw_list_scrollbar(rt, st, &layout, cw - 6.0);
            }
            NoteFilter::All => {
                let sel_item = selected_item(st).cloned();
                let show_detail = layout.split || (st.narrow_detail_open && sel_item.is_some());
                let show_list = layout.split || !show_detail;

                // 1. Left Note List Pane
                if show_list {
                    let clip_l = D2D_RECT_F {
                        left: (layout.left_pane.l - 2.0).max(0.0),
                        top: layout.left_pane.t,
                        right: layout.left_pane.r + 2.0,
                        bottom: layout.left_pane.b,
                    };
                    rt.PushAxisAlignedClip(&clip_l, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                    rt.SetTransform(&Matrix3x2::translation(0.0, -st.scroll_y));

                    let b_sel_border = mk_brush(
                        rt,
                        [
                            pal.accent[0],
                            pal.accent[1],
                            pal.accent[2],
                            if st.dark { 0.58 } else { 0.52 },
                        ],
                    );

                    if st.snap.items.is_empty() {
                        let msg = if !st.snap.query.trim().is_empty() {
                            "没有匹配的便签"
                        } else {
                            "还没有便签，点右上角「+ 新建便签」"
                        };
                        let _ = d2d.font_body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                        draw_str(
                            rt,
                            &d2d.font_body,
                            msg,
                            D2D_RECT_F {
                                left: layout.left_pane.l + 8.0,
                                top: layout.left_pane.t + 40.0,
                                right: layout.left_pane.r - 8.0,
                                bottom: layout.left_pane.t + 80.0,
                            },
                            &b_ink3,
                        );
                        let _ = d2d.font_body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                    } else {
                        for (idx, item) in st.snap.items.iter().enumerate() {
                            let card = compact_note_row_rect(&layout, idx);
                            if card.b < layout.left_pane.t + st.scroll_y - 4.0
                                || card.t > layout.left_pane.b + st.scroll_y + 4.0
                            {
                                continue;
                            }
                            let is_selected =
                                st.selected_note_id.as_deref() == Some(item.id.as_str());
                            let is_hov = st.hover == NotesHit::ListSelect(idx);
                            let card_inset = D2D_RECT_F {
                                left: card.l + 0.5,
                                top: card.t + 0.5,
                                right: card.r - 0.5,
                                bottom: card.b - 0.5,
                            };
                            let rr = D2D1_ROUNDED_RECT {
                                rect: card_inset,
                                radiusX: UiRadius::CARD,
                                radiusY: UiRadius::CARD,
                            };
                            rt.FillRoundedRectangle(&rr, &b_card);
                            if is_selected {
                                if let Some(ref bs) = b_sel {
                                    rt.FillRoundedRectangle(&rr, bs);
                                }
                            } else if is_hov {
                                if let Some(ref bh) = b_hov {
                                    rt.FillRoundedRectangle(&rr, bh);
                                }
                            }
                            if is_selected {
                                if let Some(ref bsb) = b_sel_border {
                                    rt.DrawRoundedRectangle(&rr, bsb, 1.0, None);
                                }
                            } else if let Some(ref bb) = b_border {
                                rt.DrawRoundedRectangle(&rr, bb, 1.0, None);
                            }

                            let text_l = card.l + 14.0;
                            let text_r = card.r - 12.0;
                            let title_r = if item.pinned {
                                icons::draw_kubai_icon(
                                    &rt_base,
                                    KubaiIcon::Pin,
                                    card.r - 22.0,
                                    card.t + 11.0,
                                    11.0,
                                    &b_accent,
                                    d2d.round_stroke.as_ref(),
                                    false,
                                );
                                (text_r - 14.0).max(text_l + 24.0)
                            } else {
                                text_r
                            };
                            draw_str(
                                rt,
                                &d2d.font_bold,
                                &item.display_title,
                                D2D_RECT_F {
                                    left: text_l,
                                    top: card.t + 8.0,
                                    right: title_r,
                                    bottom: card.t + 26.0,
                                },
                                &b_ink1,
                            );
                            let preview_text = if item.preview.is_empty() {
                                "暂无内容"
                            } else {
                                item.preview.as_str()
                            };
                            draw_str(
                                rt,
                                &d2d.font_small,
                                preview_text,
                                D2D_RECT_F {
                                    left: text_l,
                                    top: card.t + 28.0,
                                    right: text_r,
                                    bottom: card.t + 44.0,
                                },
                                &b_ink2,
                            );
                            let meta = build_meta_line(item, now_ms);
                            draw_str(
                                rt,
                                &d2d.font_small,
                                &meta,
                                D2D_RECT_F {
                                    left: text_l,
                                    top: card.t + 45.0,
                                    right: text_r,
                                    bottom: card.t + 60.0,
                                },
                                &b_ink3,
                            );
                        }
                    }

                    rt.SetTransform(&Matrix3x2::identity());
                    rt.PopAxisAlignedClip();
                    let sb_x = if layout.split {
                        layout.left_pane.r + 1.5
                    } else {
                        cw - 6.0
                    };
                    draw_list_scrollbar(rt, st, &layout, sb_x);
                }

                // Vertical hairline divider in split mode
                if layout.split {
                    rt.DrawLine(
                        D2D_POINT_2F {
                            x: layout.split_divider_x,
                            y: layout.list_top + 4.0,
                        },
                        D2D_POINT_2F {
                            x: layout.split_divider_x,
                            y: layout.list_bottom - 4.0,
                        },
                        &b_hair,
                        1.0,
                        None,
                    );
                }

                // 2. Right Markdown Preview / In-Place Editor Pane
                if show_detail {
                    let dr = compute_detail_rects(layout.detail_pane, !layout.split);
                    let pane_rr = D2D1_ROUNDED_RECT {
                        rect: dr.pane.d2d(),
                        radiusX: UiRadius::CARD,
                        radiusY: UiRadius::CARD,
                    };
                    if let Some(ref bdb) = b_detail_bg {
                        rt.FillRoundedRectangle(&pane_rr, bdb);
                    }
                    if st.editing_body {
                        rt.DrawRoundedRectangle(&pane_rr, &b_accent, 1.2, None);
                    } else if let Some(ref bb) = b_border {
                        rt.DrawRoundedRectangle(&pane_rr, bb, 1.0, None);
                    }

                    if let Some(item) = sel_item {
                        if let Some(bb) = dr.back_btn {
                            draw_btn(
                                rt,
                                &d2d.font_btn_center,
                                bb,
                                "← 列表",
                                if st.hover == NotesHit::DetailBack {
                                    soft_btn_hov
                                } else {
                                    soft_btn_bg
                                },
                                pal.ink_primary,
                                None,
                            );
                        }

                        draw_str(
                            rt,
                            &d2d.font_detail_title,
                            &item.display_title,
                            dr.title_rect.d2d(),
                            &b_ink1,
                        );
                        if let Some(mr) = dr.meta_rect {
                            let time_str = format_note_time(item.updated_at, now_ms);
                            let _ = d2d.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                            draw_str(rt, &d2d.font_small, &time_str, mr.d2d(), &b_ink3);
                            let _ = d2d.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                        }
                        // Row 1 right: list Pin-to-Top toggle button
                        let pin_hov = st.hover == NotesHit::DetailPinNote;
                        let pin_pill_bg = if item.pinned {
                            [pal.accent[0], pal.accent[1], pal.accent[2], if pin_hov { 0.24 } else { 0.16 }]
                        } else if pin_hov {
                            soft_btn_hov
                        } else {
                            [0.0, 0.0, 0.0, 0.0]
                        };
                        if pin_pill_bg[3] > 0.001 {
                            if let Some(bp) = mk_brush(rt, pin_pill_bg) {
                                rt.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT {
                                        rect: dr.pin_note_btn.d2d(),
                                        radiusX: UiRadius::CONTROL,
                                        radiusY: UiRadius::CONTROL,
                                    },
                                    &bp,
                                );
                            }
                        }
                        let pin_icon_brush = if item.pinned {
                            &b_accent
                        } else if pin_hov {
                            &b_ink1
                        } else {
                            &b_ink3
                        };
                        icons::draw_kubai_icon(
                            &rt_base,
                            KubaiIcon::Pin,
                            (dr.pin_note_btn.l + dr.pin_note_btn.r - 13.0) * 0.5,
                            (dr.pin_note_btn.t + dr.pin_note_btn.b - 13.0) * 0.5,
                            13.0,
                            pin_icon_brush,
                            d2d.round_stroke.as_ref(),
                            false,
                        );

                        if st.editing_body {
                            for &(b, op) in &dr.fmt_btns {
                                let hovered = st.hover == NotesHit::DetailFmt(op);
                                let bg = if hovered { soft_btn_hov } else { soft_btn_bg };
                                if let Some(bf) = mk_brush(rt, bg) {
                                    rt.FillRoundedRectangle(
                                        &D2D1_ROUNDED_RECT {
                                            rect: b.d2d(),
                                            radiusX: UiRadius::CONTROL,
                                            radiusY: UiRadius::CONTROL,
                                        },
                                        &bf,
                                    );
                                }
                                draw_rich_format_glyph(
                                    &rt_base,
                                    &d2d.typo,
                                    b.d2d(),
                                    op,
                                    &b_ink1,
                                    &b_accent,
                                );
                            }
                            if let Some(hr) = dr.autosave_hint_rect {
                                let _ =
                                    d2d.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                                let hint = if st.save_failed { "未保存" } else { "MD · 自动保存" };
                                draw_str(rt, &d2d.font_small, hint, hr.d2d(), &b_ink3);
                                let _ =
                                    d2d.font_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                            }
                            draw_btn(
                                rt,
                                &d2d.font_btn_center,
                                dr.done_btn,
                                if st.save_failed { "重试" } else { "完成" },
                                if st.hover == NotesHit::DetailDone {
                                    [pal.accent[0], pal.accent[1], pal.accent[2], 0.88]
                                } else {
                                    pal.accent
                                },
                                [1.0, 1.0, 1.0, 1.0],
                                None,
                            );
                        } else {
                            let ghost_bg = [0.0, 0.0, 0.0, 0.0];
                            draw_btn(
                                rt,
                                &d2d.font_btn_center,
                                dr.edit_btn,
                                "编辑",
                                if st.hover == NotesHit::DetailEdit {
                                    pal.accent
                                } else {
                                    [pal.accent[0], pal.accent[1], pal.accent[2], 0.14]
                                },
                                if st.hover == NotesHit::DetailEdit {
                                    [1.0, 1.0, 1.0, 1.0]
                                } else {
                                    pal.accent
                                },
                                None,
                            );
                            draw_btn(
                                rt,
                                &d2d.font_btn_center,
                                dr.copy_btn,
                                "复制",
                                if st.hover == NotesHit::DetailCopy {
                                    soft_btn_hov
                                } else {
                                    soft_btn_bg
                                },
                                if st.hover == NotesHit::DetailCopy {
                                    pal.ink_primary
                                } else {
                                    pal.ink_secondary
                                },
                                None,
                            );
                            let pin_bg = if item.on_desktop {
                                [pal.accent[0], pal.accent[1], pal.accent[2], 0.16]
                            } else if st.hover == NotesHit::DetailPin {
                                soft_btn_hov
                            } else {
                                soft_btn_bg
                            };
                            draw_btn(
                                rt,
                                &d2d.font_btn_center,
                                dr.pin_btn,
                                if item.on_desktop { "已在桌面" } else { "贴到桌面" },
                                pin_bg,
                                if item.on_desktop {
                                    pal.accent
                                } else {
                                    pal.ink_secondary
                                },
                                None,
                            );
                            draw_btn(
                                rt,
                                &d2d.font_btn_center,
                                dr.history_btn,
                                "历史",
                                if st.hover == NotesHit::DetailHistory {
                                    soft_btn_hov
                                } else {
                                    ghost_bg
                                },
                                if st.hover == NotesHit::DetailHistory {
                                    pal.ink_primary
                                } else {
                                    pal.ink_muted
                                },
                                None,
                            );
                            draw_btn(
                                rt,
                                &d2d.font_btn_center,
                                dr.export_btn,
                                "导出",
                                if st.hover == NotesHit::DetailExportMd {
                                    soft_btn_hov
                                } else {
                                    ghost_bg
                                },
                                if st.hover == NotesHit::DetailExportMd {
                                    pal.ink_primary
                                } else {
                                    pal.ink_muted
                                },
                                None,
                            );
                            draw_btn(
                                rt,
                                &d2d.font_btn_center,
                                dr.trash_btn,
                                "删除",
                                if st.hover == NotesHit::DetailTrash {
                                    [
                                        pal.status_danger[0],
                                        pal.status_danger[1],
                                        pal.status_danger[2],
                                        0.18,
                                    ]
                                } else {
                                    ghost_bg
                                },
                                if st.hover == NotesHit::DetailTrash {
                                    pal.status_danger
                                } else {
                                    pal.ink_muted
                                },
                                None,
                            );
                        }

                        let div_l = dr.pane.l + 14.0;
                        let div_r = dr.pane.r - 14.0;
                        rt.DrawLine(
                            D2D_POINT_2F {
                                x: div_l,
                                y: dr.divider_y,
                            },
                            D2D_POINT_2F {
                                x: div_r,
                                y: dr.divider_y,
                            },
                            &b_hair,
                            1.0,
                            None,
                        );
                        if item.todo_total > 0 && !st.editing_body {
                            let ratio = (item.todo_done as f32 / item.todo_total as f32).clamp(0.0, 1.0);
                            let prog_w = (div_r - div_l) * ratio;
                            if prog_w >= 1.5 {
                                let prog_col = if item.todo_done >= item.todo_total {
                                    [0.16, 0.74, 0.44, 0.92]
                                } else {
                                    [pal.accent[0], pal.accent[1], pal.accent[2], 0.88]
                                };
                                if let Some(b_prog) = mk_brush(rt, prog_col) {
                                    rt.FillRoundedRectangle(
                                        &D2D1_ROUNDED_RECT {
                                            rect: D2D_RECT_F {
                                                left: div_l,
                                                top: dr.divider_y - 1.0,
                                                right: div_l + prog_w,
                                                bottom: dr.divider_y + 1.0,
                                            },
                                            radiusX: 1.0,
                                            radiusY: 1.0,
                                        },
                                        &b_prog,
                                    );
                                }
                            }
                        }

                        if !st.editing_body {
                            if item.body.trim().is_empty() {
                                let _ = d2d.font_body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                                draw_str(
                                    rt,
                                    &d2d.font_body,
                                    "双击此处或点击「编辑」开始书写 Markdown 便签",
                                    D2D_RECT_F {
                                        left: dr.body_rect.l,
                                        top: dr.body_rect.t + 36.0,
                                        right: dr.body_rect.r,
                                        bottom: dr.body_rect.t + 72.0,
                                    },
                                    &b_ink3,
                                );
                                let _ = d2d.font_body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                                new_md_outcome = Some(MdRenderOutcome::default());
                                clamped_detail_scroll = Some(0.0);
                            } else {
                                let md_style = MdRenderStyle {
                                    base_font_size: 13.0,
                                    text_col: pal.ink_primary,
                                    muted_col: pal.ink_muted,
                                    accent_col: pal.accent,
                                    rule_col: pal.hairline,
                                    code_bg_col: if st.dark {
                                        [1.0, 1.0, 1.0, 0.08]
                                    } else {
                                        [0.059, 0.090, 0.165, 0.06]
                                    },
                                    opacity: 1.0,
                                };
                                let out = render_markdown_box(
                                    &rt_base,
                                    &d2d.typo,
                                    &item.body,
                                    Some(&item.display_title),
                                    dr.body_rect.d2d(),
                                    st.detail_scroll_y,
                                    &md_style,
                                );
                                let vp_h = dr.body_rect.h().max(16.0);
                                let max_s = (out.total_content_height - vp_h).max(0.0);
                                clamped_detail_scroll = Some(st.detail_scroll_y.clamp(0.0, max_s));
                                new_md_outcome = Some(out);
                            }
                        }
                    } else {
                        let _ = d2d.font_body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                        draw_str(
                            rt,
                            &d2d.font_body,
                            "选择一条便签查看内容，或点击右上角「+ 新建便签」",
                            D2D_RECT_F {
                                left: dr.pane.l + 16.0,
                                top: dr.pane.t + dr.pane.h() * 0.42,
                                right: dr.pane.r - 16.0,
                                bottom: dr.pane.t + dr.pane.h() * 0.42 + 32.0,
                            },
                            &b_ink3,
                        );
                        let _ = d2d.font_body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                        new_md_outcome = Some(MdRenderOutcome::default());
                    }
                }
            }
        }

        let lost = d2d_kit::is_device_lost(&rt.EndDraw(None, None));
        if let Some(out) = new_md_outcome {
            st.detail_md_outcome = out;
        }
        if let Some(s) = clamped_detail_scroll {
            st.detail_scroll_y = s;
        }
        lost
    }
}

unsafe fn draw_list_scrollbar(
    rt: &ID2D1HwndRenderTarget,
    st: &NotesViewState,
    layout: &NotesLayout,
    x_left: f32,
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
                    left: x_left,
                    top: thumb_y,
                    right: x_left + 3.5,
                    bottom: thumb_y + thumb_h,
                },
                radiusX: 1.75,
                radiusY: 1.75,
            },
            &b_thumb,
        );
    }
}

unsafe fn arm_confirm_timer(hwnd: HWND) {
    let _ = SetTimer(hwnd, TIMER_CONFIRM_RESET, 3000, None);
}

unsafe fn handle_click(hwnd: HWND, hit: NotesHit, click_x: f32, click_y: f32) {
    let owner = match state(hwnd) {
        Some(st) => st.owner_hwnd,
        None => return,
    };
    match hit {
        NotesHit::VersionBack => {
            exit_versions_view(hwnd);
        }
        NotesHit::VersionRestore(idx) => {
            let pair = state(hwnd).and_then(|st| {
                st.versions.as_ref().and_then(|vers| {
                    vers.versions
                        .get(idx)
                        .map(|v| (vers.note_id.clone(), v.id.clone()))
                })
            });
            if let Some((note_id, version_id)) = pair {
                exit_versions_view(hwnd);
                push_command(owner, NotesCommand::RestoreVersion { note_id, version_id });
            }
        }
        NotesHit::NewNote => {
            if !save_body_edit(hwnd, true) { return; }
            if let Some(st) = state_mut(hwnd) {
                st.confirm = None;
            }
            let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
            push_command(owner, NotesCommand::CreateNote);
        }
        NotesHit::ExportAllZip => {
            if !save_body_edit(hwnd, true) { return; }
            if let Some(st) = state_mut(hwnd) {
                st.confirm = None;
            }
            let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
            push_command(owner, NotesCommand::ExportAllZip);
        }
        NotesHit::SearchBox => {
            if !save_body_edit(hwnd, true) { return; }
            if let Some(st) = state_mut(hwnd) {
                st.search_focused = true;
            }
            position_child_edits(hwnd);
            if let Ok(ctl) = GetDlgItem(hwnd, ID_SEARCH) {
                let _ = SetFocus(ctl);
            }
            let _ = InvalidateRect(hwnd, None, false);
        }
        NotesHit::ClearSearch => {
            let filter = state_mut(hwnd)
                .map(|st| {
                    st.snap.query.clear();
                    st.search_focused = true;
                    st.scroll_y = 0.0;
                    st.snap.filter
                })
                .unwrap_or(NoteFilter::All);
            LAST_QUERY_STATE.with(|s| *s.borrow_mut() = (filter, String::new()));
            set_search_text(hwnd, "");
            position_child_edits(hwnd);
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
            let changed = state(hwnd).is_some_and(|st| st.snap.filter != next);
            if changed {
                if !save_body_edit(hwnd, true) { return; }
                let query = state_mut(hwnd)
                    .map(|st| {
                        st.snap.filter = next;
                        st.snap.feedback = None;
                        st.scroll_y = 0.0;
                        st.detail_scroll_y = 0.0;
                        st.narrow_detail_open = false;
                        st.confirm = None;
                        st.snap.query.clone()
                    })
                    .unwrap_or_default();
                let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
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
            let should_empty = state_mut(hwnd)
                .map(|st| {
                    if matches!(st.confirm, Some(ConfirmAction::EmptyTrash)) {
                        st.confirm = None;
                        true
                    } else {
                        st.confirm = Some(ConfirmAction::EmptyTrash);
                        false
                    }
                })
                .unwrap_or(false);
            if should_empty {
                let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
                push_command(owner, NotesCommand::EmptyTrash);
            } else {
                arm_confirm_timer(hwnd);
            }
            let _ = InvalidateRect(hwnd, None, false);
        }
        NotesHit::ListSelect(idx) => {
            let clicked_id = state(hwnd)
                .and_then(|st| st.snap.items.get(idx).map(|it| it.id.clone()));
            if let Some(id) = clicked_id {
                let is_different = state(hwnd)
                    .is_some_and(|st| st.selected_note_id.as_deref() != Some(id.as_str()));
                if is_different && !save_body_edit(hwnd, true) { return; }
                if let Some(st) = state_mut(hwnd) {
                    st.selected_note_id = Some(id);
                    st.narrow_detail_open = true;
                    if is_different {
                        st.detail_scroll_y = 0.0;
                    }
                }
                position_child_edits(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        NotesHit::DetailBack => {
            if !save_body_edit(hwnd, true) { return; }
            if let Some(st) = state_mut(hwnd) {
                st.narrow_detail_open = false;
            }
            position_child_edits(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
        }
        NotesHit::DetailPinNote => {
            if let Some(note_id) = state(hwnd).and_then(|st| st.selected_note_id.clone()) {
                push_command(owner, NotesCommand::TogglePinNote { note_id });
            }
        }
        NotesHit::DetailEdit => {
            enter_body_edit(hwnd);
        }
        NotesHit::DetailCopy => {
            if let Some(note_id) = state(hwnd).and_then(|st| st.selected_note_id.clone()) {
                push_command(owner, NotesCommand::CopyNote { note_id });
            }
        }
        NotesHit::DetailDone => {
            save_body_edit(hwnd, true);
        }
        NotesHit::DetailFmt(op) => {
            if let Ok(edit) = GetDlgItem(hwnd, ID_BODY_EDIT) {
                sticky_editor::apply_format_op(edit, op);
                let _ = SetTimer(hwnd, TIMER_BODY_AUTOSAVE, BODY_AUTOSAVE_MS, None);
            }
        }
        NotesHit::DetailPin => {
            if !save_body_edit(hwnd, true) { return; }
            if let Some(note_id) = state(hwnd).and_then(|st| st.selected_note_id.clone()) {
                push_command(owner, NotesCommand::PinToDesktop { note_id });
            }
        }
        NotesHit::DetailHistory => {
            if !save_body_edit(hwnd, true) { return; }
            if let Some(note_id) = state(hwnd).and_then(|st| st.selected_note_id.clone()) {
                push_command(owner, NotesCommand::LoadVersions { note_id });
            }
        }
        NotesHit::DetailExportMd => {
            if let Some(note_id) = state(hwnd).and_then(|st| st.selected_note_id.clone()) {
                push_command(owner, NotesCommand::ExportNoteMd { note_id });
            }
        }
        NotesHit::DetailTrash => {
            if let Some(note_id) = state(hwnd).and_then(|st| st.selected_note_id.clone()) {
                if !save_body_edit(hwnd, true) { return; }
                push_command(owner, NotesCommand::TrashNote { note_id });
            }
        }
        NotesHit::DetailCheckbox(line_idx) => {
            if let Some(note_id) = state(hwnd).and_then(|st| st.selected_note_id.clone()) {
                push_command(owner, NotesCommand::ToggleTodoChecked { note_id, line_idx });
            }
        }
        NotesHit::DetailLink => {
            let url = state(hwnd).and_then(|st| match st.detail_md_outcome.hit_test(click_x, click_y) {
                Some(MdHitTarget::Link(u)) => Some(u.clone()),
                _ => None,
            });
            if let Some(u) = url {
                open_url_in_browser(&u);
            }
        }
        NotesHit::RowRestore(idx) => {
            if let Some(note_id) = state(hwnd)
                .and_then(|st| st.snap.items.get(idx).map(|it| it.id.clone()))
            {
                push_command(owner, NotesCommand::RestoreNote { note_id });
            }
        }
        NotesHit::RowDeleteForever(idx) => {
            if let Some(note_id) = state(hwnd)
                .and_then(|st| st.snap.items.get(idx).map(|it| it.id.clone()))
            {
                let confirmed = state_mut(hwnd)
                    .map(|st| {
                        let ok = matches!(
                            &st.confirm,
                            Some(ConfirmAction::DeleteForever(id)) if id == &note_id
                        );
                        if ok {
                            st.confirm = None;
                            true
                        } else {
                            st.confirm = Some(ConfirmAction::DeleteForever(note_id.clone()));
                            false
                        }
                    })
                    .unwrap_or(false);
                if confirmed {
                    let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
                    push_command(owner, NotesCommand::DeleteForever { note_id });
                } else {
                    arm_confirm_timer(hwnd);
                }
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        NotesHit::TodoCheck(idx) => {
            if let Some((note_id, line_idx)) = state(hwnd)
                .and_then(|st| st.snap.todos.get(idx).map(|t| (t.note_id.clone(), t.line_idx)))
            {
                push_command(owner, NotesCommand::ToggleTodoChecked { note_id, line_idx });
            }
        }
        NotesHit::TodoPriority(idx) => {
            if let Some((note_id, line_idx)) = state(hwnd)
                .and_then(|st| st.snap.todos.get(idx).map(|t| (t.note_id.clone(), t.line_idx)))
            {
                push_command(
                    owner,
                    NotesCommand::ToggleTodoPriority { note_id, line_idx },
                );
            }
        }
        NotesHit::TodoDesktop(idx) => {
            if let Some(note_id) = state(hwnd)
                .and_then(|st| st.snap.todos.get(idx).map(|t| t.note_id.clone()))
            {
                push_command(owner, NotesCommand::PinToDesktop { note_id });
            }
        }
        NotesHit::TodoOpenNote(idx) => {
            let target_id = state(hwnd)
                .and_then(|st| st.snap.todos.get(idx).map(|t| t.note_id.clone()));
            if let Some(note_id) = target_id {
                if let Some(st) = state_mut(hwnd) {
                    st.snap.filter = NoteFilter::All;
                    st.snap.query.clear();
                    st.search_focused = false;
                    st.snap.feedback = None;
                    st.scroll_y = 0.0;
                    st.detail_scroll_y = 0.0;
                    st.pending_select_note = Some(note_id);
                    st.narrow_detail_open = true;
                }
                LAST_QUERY_STATE.with(|s| *s.borrow_mut() = (NoteFilter::All, String::new()));
                set_search_text(hwnd, "");
                position_child_edits(hwnd);
                push_command(
                    owner,
                    NotesCommand::Refresh {
                        filter: NoteFilter::All,
                        query: String::new(),
                    },
                );
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        NotesHit::DetailBody | NotesHit::RowCard(_) | NotesHit::None => {
            if let Some(st) = state_mut(hwnd) {
                if st.confirm.is_some() {
                    st.confirm = None;
                    let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
                    let _ = InvalidateRect(hwnd, None, false);
                }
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
            if let Some(st) = state_mut(hwnd) {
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
                position_child_edits(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            if let Some(st) = state(hwnd) {
                let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
                let ctl = HWND(lparam.0 as *mut core::ffi::c_void);
                let is_body = GetDlgItem(hwnd, ID_BODY_EDIT)
                    .map(|h| h == ctl)
                    .unwrap_or(false);
                let pal = if st.dark {
                    ThemePalette::DARK
                } else {
                    ThemePalette::LIGHT
                };
                let bg = if is_body {
                    editor_bg_rgb(st.dark)
                } else {
                    search_bg_rgb(st.dark)
                };
                let _ = SetBkColor(hdc, rgb_to_colorref(bg));
                let _ = SetTextColor(
                    hdc,
                    rgb_to_colorref([pal.ink_primary[0], pal.ink_primary[1], pal.ink_primary[2]]),
                );
                let brush = if is_body {
                    st.editor_brush
                } else {
                    st.field_brush
                };
                return LRESULT(brush.0 as isize);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if id == ID_SEARCH && code == EN_SETFOCUS {
                if let Some(st) = state_mut(hwnd) {
                    st.search_focused = true;
                }
                position_child_edits(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
            } else if id == ID_SEARCH && code == EN_KILLFOCUS {
                if let Some(st) = state_mut(hwnd) {
                    st.search_focused = false;
                }
                position_child_edits(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
            } else if id == ID_SEARCH && code == EN_CHANGE {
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
            } else if id == ID_BODY_EDIT && code == EN_CHANGE {
                let suppressed = state(hwnd).map(|s| s.suppress_body_change).unwrap_or(false);
                if !suppressed && state(hwnd).is_some_and(|s| s.editing_body) {
                    if let Some(st) = state_mut(hwnd) {
                        st.save_failed = false;
                        st.snap.feedback = None;
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                    let _ = SetTimer(hwnd, TIMER_BODY_AUTOSAVE, BODY_AUTOSAVE_MS, None);
                }
            }
            LRESULT(0)
        }
        WM_APP_COMMIT_BODY_EDIT => {
            save_body_edit(hwnd, true);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if (wparam.0 & 0xFFFF) as u32 == VK_ESCAPE.0 as u32 {
                if state(hwnd).is_some_and(|s| s.versions.is_some()) {
                    exit_versions_view(hwnd);
                    return LRESULT(0);
                }
                if state(hwnd).is_some_and(|s| s.editing_body) {
                    save_body_edit(hwnd, true);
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
                let has_sel = selected_item(st).is_some();
                let next = hit_test(
                    &layout,
                    st.versions.is_some(),
                    st.versions.as_ref().map(|v| v.versions.len()).unwrap_or(0),
                    st.snap.filter,
                    !st.snap.query.is_empty(),
                    st.snap.counts.trash,
                    st.snap.items.len(),
                    st.snap.todos.len(),
                    has_sel,
                    st.narrow_detail_open,
                    st.editing_body,
                    &st.detail_md_outcome,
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
                let cursor_id = match hovered {
                    NotesHit::SearchBox => IDC_IBEAM,
                    NotesHit::None | NotesHit::RowCard(_) | NotesHit::DetailBody => IDC_ARROW,
                    _ => IDC_HAND,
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
            let mut pt = POINT {
                x: (lparam.0 & 0xFFFF) as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            let _ = ScreenToClient(hwnd, &mut pt);
            if let Some(st) = state_mut(hwnd) {
                let x = pt.x as f32 / st.scale;
                let y = pt.y as f32 / st.scale;
                let over_detail = st.versions.is_none()
                    && st.snap.filter == NoteFilter::All
                    && !st.editing_body
                    && selected_item(st).is_some()
                    && (layout.split || st.narrow_detail_open)
                    && layout.detail_pane.contains(x, y);
                if over_detail {
                    let dr = compute_detail_rects(layout.detail_pane, !layout.split);
                    let vp_h = dr.body_rect.h().max(16.0);
                    let max_s = (st.detail_md_outcome.total_content_height - vp_h).max(0.0);
                    if max_s > 0.5 {
                        let step = (delta / 120.0) * 44.0;
                        let next = (st.detail_scroll_y - step).clamp(0.0, max_s);
                        if (next - st.detail_scroll_y).abs() > 0.25 {
                            st.detail_scroll_y = next;
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                } else {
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
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (cw, ch) = content_size_dip(hwnd);
            let layout = compute_layout(cw, ch);
            let (hit, x, y) = state(hwnd)
                .map(|st| {
                    let x = (lparam.0 & 0xFFFF) as i16 as f32 / st.scale;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / st.scale;
                    let has_sel = selected_item(st).is_some();
                    let h = hit_test(
                        &layout,
                        st.versions.is_some(),
                        st.versions.as_ref().map(|v| v.versions.len()).unwrap_or(0),
                        st.snap.filter,
                        !st.snap.query.is_empty(),
                        st.snap.counts.trash,
                        st.snap.items.len(),
                        st.snap.todos.len(),
                        has_sel,
                        st.narrow_detail_open,
                        st.editing_body,
                        &st.detail_md_outcome,
                        st.scroll_y,
                        x,
                        y,
                    );
                    (h, x, y)
                })
                .unwrap_or((NotesHit::None, 0.0, 0.0));
            if !matches!(hit, NotesHit::DetailFmt(_) | NotesHit::SearchBox) {
                let _ = SetFocus(hwnd);
            }
            handle_click(hwnd, hit, x, y);
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let (cw, ch) = content_size_dip(hwnd);
            let layout = compute_layout(cw, ch);
            let hit = state(hwnd)
                .map(|st| {
                    let x = (lparam.0 & 0xFFFF) as i16 as f32 / st.scale;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / st.scale;
                    let has_sel = selected_item(st).is_some();
                    hit_test(
                        &layout,
                        st.versions.is_some(),
                        st.versions.as_ref().map(|v| v.versions.len()).unwrap_or(0),
                        st.snap.filter,
                        !st.snap.query.is_empty(),
                        st.snap.counts.trash,
                        st.snap.items.len(),
                        st.snap.todos.len(),
                        has_sel,
                        st.narrow_detail_open,
                        st.editing_body,
                        &st.detail_md_outcome,
                        st.scroll_y,
                        x,
                        y,
                    )
                })
                .unwrap_or(NotesHit::None);
            match hit {
                NotesHit::DetailBody => {
                    enter_body_edit(hwnd);
                }
                NotesHit::ListSelect(idx) => {
                    let id = state(hwnd)
                        .and_then(|st| st.snap.items.get(idx).map(|it| it.id.clone()));
                    if let Some(id) = id {
                        if !save_body_edit(hwnd, true) { return LRESULT(0); }
                        if let Some(st) = state_mut(hwnd) {
                            st.selected_note_id = Some(id);
                            st.narrow_detail_open = true;
                        }
                        enter_body_edit(hwnd);
                    }
                }
                _ => {}
            }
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
            } else if wparam.0 == TIMER_BODY_AUTOSAVE {
                let _ = KillTimer(hwnd, TIMER_BODY_AUTOSAVE);
                save_body_edit(hwnd, false);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let _ = KillTimer(hwnd, TIMER_CONFIRM_RESET);
            let _ = KillTimer(hwnd, TIMER_BODY_AUTOSAVE);
            restore_body_edit_proc(hwnd);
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
                if !st.body_font.0.is_null() {
                    let _ = DeleteObject(st.body_font);
                }
                if !st.field_brush.0.is_null() {
                    let _ = DeleteObject(st.field_brush);
                }
                if !st.editor_brush.0.is_null() {
                    let _ = DeleteObject(st.editor_brush);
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
    fn layout_fits_narrow_split_and_wide_without_overlap() {
        for (cw, ch) in [
            (380.0f32, 596.0),
            (508.0, 640.0),
            (520.0, 640.0),
            (594.0, 640.0),
            (760.0, 680.0),
        ] {
            let l = compute_layout(cw, ch);
            assert!(l.export_zip_btn.l > l.pad_x + 40.0);
            assert!(l.export_zip_btn.r < l.new_btn.l);
            assert!(l.search_edit.r < l.search_clear.l + 1.0);
            assert!(l.chip_all.r <= l.chip_todos.l);
            assert!(l.chip_todos.r <= l.chip_trash.l);
            assert!(l.chip_trash.r <= l.empty_trash_btn.l + 1.0, "cw={cw}");

            if l.split {
                assert!(l.left_pane.r < l.split_divider_x);
                assert!(l.split_divider_x < l.detail_pane.l);
            }

            let dr = compute_detail_rects(l.detail_pane, !l.split);
            assert!(dr.title_rect.r <= dr.pin_note_btn.l, "cw={cw}");
            assert!(dr.pin_note_btn.r <= dr.pane.r, "cw={cw}");
            assert!(dr.edit_btn.r <= dr.copy_btn.l, "cw={cw}");
            assert!(dr.copy_btn.r <= dr.pin_btn.l, "cw={cw}");
            assert!(dr.pin_btn.r <= dr.history_btn.l, "cw={cw}");
            assert!(dr.history_btn.r <= dr.export_btn.l, "cw={cw}");
            assert!(dr.export_btn.r <= dr.trash_btn.l, "cw={cw}");
            assert!(dr.trash_btn.r <= dr.pane.r, "cw={cw}");

            assert!(!dr.fmt_btns.is_empty(), "cw={cw}");
            for pair in dr.fmt_btns.windows(2) {
                assert!(pair[0].0.r <= pair[1].0.l, "cw={cw}");
            }
            if let Some((last, _)) = dr.fmt_btns.last() {
                assert!(last.r <= dr.done_btn.l, "cw={cw}");
            }
            assert!(dr.done_btn.r <= dr.pane.r, "cw={cw}");
            assert!(dr.body_rect.t > dr.divider_y, "cw={cw}");
            assert!(dr.body_rect.b > dr.body_rect.t + 20.0, "cw={cw}");

            let tor = todo_row_rects(&l, 0);
            assert!(tor.check_hit.r < tor.text_left);
            assert!(tor.text_right <= tor.prio_btn.l);
            assert!(tor.prio_btn.r <= tor.desktop_btn.l);
            assert!(tor.desktop_btn.r <= tor.open_btn.l);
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
    fn hit_test_dispatches_split_pane_todos_trash_and_versions() {
        let l = compute_layout(594.0, 640.0);
        assert!(l.split);
        let mid = |b: BoxD| ((b.l + b.r) * 0.5, (b.t + b.b) * 0.5);
        let empty_md = MdRenderOutcome::default();

        let (x, y) = mid(l.new_btn);
        assert_eq!(
            hit_test(
                &l, false, 0, NoteFilter::All, false, 0, 0, 0, false, false, false, &empty_md, 0.0,
                x, y
            ),
            NotesHit::NewNote
        );

        let (x, y) = mid(l.search_box);
        assert_eq!(
            hit_test(
                &l, false, 0, NoteFilter::All, false, 0, 0, 0, false, false, false, &empty_md, 0.0,
                x, y
            ),
            NotesHit::SearchBox
        );

        // Left pane list selection
        let row1 = compact_note_row_rect(&l, 1);
        let (x, y) = mid(row1);
        assert_eq!(
            hit_test(
                &l, false, 0, NoteFilter::All, false, 0, 3, 0, true, false, false, &empty_md, 0.0,
                x, y
            ),
            NotesHit::ListSelect(1)
        );

        // Right detail pane preview actions
        let dr = compute_detail_rects(l.detail_pane, false);
        let (x, y) = mid(dr.pin_note_btn);
        assert_eq!(
            hit_test(
                &l, false, 0, NoteFilter::All, false, 0, 3, 0, true, false, false, &empty_md, 0.0,
                x, y
            ),
            NotesHit::DetailPinNote
        );
        let (x, y) = mid(dr.edit_btn);
        assert_eq!(
            hit_test(
                &l, false, 0, NoteFilter::All, false, 0, 3, 0, true, false, false, &empty_md, 0.0,
                x, y
            ),
            NotesHit::DetailEdit
        );
        let (x, y) = mid(dr.copy_btn);
        assert_eq!(
            hit_test(
                &l, false, 0, NoteFilter::All, false, 0, 3, 0, true, false, false, &empty_md, 0.0,
                x, y
            ),
            NotesHit::DetailCopy
        );
        let (x, y) = mid(dr.pin_btn);
        assert_eq!(
            hit_test(
                &l, false, 0, NoteFilter::All, false, 0, 3, 0, true, false, false, &empty_md, 0.0,
                x, y
            ),
            NotesHit::DetailPin
        );
        let (x, y) = mid(dr.history_btn);
        assert_eq!(
            hit_test(
                &l, false, 0, NoteFilter::All, false, 0, 3, 0, true, false, false, &empty_md, 0.0,
                x, y
            ),
            NotesHit::DetailHistory
        );

        // Right detail pane edit rich-text toolbar
        let (bold_box, bold_op) = dr.fmt_btns[0];
        assert_eq!(bold_op, StickyFormatOp::Bold);
        let (x, y) = mid(bold_box);
        assert_eq!(
            hit_test(
                &l, false, 0, NoteFilter::All, false, 0, 3, 0, true, false, true, &empty_md, 0.0,
                x, y
            ),
            NotesHit::DetailFmt(StickyFormatOp::Bold)
        );
        let (x, y) = mid(dr.done_btn);
        assert_eq!(
            hit_test(
                &l, false, 0, NoteFilter::All, false, 0, 3, 0, true, false, true, &empty_md, 0.0,
                x, y
            ),
            NotesHit::DetailDone
        );

        // Todo aggregate row
        let tor = todo_row_rects(&l, 0);
        let (x, y) = mid(tor.check_hit);
        assert_eq!(
            hit_test(
                &l, false, 0, NoteFilter::OpenTodos, false, 0, 0, 2, false, false, false,
                &empty_md, 0.0, x, y
            ),
            NotesHit::TodoCheck(0)
        );
        let (x, y) = mid(tor.desktop_btn);
        assert_eq!(
            hit_test(
                &l, false, 0, NoteFilter::OpenTodos, false, 0, 0, 2, false, false, false,
                &empty_md, 0.0, x, y
            ),
            NotesHit::TodoDesktop(0)
        );
        let (x, y) = mid(tor.open_btn);
        assert_eq!(
            hit_test(
                &l, false, 0, NoteFilter::OpenTodos, false, 0, 0, 2, false, false, false,
                &empty_md, 0.0, x, y
            ),
            NotesHit::TodoOpenNote(0)
        );

        // Version history overlay
        let (x, y) = mid(l.back_btn);
        assert_eq!(
            hit_test(
                &l, true, 3, NoteFilter::All, false, 0, 0, 0, false, false, false, &empty_md, 0.0,
                x, y
            ),
            NotesHit::VersionBack
        );
        let vr = version_row_rects(&l, 2);
        let (x, y) = mid(vr.restore_btn);
        assert_eq!(
            hit_test(
                &l, true, 3, NoteFilter::All, false, 0, 0, 0, false, false, false, &empty_md, 0.0,
                x, y
            ),
            NotesHit::VersionRestore(2)
        );
    }
}
