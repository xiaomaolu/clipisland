//! Unified Direct2D layered context menu engine (`WS_EX_LAYERED` + 9-slice D2D shadow).
//!
//! Replaces all legacy Win32 `CreatePopupMenu` / `TrackPopupMenu` grey system menus across
//! Tray, Dynamic Island (Quick Clear & File Shelf), Desktop Widgets, and Desktop Zones with
//! a theme-aware, high-DPI, vector-icon Raycast/macOS-grade popup menu.

use crate::kubai_icons::KubaiIcon;
use crate::platform_win::d2d_kit::{self, CachedAlign, CachedFontKind};
use crate::platform_win::dwm::disable_dwm_frame;
use crate::platform_win::icons;
use crate::platform_win::layered_surface::{LayeredD2dSurface, ShadowSpec};
use crate::platform_win::typography::TypographyContext;
use crate::ui_model::{ThemePalette, UiRadius};
use std::cell::RefCell;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1RenderTarget, ID2D1StrokeStyle,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SPACE,
    VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowLongPtrW, GetWindowThreadProcessId,
    IsWindow, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow,
    ShowWindow, TranslateMessage, GWL_EXSTYLE, IDC_ARROW, MA_ACTIVATE, MSG, SW_SHOW,
    WA_INACTIVE, WM_ACTIVATE, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS,
    WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCACTIVATE, WM_NCLBUTTONDOWN,
    WM_NCRBUTTONDOWN, WM_NULL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const MENU_CLASS: PCWSTR = w!("ClipIslandD2dPopupMenuWnd");

const SHADOW_PAD_X: f32 = 18.0;
const SHADOW_PAD_TOP: f32 = 12.0;
const SHADOW_PAD_BOTTOM: f32 = 22.0;

const CARD_PAD_X: f32 = 6.0;
const CARD_PAD_Y: f32 = 6.0;
const ACTION_ROW_H: f32 = 32.0;
const CHIPS_ROW_H: f32 = 34.0;
const SEP_ROW_H: f32 = 9.0;

#[derive(Clone, Copy, Debug)]
pub struct MenuChip<'a> {
    pub id: usize,
    pub label: &'a str,
    pub active: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum MenuEntry<'a> {
    Action {
        id: usize,
        label: &'a str,
        meta: &'a str,
        icon: Option<KubaiIcon>,
        checked: bool,
        enabled: bool,
        danger: bool,
        confirm_label: Option<&'a str>,
    },
    Chips {
        label: &'a str,
        chips: &'a [MenuChip<'a>],
    },
    Separator,
}

impl<'a> MenuEntry<'a> {
    pub const fn action(id: usize, label: &'a str) -> Self {
        Self::Action {
            id,
            label,
            meta: "",
            icon: None,
            checked: false,
            enabled: true,
            danger: false,
            confirm_label: None,
        }
    }

    pub const fn with_icon(mut self, icon: KubaiIcon) -> Self {
        if let Self::Action { icon: ref mut slot, .. } = self {
            *slot = Some(icon);
        }
        self
    }

    pub const fn with_meta(mut self, meta: &'a str) -> Self {
        if let Self::Action { meta: ref mut slot, .. } = self {
            *slot = meta;
        }
        self
    }

    pub const fn with_checked(mut self, checked: bool) -> Self {
        if let Self::Action { checked: ref mut slot, .. } = self {
            *slot = checked;
        }
        self
    }

    pub const fn with_enabled(mut self, enabled: bool) -> Self {
        if let Self::Action { enabled: ref mut slot, .. } = self {
            *slot = enabled;
        }
        self
    }

    pub const fn danger(mut self) -> Self {
        if let Self::Action { danger: ref mut slot, .. } = self {
            *slot = true;
        }
        self
    }

    pub const fn with_confirm(mut self, confirm_label: &'a str) -> Self {
        if let Self::Action {
            confirm_label: ref mut slot,
            ..
        } = self
        {
            *slot = Some(confirm_label);
        }
        self
    }

    pub const fn chips(label: &'a str, chips: &'a [MenuChip<'a>]) -> Self {
        Self::Chips { label, chips }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuHit {
    None,
    Action(usize),
    Chip { entry_idx: usize, chip_idx: usize },
}

struct MenuRenderer {
    factory: ID2D1Factory,
    typo: TypographyContext,
    stroke: Option<ID2D1StrokeStyle>,
    surface: LayeredD2dSurface,
}

struct ActiveMenu {
    hwnd: HWND,
    dark: bool,
    low_power: bool,
    scale: f32,
    dst_x: i32,
    dst_y: i32,
    card_w: f32,
    card_h: f32,
    has_left_gutter: bool,
    hover: MenuHit,
    armed_confirm: Option<usize>,
    selected_id: usize,
    tracking_mouse: bool,
    /// Set only after the show/foreground handshake has finished. Early
    /// WM_NCACTIVATE(0)/WM_ACTIVATE(WA_INACTIVE)/WM_KILLFOCUS notifications
    /// emitted while the popup is being shown must not dismiss it.
    ready: bool,
    done: bool,
    entries: Vec<OwnedEntry>,
}

#[derive(Clone)]
struct OwnedChip {
    id: usize,
    label: String,
    active: bool,
}

#[derive(Clone)]
enum OwnedEntry {
    Action {
        id: usize,
        label: String,
        meta: String,
        icon: Option<KubaiIcon>,
        checked: bool,
        enabled: bool,
        danger: bool,
        confirm_label: Option<String>,
    },
    Chips {
        label: String,
        chips: Vec<OwnedChip>,
    },
    Separator,
}

impl OwnedEntry {
    fn from_ref(e: &MenuEntry<'_>) -> Self {
        match *e {
            MenuEntry::Action {
                id,
                label,
                meta,
                icon,
                checked,
                enabled,
                danger,
                confirm_label,
            } => Self::Action {
                id,
                label: label.to_string(),
                meta: meta.to_string(),
                icon,
                checked,
                enabled,
                danger,
                confirm_label: confirm_label.map(str::to_string),
            },
            MenuEntry::Chips { label, chips } => Self::Chips {
                label: label.to_string(),
                chips: chips
                    .iter()
                    .map(|c| OwnedChip {
                        id: c.id,
                        label: c.label.to_string(),
                        active: c.active,
                    })
                    .collect(),
            },
            MenuEntry::Separator => Self::Separator,
        }
    }

    fn row_height(&self) -> f32 {
        match self {
            Self::Action { .. } => ACTION_ROW_H,
            Self::Chips { .. } => CHIPS_ROW_H,
            Self::Separator => SEP_ROW_H,
        }
    }
}

thread_local! {
    static RENDERER: RefCell<Option<MenuRenderer>> = const { RefCell::new(None) };
    static ACTIVE_MENU: RefCell<Option<ActiveMenu>> = const { RefCell::new(None) };
}

/// Drops the thread-local menu renderer (factory, surface, stroke and typography) on the UI
/// thread before process exit, avoiding a late DXGI factory release during `ExitProcess`.
pub fn release_thread_renderer() {
    RENDERER.with(|slot| {
        let _ = slot.borrow_mut().take();
    });
}

fn approx_text_w(s: &str, cjk_w: f32, ascii_w: f32) -> f32 {
    s.chars()
        .map(|ch| if ch.is_ascii() { ascii_w } else { cjk_w })
        .sum()
}

fn compute_menu_metrics(entries: &[OwnedEntry], min_w: f32) -> (f32, f32, bool) {
    let mut has_gutter = false;
    let mut max_row_w = min_w.max(196.0);
    let mut total_h = CARD_PAD_Y * 2.0;

    for e in entries {
        total_h += e.row_height();
        if let OwnedEntry::Action { icon, checked, .. } = e {
            if icon.is_some() || (*checked && icon.is_none()) {
                has_gutter = true;
            }
        }
    }

    let gutter_w = if has_gutter { 26.0 } else { 0.0 };
    for e in entries {
        match e {
            OwnedEntry::Action {
                label,
                meta,
                icon,
                checked,
                confirm_label,
                ..
            } => {
                let lbl_w = approx_text_w(label, 13.0, 7.2)
                    .max(confirm_label.as_deref().map(|c| approx_text_w(c, 13.0, 7.2)).unwrap_or(0.0));
                let meta_w = if meta.is_empty() {
                    0.0
                } else {
                    approx_text_w(meta, 11.5, 6.6) + 18.0
                };
                let right_check_w = if *checked && icon.is_some() { 18.0 } else { 0.0 };
                let row_w = CARD_PAD_X * 2.0 + 20.0 + gutter_w + lbl_w + meta_w + right_check_w;
                max_row_w = max_row_w.max(row_w);
            }
            OwnedEntry::Chips { label, chips } => {
                let lbl_w = approx_text_w(label, 12.5, 7.0);
                let chips_w: f32 = chips
                    .iter()
                    .map(|c| approx_text_w(&c.label, 11.5, 6.8) + 16.0)
                    .sum::<f32>()
                    + 6.0;
                let row_w = CARD_PAD_X * 2.0 + 20.0 + lbl_w + 14.0 + chips_w;
                max_row_w = max_row_w.max(row_w);
            }
            OwnedEntry::Separator => {}
        }
    }

    (max_row_w.clamp(196.0, 356.0).ceil(), total_h.ceil(), has_gutter)
}

fn chips_track_rect(card_w: f32, row_top: f32, chips: &[OwnedChip]) -> D2D_RECT_F {
    let chips_w: f32 = chips
        .iter()
        .map(|c| (approx_text_w(&c.label, 11.5, 6.6) + 16.0).max(38.0))
        .sum::<f32>()
        + 4.0;
    let max_track = (card_w - CARD_PAD_X * 2.0 - 72.0).max(96.0);
    let track_w = chips_w.min(max_track);
    let right = card_w - CARD_PAD_X - 6.0;
    D2D_RECT_F {
        left: right - track_w,
        top: row_top + 4.0,
        right,
        bottom: row_top + CHIPS_ROW_H - 4.0,
    }
}

fn hit_test_entries(entries: &[OwnedEntry], card_w: f32, lx: f32, ly: f32) -> MenuHit {
    if lx < CARD_PAD_X || lx > card_w - CARD_PAD_X || ly < CARD_PAD_Y {
        return MenuHit::None;
    }
    let mut y = CARD_PAD_Y;
    for (idx, entry) in entries.iter().enumerate() {
        let rh = entry.row_height();
        if ly >= y && ly < y + rh {
            return match entry {
                OwnedEntry::Action { enabled, .. } => {
                    if *enabled {
                        MenuHit::Action(idx)
                    } else {
                        MenuHit::None
                    }
                }
                OwnedEntry::Chips { chips, .. } => {
                    if chips.is_empty() {
                        return MenuHit::None;
                    }
                    let tr = chips_track_rect(card_w, y, chips);
                    if lx >= tr.left && lx <= tr.right && ly >= tr.top && ly <= tr.bottom {
                        let cell_w = (tr.right - tr.left) / chips.len() as f32;
                        let ci = (((lx - tr.left) / cell_w).floor() as usize).min(chips.len() - 1);
                        MenuHit::Chip {
                            entry_idx: idx,
                            chip_idx: ci,
                        }
                    } else {
                        MenuHit::None
                    }
                }
                OwnedEntry::Separator => MenuHit::None,
            };
        }
        y += rh;
    }
    MenuHit::None
}

/// Computes `(dst_x, dst_y)` of the layered HWND (including shadow padding) so the visible card
/// stays completely inside `work` and flips cleanly above/left when near screen or taskbar edges.
pub fn place_menu_on_work_area(
    anchor_px: POINT,
    card_w_px: i32,
    card_h_px: i32,
    pad_x_px: i32,
    pad_top_px: i32,
    work: RECT,
    prefer_above: bool,
) -> (i32, i32) {
    let margin = 6;
    let mut card_x = anchor_px.x;
    if card_x + card_w_px > work.right - margin {
        card_x = (anchor_px.x - card_w_px).max(work.left + margin);
    }
    card_x = card_x.clamp(
        work.left + margin,
        (work.right - card_w_px - margin).max(work.left + margin),
    );

    let mut card_y = if prefer_above {
        anchor_px.y - card_h_px - 4
    } else {
        anchor_px.y + 2
    };
    if !prefer_above && card_y + card_h_px > work.bottom - margin {
        let flipped = anchor_px.y - card_h_px - 2;
        if flipped >= work.top + margin {
            card_y = flipped;
        }
    } else if prefer_above && card_y < work.top + margin {
        card_y = anchor_px.y + 4;
    }
    card_y = card_y.clamp(
        work.top + margin,
        (work.bottom - card_h_px - margin).max(work.top + margin),
    );

    (card_x - pad_x_px, card_y - pad_top_px)
}

fn work_area_for_point(pt: POINT) -> RECT {
    unsafe {
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            }
        }
    }
}

/// Opens a synchronous modal Direct2D context menu at `screen_pt` (or current cursor if `None`)
/// and returns the chosen command ID (`0` if cancelled/dismissed).
///
/// Callers MUST drop any `RefCell` borrows (`APP`, `MANAGER`, etc.) before calling this function.
pub fn show_popup_menu(
    owner: HWND,
    screen_pt: Option<POINT>,
    dark: bool,
    prefer_above: bool,
    entries: &[MenuEntry<'_>],
) -> usize {
    if entries.is_empty() {
        return 0;
    }
    // Only one synchronous popup loop may own the thread-local `ACTIVE_MENU` state. A nested
    // invocation (for example from a click dispatched by the outer loop) must not overwrite it:
    // doing so orphans the outer topmost window and leaves it impossible to dismiss.
    let already_open = ACTIVE_MENU.with(|slot| match slot.try_borrow() {
        Ok(guard) => guard.is_some(),
        Err(_) => true,
    });
    if already_open {
        return 0;
    }
    let anchor = screen_pt.unwrap_or_else(|| {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        pt
    });

    let owned: Vec<OwnedEntry> = prune_separators(entries)
        .into_iter()
        .map(|e| OwnedEntry::from_ref(&e))
        .collect();
    if owned.is_empty() {
        return 0;
    }

    let scale = unsafe {
        let dpi = if !owner.is_invalid() {
            GetDpiForWindow(owner)
        } else {
            96
        };
        if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
    };

    let (card_w, card_h, has_left_gutter) = compute_menu_metrics(&owned, 204.0);
    let total_w_dip = card_w + SHADOW_PAD_X * 2.0;
    let total_h_dip = card_h + SHADOW_PAD_TOP + SHADOW_PAD_BOTTOM;
    let win_w_px = (total_w_dip * scale).round() as i32;
    let win_h_px = (total_h_dip * scale).round() as i32;
    let card_w_px = (card_w * scale).round() as i32;
    let card_h_px = (card_h * scale).round() as i32;
    let pad_x_px = (SHADOW_PAD_X * scale).round() as i32;
    let pad_top_px = (SHADOW_PAD_TOP * scale).round() as i32;

    let work = work_area_for_point(anchor);
    let (dst_x, dst_y) = place_menu_on_work_area(
        anchor,
        card_w_px,
        card_h_px,
        pad_x_px,
        pad_top_px,
        work,
        prefer_above,
    );
    // Desktop cards and organizer zones are `WS_EX_NOACTIVATE` overlay windows. They must not be
    // used as the foreground owner: `SetForegroundWindow` rejects them, and the old fallback
    // attached our input queue to whatever window happened to be foreground. On an idle desktop
    // that is Explorer, where `SetForegroundWindow` then waits on the shell's activation
    // processing and can stall both the app and system input. The right-click that opened this
    // menu already grants our process foreground permission, so activate only the menu itself.
    let owner_noactivate = if owner.is_invalid() {
        false
    } else {
        let ex_style = unsafe { GetWindowLongPtrW(owner, GWL_EXSTYLE) } as usize;
        (ex_style & WS_EX_NOACTIVATE.0 as usize) != 0
    };

    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(menu_wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: MENU_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            MENU_CLASS,
            w!(""),
            WS_POPUP,
            dst_x,
            dst_y,
            win_w_px,
            win_h_px,
            owner,
            None,
            hinst,
            None,
        ) else {
            return 0;
        };
        if hwnd.is_invalid() {
            return 0;
        }
        disable_dwm_frame(hwnd);

        let inserted = ACTIVE_MENU.with(|slot| {
            let Ok(mut guard) = slot.try_borrow_mut() else {
                return false;
            };
            *guard = Some(ActiveMenu {
                hwnd,
                dark,
                low_power: false,
                scale,
                dst_x,
                dst_y,
                card_w,
                card_h,
                has_left_gutter,
                hover: MenuHit::None,
                armed_confirm: None,
                selected_id: 0,
                tracking_mouse: false,
                ready: false,
                done: false,
                entries: owned,
            });
            true
        });
        if !inserted {
            let _ = DestroyWindow(hwnd);
            return 0;
        }

        render_active_menu();
        // Standard tray-menu foreground handshake: make the tray owner foreground first,
        // then show and focus the popup. If the foreground lock still blocks the switch
        // (common when the tray callback arrives from Explorer rather than direct input),
        // temporarily attach to the foreground thread and retry.
        if !owner.is_invalid() && !owner_noactivate {
            let _ = SetForegroundWindow(owner);
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
        if GetForegroundWindow() != hwnd && !owner_noactivate {
            let fg = GetForegroundWindow();
            if !fg.is_invalid() {
                let fg_thread = GetWindowThreadProcessId(fg, None);
                let cur_thread = GetCurrentThreadId();
                if fg_thread != 0 && fg_thread != cur_thread {
                    let attached = AttachThreadInput(cur_thread, fg_thread, true);
                    let _ = BringWindowToTop(hwnd);
                    let _ = SetForegroundWindow(hwnd);
                    let _ = SetFocus(hwnd);
                    if attached.as_bool() {
                        let _ = AttachThreadInput(cur_thread, fg_thread, false);
                    }
                }
            }
        }
        // All transient activation/focus churn from showing the popup has now been
        // processed synchronously. Only from this point on does losing activation
        // mean the user dismissed the menu.
        menu_mark_ready(hwnd);

        let mut quit_code: Option<i32> = None;
        let mut msg = MSG::default();
        loop {
            let finished = ACTIVE_MENU.with(|slot| {
                slot.try_borrow()
                    .ok()
                    .and_then(|g| g.as_ref().map(|m| m.done || !IsWindow(m.hwnd).as_bool()))
                    .unwrap_or(true)
            });
            if finished {
                break;
            }
            let ret = GetMessageW(&mut msg, None, 0, 0);
            if ret.0 <= 0 {
                if msg.message == WM_QUIT {
                    quit_code = Some(msg.wParam.0 as i32);
                }
                break;
            }
            if matches!(
                msg.message,
                WM_LBUTTONDOWN
                    | WM_RBUTTONDOWN
                    | WM_MBUTTONDOWN
                    | WM_NCLBUTTONDOWN
                    | WM_NCRBUTTONDOWN
            ) && msg.hwnd != hwnd
            {
                close_active_menu(0);
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Release ACTIVE_MENU borrow BEFORE calling DestroyWindow — DestroyWindow synchronously
        // dispatches WM_NCACTIVATE / WM_KILLFOCUS -> close_active_menu -> borrow_mut().
        let taken = ACTIVE_MENU.with(|slot| {
            let Ok(mut guard) = slot.try_borrow_mut() else {
                return None;
            };
            if guard.as_ref().is_some_and(|m| m.hwnd == hwnd) {
                guard.take()
            } else {
                None
            }
        });
        let result = taken.map(|m| m.selected_id).unwrap_or(0);
        // Always clean up this invocation's window, even if the thread-local state was lost.
        if IsWindow(hwnd).as_bool() {
            let _ = DestroyWindow(hwnd);
        }

        if let Some(code) = quit_code {
            PostQuitMessage(code);
        }
        result
    }
}

fn prune_separators<'a>(entries: &[MenuEntry<'a>]) -> Vec<MenuEntry<'a>> {
    let mut out: Vec<MenuEntry<'a>> = Vec::with_capacity(entries.len());
    for e in entries {
        if matches!(e, MenuEntry::Separator) {
            if out.is_empty() || matches!(out.last(), Some(MenuEntry::Separator)) {
                continue;
            }
        }
        out.push(*e);
    }
    if matches!(out.last(), Some(MenuEntry::Separator)) {
        out.pop();
    }
    out
}

fn close_active_menu(selected_id: usize) {
    let hwnd = ACTIVE_MENU.with(|slot| {
        let Ok(mut guard) = slot.try_borrow_mut() else {
            return None;
        };
        if let Some(ref mut m) = *guard {
            if selected_id != 0 {
                m.selected_id = selected_id;
            }
            m.done = true;
            Some(m.hwnd)
        } else {
            None
        }
    });
    if let Some(h) = hwnd {
        unsafe {
            let _ = PostMessageW(h, WM_NULL, WPARAM(0), LPARAM(0));
        }
    }
}

fn step_keyboard_selection(delta: isize) {
    let changed = ACTIVE_MENU.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return false;
        };
        let Some(ref mut m) = *borrow else {
            return false;
        };
        let enabled_indices: Vec<usize> = m
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| match e {
                OwnedEntry::Action { enabled: true, .. } => Some(i),
                _ => None,
            })
            .collect();
        if enabled_indices.is_empty() {
            return false;
        }
        let next_idx = match m.hover {
            MenuHit::Action(cur) => {
                if let Some(pos) = enabled_indices.iter().position(|&i| i == cur) {
                    let len = enabled_indices.len() as isize;
                    let np = (pos as isize + delta).rem_euclid(len) as usize;
                    enabled_indices[np]
                } else if delta >= 0 {
                    enabled_indices[0]
                } else {
                    *enabled_indices.last().unwrap()
                }
            }
            _ => {
                if delta >= 0 {
                    enabled_indices[0]
                } else {
                    *enabled_indices.last().unwrap()
                }
            }
        };
        m.hover = MenuHit::Action(next_idx);
        m.armed_confirm = None;
        true
    });
    if changed {
        render_active_menu();
    }
}

fn activate_hit(hit: MenuHit) {
    enum Outcome {
        None,
        Repaint,
        Select(usize),
    }
    let outcome = ACTIVE_MENU.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return Outcome::None;
        };
        let Some(ref mut m) = *borrow else {
            return Outcome::None;
        };
        match hit {
            MenuHit::Action(idx) => {
                if let Some(OwnedEntry::Action {
                    id,
                    enabled: true,
                    ref confirm_label,
                    ..
                }) = m.entries.get(idx)
                {
                    if confirm_label.is_some() && m.armed_confirm != Some(idx) {
                        m.armed_confirm = Some(idx);
                        Outcome::Repaint
                    } else {
                        Outcome::Select(*id)
                    }
                } else {
                    Outcome::None
                }
            }
            MenuHit::Chip {
                entry_idx,
                chip_idx,
            } => {
                if let Some(OwnedEntry::Chips { chips, .. }) = m.entries.get(entry_idx) {
                    if let Some(c) = chips.get(chip_idx) {
                        return Outcome::Select(c.id);
                    }
                }
                Outcome::None
            }
            MenuHit::None => Outcome::None,
        }
    });
    match outcome {
        Outcome::Repaint => render_active_menu(),
        Outcome::Select(id) => close_active_menu(id),
        Outcome::None => {}
    }
}

fn menu_mark_ready(hwnd: HWND) {
    ACTIVE_MENU.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some(m) = guard.as_mut().filter(|m| m.hwnd == hwnd) {
                m.ready = true;
            }
        }
    });
}

fn menu_is_ready(hwnd: HWND) -> bool {
    ACTIVE_MENU.with(|slot| {
        slot.try_borrow()
            .ok()
            .and_then(|guard| guard.as_ref().filter(|m| m.hwnd == hwnd).map(|m| m.ready))
            .unwrap_or(false)
    })
}

unsafe extern "system" fn menu_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_ACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                // Ignore deactivation notifications emitted while the popup is being shown.
                if menu_is_ready(hwnd) {
                    close_active_menu(0);
                }
            }
            LRESULT(0)
        }
        WM_NCACTIVATE => {
            // WM_NCACTIVATE can toggle transiently while the system resolves the
            // foreground window (and while the popup is not yet ready). It is not a
            // reliable dismissal signal; real dismissal arrives via WM_ACTIVATE /
            // WM_KILLFOCUS / outside mouse-down.
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CLOSE => {
            close_active_menu(0);
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            if menu_is_ready(hwnd) {
                close_active_menu(0);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut need_track = false;
            let mut dirty = false;
            ACTIVE_MENU.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut m) = *guard {
                        if m.hwnd != hwnd {
                            return;
                        }
                        if !m.tracking_mouse {
                            m.tracking_mouse = true;
                            need_track = true;
                        }
                        let mut pt = POINT {
                            x: (lparam.0 & 0xFFFF) as i16 as i32,
                            y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                        };
                        if pt.x == 0 && pt.y == 0 {
                            let _ = GetCursorPos(&mut pt);
                            let _ = ScreenToClient(hwnd, &mut pt);
                        }
                        let lx = pt.x as f32 / m.scale - SHADOW_PAD_X;
                        let ly = pt.y as f32 / m.scale - SHADOW_PAD_TOP;
                        let next_hit = hit_test_entries(&m.entries, m.card_w, lx, ly);
                        if m.hover != next_hit {
                            if let Some(armed) = m.armed_confirm {
                                if next_hit != MenuHit::Action(armed) {
                                    m.armed_confirm = None;
                                }
                            }
                            m.hover = next_hit;
                            dirty = true;
                        }
                    }
                }
            });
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
                render_active_menu();
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let dirty = ACTIVE_MENU.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(ref mut m) = *guard {
                        m.tracking_mouse = false;
                        if m.hover != MenuHit::None || m.armed_confirm.is_some() {
                            m.hover = MenuHit::None;
                            m.armed_confirm = None;
                            return true;
                        }
                    }
                }
                false
            });
            if dirty {
                render_active_menu();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            let hit = ACTIVE_MENU.with(|slot| {
                slot.try_borrow().ok().and_then(|g| {
                    g.as_ref()
                        .filter(|m| m.hwnd == hwnd)
                        .map(|m| {
                            let lx = (lparam.0 & 0xFFFF) as i16 as f32 / m.scale - SHADOW_PAD_X;
                            let ly =
                                ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / m.scale - SHADOW_PAD_TOP;
                            let inside_card =
                                lx >= 0.0 && lx <= m.card_w && ly >= 0.0 && ly <= m.card_h;
                            (inside_card, hit_test_entries(&m.entries, m.card_w, lx, ly))
                        })
                })
            });
            if let Some((inside_card, h)) = hit {
                if !inside_card {
                    close_active_menu(0);
                } else {
                    activate_hit(h);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            // Allow press-drag-release menu invocation from a right-click gesture as well.
            let hit = ACTIVE_MENU.with(|slot| {
                slot.try_borrow().ok().and_then(|g| {
                    g.as_ref()
                        .filter(|m| m.hwnd == hwnd)
                        .and_then(|m| {
                            let lx = (lparam.0 & 0xFFFF) as i16 as f32 / m.scale - SHADOW_PAD_X;
                            let ly =
                                ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / m.scale - SHADOW_PAD_TOP;
                            let h = hit_test_entries(&m.entries, m.card_w, lx, ly);
                            match h {
                                MenuHit::Action(idx) => {
                                    if let Some(OwnedEntry::Action {
                                        confirm_label: Some(_),
                                        ..
                                    }) = m.entries.get(idx)
                                    {
                                        None
                                    } else {
                                        Some(h)
                                    }
                                }
                                MenuHit::Chip { .. } => Some(h),
                                MenuHit::None => None,
                            }
                        })
                })
            });
            if let Some(h) = hit {
                activate_hit(h);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = (wparam.0 & 0xFFFF) as u16;
            if vk == VK_ESCAPE.0 {
                close_active_menu(0);
            } else if vk == VK_DOWN.0 {
                step_keyboard_selection(1);
            } else if vk == VK_UP.0 {
                step_keyboard_selection(-1);
            } else if vk == VK_RETURN.0 || vk == VK_SPACE.0 {
                let cur = ACTIVE_MENU.with(|slot| {
                    slot.try_borrow()
                        .ok()
                        .and_then(|g| g.as_ref().map(|m| m.hover))
                        .unwrap_or(MenuHit::None)
                });
                activate_hit(cur);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn ensure_renderer(w_px: i32, h_px: i32) -> bool {
    RENDERER.with(|slot| {
        if slot.try_borrow().ok().is_some_and(|g| g.is_some()) {
            return true;
        }
        let created = (|| -> windows::core::Result<MenuRenderer> {
            let factory: ID2D1Factory =
                unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }?;
            let typo = TypographyContext::shared()?;
            let stroke = icons::create_round_stroke_style(&factory);
            let surface = LayeredD2dSurface::new(&factory, w_px.max(240), h_px.max(240))?;
            Ok(MenuRenderer {
                factory,
                typo,
                stroke,
                surface,
            })
        })();
        if let Ok(r) = created {
            if let Ok(mut guard) = slot.try_borrow_mut() {
                *guard = Some(r);
                return true;
            }
        }
        false
    })
}

fn render_active_menu() {
    let snapshot = ACTIVE_MENU.with(|slot| {
        slot.try_borrow().ok().and_then(|g| {
            g.as_ref().map(|m| {
                (
                    m.hwnd,
                    m.dark,
                    m.low_power,
                    m.scale,
                    m.dst_x,
                    m.dst_y,
                    m.card_w,
                    m.card_h,
                    m.has_left_gutter,
                    m.hover,
                    m.armed_confirm,
                    m.entries.clone(),
                )
            })
        })
    });
    let Some((
        hwnd,
        dark,
        low_power,
        scale,
        dst_x,
        dst_y,
        card_w,
        card_h,
        has_left_gutter,
        hover,
        armed_confirm,
        entries,
    )) = snapshot
    else {
        return;
    };

    let win_w_px = ((card_w + SHADOW_PAD_X * 2.0) * scale).round() as i32;
    let win_h_px = ((card_h + SHADOW_PAD_TOP + SHADOW_PAD_BOTTOM) * scale).round() as i32;
    if !ensure_renderer(win_w_px, win_h_px) {
        return;
    }

    RENDERER.with(|slot| {
        let Ok(mut guard) = slot.try_borrow_mut() else {
            return;
        };
        let Some(ref mut ren) = *guard else {
            return;
        };
        if ren.surface.ensure_size(win_w_px, win_h_px, scale).is_err() {
            return;
        }
        let shadow = if low_power {
            [None, None]
        } else {
            [
                Some(ShadowSpec {
                    x: SHADOW_PAD_X,
                    y: SHADOW_PAD_TOP,
                    w: card_w,
                    h: card_h,
                    radius: UiRadius::PANEL,
                    offset_y: 8.0,
                    sigma: 11.0,
                    max_alpha: if dark { 0.42 } else { 0.22 },
                    contact: true,
                    cutout_interior: false,
                }),
                None,
            ]
        };

        let pal = if dark {
            ThemePalette::DARK
        } else {
            ThemePalette::LIGHT
        };
        let rt: ID2D1RenderTarget = ren.surface.rt.clone().into();
        ren.typo.apply_render_target_tuning(&rt, dark);

        let ox = SHADOW_PAD_X;
        let oy = SHADOW_PAD_TOP;
        let stroke = ren.stroke.as_ref();

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F::default()));
            ren.surface.draw_d2d_shadows(&ren.factory, shadow);

            let card_bg = if dark {
                [0.110, 0.118, 0.138, 0.985]
            } else {
                [0.992, 0.994, 0.998, 0.992]
            };
            let (
                Some(b_bg),
                Some(b_border),
                Some(b_inner_hl),
                Some(b_ink1),
                Some(b_ink2),
                Some(b_ink3),
                Some(b_hair),
                Some(b_accent),
                Some(b_danger),
                Some(b_white),
                Some(b_hover),
                Some(b_sel),
                Some(b_danger_soft),
            ) = (
                d2d_kit::cached_brush(&rt, card_bg),
                d2d_kit::cached_brush(&rt, pal.island_border),
                d2d_kit::cached_brush(&rt, pal.island_inner_hl),
                d2d_kit::cached_brush(&rt, pal.ink_primary),
                d2d_kit::cached_brush(&rt, pal.ink_secondary),
                d2d_kit::cached_brush(&rt, pal.ink_muted),
                d2d_kit::cached_brush(&rt, pal.hairline),
                d2d_kit::cached_brush(&rt, pal.accent),
                d2d_kit::cached_brush(&rt, pal.status_danger),
                d2d_kit::cached_brush(&rt, [1.0, 1.0, 1.0, 1.0]),
                d2d_kit::cached_brush(&rt, pal.row_hover),
                d2d_kit::cached_brush(&rt, pal.row_selected),
                d2d_kit::cached_brush(
                    &rt,
                    [
                        pal.status_danger[0],
                        pal.status_danger[1],
                        pal.status_danger[2],
                        if dark { 0.20 } else { 0.12 },
                    ],
                ),
            )
            else {
                let _ = rt.EndDraw(None, None);
                return;
            };

            let fmt_label = d2d_kit::cached_text_format(
                &ren.typo,
                CachedFontKind::UiNormal,
                12.5,
                CachedAlign::Leading,
                false,
            );
            let fmt_label_bold = d2d_kit::cached_text_format(
                &ren.typo,
                CachedFontKind::UiSemiBold,
                12.5,
                CachedAlign::Leading,
                false,
            );
            let fmt_meta = d2d_kit::cached_text_format(
                &ren.typo,
                CachedFontKind::UiNormal,
                11.0,
                CachedAlign::Trailing,
                false,
            );
            let fmt_chip = d2d_kit::cached_text_format(
                &ren.typo,
                CachedFontKind::UiSemiBold,
                11.0,
                CachedAlign::CenterMiddle,
                false,
            );

            if let Some(ref f) = fmt_label {
                let _ = f.SetParagraphAlignment(
                    windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                );
            }
            if let Some(ref f) = fmt_label_bold {
                let _ = f.SetParagraphAlignment(
                    windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                );
            }
            if let Some(ref f) = fmt_meta {
                let _ = f.SetParagraphAlignment(
                    windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                );
            }

            let card_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: ox,
                    top: oy,
                    right: ox + card_w,
                    bottom: oy + card_h,
                },
                radiusX: UiRadius::PANEL,
                radiusY: UiRadius::PANEL,
            };
            rt.FillRoundedRectangle(&card_rr, &b_bg);

            let gutter_w = if has_left_gutter { 26.0 } else { 0.0 };
            let mut y = oy + CARD_PAD_Y;

            for (idx, entry) in entries.iter().enumerate() {
                match entry {
                    OwnedEntry::Action {
                        label,
                        meta,
                        icon,
                        checked,
                        enabled,
                        danger,
                        confirm_label,
                        ..
                    } => {
                        let is_armed = armed_confirm == Some(idx);
                        let is_hov = hover == MenuHit::Action(idx) && *enabled;
                        let is_danger = *danger || is_armed;
                        let row_rect = D2D_RECT_F {
                            left: ox + CARD_PAD_X,
                            top: y + 1.0,
                            right: ox + card_w - CARD_PAD_X,
                            bottom: y + ACTION_ROW_H - 1.0,
                        };
                        if is_hov || is_armed {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: row_rect,
                                    radiusX: UiRadius::CONTROL,
                                    radiusY: UiRadius::CONTROL,
                                },
                                if is_danger { &b_danger_soft } else { &b_sel },
                            );
                        }

                        let fg_brush = if !*enabled {
                            &b_ink3
                        } else if is_danger {
                            &b_danger
                        } else {
                            &b_ink1
                        };
                        let icon_brush = if !*enabled {
                            &b_ink3
                        } else if is_danger {
                            &b_danger
                        } else if *checked || is_hov {
                            &b_accent
                        } else {
                            &b_ink2
                        };

                        let icon_cx = row_rect.left + 16.0;
                        let cy = (row_rect.top + row_rect.bottom) * 0.5;
                        if let Some(ic) = icon {
                            icons::draw_kubai_icon(
                                &rt,
                                *ic,
                                icon_cx - 7.5,
                                cy - 7.5,
                                15.0,
                                icon_brush,
                                stroke,
                                false,
                            );
                        } else if *checked && has_left_gutter {
                            draw_vector_checkmark(&rt, icon_cx, cy, &b_accent, stroke);
                        }

                        let right_check = *checked && icon.is_some();
                        if right_check {
                            draw_vector_checkmark(
                                &rt,
                                row_rect.right - 14.0,
                                cy,
                                &b_accent,
                                stroke,
                            );
                        }

                        let shown_label = if is_armed {
                            confirm_label.as_deref().unwrap_or(label.as_str())
                        } else {
                            label.as_str()
                        };
                        let text_left = row_rect.left + 10.0 + gutter_w;
                        let right_pad = if right_check { 26.0 } else { 10.0 };
                        let meta_reserve = if !is_armed && !meta.is_empty() {
                            approx_text_w(meta, 11.5, 6.6) + 14.0
                        } else {
                            0.0
                        };
                        let lbl_fmt = if is_armed || *checked {
                            fmt_label_bold.as_ref().or(fmt_label.as_ref())
                        } else {
                            fmt_label.as_ref()
                        };
                        if let Some(fmt) = lbl_fmt {
                            d2d_kit::draw_text_clipped(
                                &rt,
                                fmt,
                                shown_label,
                                D2D_RECT_F {
                                    left: text_left,
                                    top: row_rect.top,
                                    right: (row_rect.right - right_pad - meta_reserve)
                                        .max(text_left + 32.0),
                                    bottom: row_rect.bottom,
                                },
                                fg_brush,
                            );
                        }
                        if !is_armed && !meta.is_empty() {
                            if let Some(ref mf) = fmt_meta {
                                d2d_kit::draw_text_clipped(
                                    &rt,
                                    mf,
                                    meta,
                                    D2D_RECT_F {
                                        left: row_rect.left + 60.0,
                                        top: row_rect.top,
                                        right: row_rect.right - right_pad,
                                        bottom: row_rect.bottom,
                                    },
                                    &b_ink3,
                                );
                            }
                        }
                        y += ACTION_ROW_H;
                    }
                    OwnedEntry::Chips { label, chips } => {
                        let local_top = y - oy;
                        let tr_local = chips_track_rect(card_w, local_top, chips);
                        let tr = D2D_RECT_F {
                            left: ox + tr_local.left,
                            top: oy + tr_local.top,
                            right: ox + tr_local.right,
                            bottom: oy + tr_local.bottom,
                        };
                        if let Some(ref fmt) = fmt_label {
                            d2d_kit::draw_text_clipped(
                                &rt,
                                fmt,
                                label,
                                D2D_RECT_F {
                                    left: ox + CARD_PAD_X + 10.0,
                                    top: y,
                                    right: (tr.left - 8.0).max(ox + 40.0),
                                    bottom: y + CHIPS_ROW_H,
                                },
                                &b_ink2,
                            );
                        }
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: tr,
                                radiusX: UiRadius::CONTROL,
                                radiusY: UiRadius::CONTROL,
                            },
                            &b_sel,
                        );
                        if !chips.is_empty() {
                            let cell_w = (tr.right - tr.left) / chips.len() as f32;
                            for (ci, chip) in chips.iter().enumerate() {
                                let cr = D2D_RECT_F {
                                    left: tr.left + ci as f32 * cell_w + 2.0,
                                    top: tr.top + 2.0,
                                    right: tr.left + (ci + 1) as f32 * cell_w - 2.0,
                                    bottom: tr.bottom - 2.0,
                                };
                                let chip_hov = hover
                                    == MenuHit::Chip {
                                        entry_idx: idx,
                                        chip_idx: ci,
                                    };
                                if chip.active || chip_hov {
                                    rt.FillRoundedRectangle(
                                        &D2D1_ROUNDED_RECT {
                                            rect: cr,
                                            radiusX: UiRadius::CONTROL_INNER,
                                            radiusY: UiRadius::CONTROL_INNER,
                                        },
                                        if chip.active { &b_accent } else { &b_hover },
                                    );
                                }
                                if let Some(ref cf) = fmt_chip {
                                    d2d_kit::draw_text_clipped(
                                        &rt,
                                        cf,
                                        &chip.label,
                                        cr,
                                        if chip.active { &b_white } else { &b_ink2 },
                                    );
                                }
                            }
                        }
                        y += CHIPS_ROW_H;
                    }
                    OwnedEntry::Separator => {
                        let sy = y + SEP_ROW_H * 0.5;
                        rt.DrawLine(
                            D2D_POINT_2F {
                                x: ox + CARD_PAD_X + 8.0,
                                y: sy,
                            },
                            D2D_POINT_2F {
                                x: ox + card_w - CARD_PAD_X - 8.0,
                                y: sy,
                            },
                            &b_hair,
                            1.0,
                            None,
                        );
                        y += SEP_ROW_H;
                    }
                }
            }

            rt.DrawRoundedRectangle(&card_rr, &b_border, 1.0, None);
            rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: ox + 1.0,
                        top: oy + 1.0,
                        right: ox + card_w - 1.0,
                        bottom: oy + card_h - 1.0,
                    },
                    radiusX: UiRadius::PANEL_INNER_HL,
                    radiusY: UiRadius::PANEL_INNER_HL,
                },
                &b_inner_hl,
                0.7,
                None,
            );

            let _ = rt.EndDraw(None, None);
        }

        ren.surface.present(hwnd, dst_x, dst_y);
    });
}

unsafe fn draw_vector_checkmark(
    rt: &ID2D1RenderTarget,
    cx: f32,
    cy: f32,
    brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    stroke: Option<&ID2D1StrokeStyle>,
) {
    rt.DrawLine(
        D2D_POINT_2F {
            x: cx - 4.2,
            y: cy + 0.3,
        },
        D2D_POINT_2F {
            x: cx - 1.1,
            y: cy + 3.4,
        },
        brush,
        1.7,
        stroke,
    );
    rt.DrawLine(
        D2D_POINT_2F {
            x: cx - 1.1,
            y: cy + 3.4,
        },
        D2D_POINT_2F {
            x: cx + 4.4,
            y: cy - 3.2,
        },
        brush,
        1.7,
        stroke,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_popup_menu_is_rejected_without_overwriting_active_state() {
        ACTIVE_MENU.with(|slot| {
            *slot.borrow_mut() = Some(ActiveMenu {
                hwnd: HWND::default(),
                dark: false,
                low_power: false,
                scale: 1.0,
                dst_x: 0,
                dst_y: 0,
                card_w: 220.0,
                card_h: 120.0,
                has_left_gutter: false,
                hover: MenuHit::None,
                armed_confirm: None,
                selected_id: 0,
                tracking_mouse: false,
                ready: false,
                done: false,
                entries: Vec::new(),
            });
        });

        let cmd = show_popup_menu(
            HWND::default(),
            None,
            false,
            false,
            &[MenuEntry::action(1, "打开")],
        );
        assert_eq!(cmd, 0);
        let still_active = ACTIVE_MENU.with(|slot| slot.borrow().is_some());
        assert!(still_active, "nested call must not replace the active menu");
        ACTIVE_MENU.with(|slot| {
            slot.borrow_mut().take();
        });
    }

    #[test]
    fn prune_separators_strips_leading_trailing_and_consecutive_dividers() {
        let raw = [
            MenuEntry::Separator,
            MenuEntry::action(1, "打开"),
            MenuEntry::Separator,
            MenuEntry::Separator,
            MenuEntry::action(2, "退出").danger(),
            MenuEntry::Separator,
        ];
        let cleaned = prune_separators(&raw);
        assert_eq!(cleaned.len(), 3);
        assert!(matches!(cleaned[0], MenuEntry::Action { id: 1, .. }));
        assert!(matches!(cleaned[1], MenuEntry::Separator));
        assert!(matches!(
            cleaned[2],
            MenuEntry::Action {
                id: 2,
                danger: true,
                ..
            }
        ));
    }

    #[test]
    fn hit_test_and_work_area_placement_respect_bounds_and_flipping() {
        let chips = [
            MenuChip {
                id: 10,
                label: "70%",
                active: false,
            },
            MenuChip {
                id: 11,
                label: "100%",
                active: true,
            },
        ];
        let entries: Vec<OwnedEntry> = [
            MenuEntry::action(1, "编辑").with_icon(KubaiIcon::FileText),
            MenuEntry::action(2, "禁用项").with_enabled(false),
            MenuEntry::Separator,
            MenuEntry::chips("不透明度", &chips),
        ]
        .iter()
        .map(OwnedEntry::from_ref)
        .collect();

        let (w, h, gutter) = compute_menu_metrics(&entries, 200.0);
        assert!(gutter);
        assert!(w >= 200.0 && h > 90.0);

        // Enabled action hits cleanly
        assert_eq!(hit_test_entries(&entries, w, w * 0.5, CARD_PAD_Y + 12.0), MenuHit::Action(0));
        // Disabled action returns None
        assert_eq!(
            hit_test_entries(&entries, w, w * 0.5, CARD_PAD_Y + ACTION_ROW_H + 12.0),
            MenuHit::None
        );
        // Chip row hits first and second chip cleanly
        let chip_y = CARD_PAD_Y + ACTION_ROW_H * 2.0 + SEP_ROW_H + CHIPS_ROW_H * 0.5;
        assert_eq!(
            hit_test_entries(&entries, w, w - CARD_PAD_X - 16.0, chip_y),
            MenuHit::Chip {
                entry_idx: 3,
                chip_idx: 1,
            }
        );

        // Near bottom-right taskbar corner: flips left and above work area cleanly
        let work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let (dx, dy) = place_menu_on_work_area(
            POINT { x: 1900, y: 1030 },
            240,
            300,
            18,
            12,
            work,
            false,
        );
        let card_x = dx + 18;
        let card_y = dy + 12;
        assert!(card_x + 240 <= work.right - 6);
        assert!(card_y + 300 <= work.bottom - 6);
        assert!(card_x >= work.left + 6 && card_y >= work.top + 6);
    }
}
