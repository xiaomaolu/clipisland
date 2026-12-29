//! Embedded "分区与纳入规则" manager inside the Desktop Organizer settings tab.
//!
//! Hosted as a child HWND covering the settings content area (like the desktop-card detail
//! layer). The zone list, rule presets, toggles and buttons are Direct2D self-drawn with the
//! shared `ThemePalette`/`TypographyContext`; text fields are native `EDIT` children so IME
//! and clipboard work naturally. Saving posts the edited `DesktopZonesConfig` to the parent
//! settings window, which pushes it through the normal config-sync pipeline.

use crate::platform_win::d2d_kit;
use crate::platform_win::typography::TypographyContext;
use crate::ui_model::{ThemePalette, UiRadius};
use clipisland_core::desktop_zones::{
    DesktopZoneConfig, DesktopZonesConfig, ZoneRule, ZoneSortOrder, MAX_DESKTOP_ZONES,
};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
    ID2D1SolidColorBrush, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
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
    GetWindowTextLengthW, GetWindowTextW, LoadCursorW, MoveWindow, PostMessageW, RegisterClassW,
    SendMessageW, SetCursor, SetWindowLongPtrW, SetWindowTextW, ShowWindow, ES_AUTOHSCROLL,
    GWLP_USERDATA, HMENU, IDC_ARROW, IDC_HAND, SW_HIDE, SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_COMMAND, WM_CTLCOLOREDIT, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE,
    WM_NCDESTROY, WM_PAINT, WM_SETCURSOR, WM_SETFONT, WM_SIZE, WNDCLASSW, WS_CHILD,
    WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_TABSTOP, WS_VISIBLE,
};

pub use crate::platform_win::messages::WM_ZONE_EDITOR_ACTION;

const ZONE_EDITOR_CLASS: PCWSTR = w!("ClipIslandZoneEditorClass");
const ID_TITLE: i32 = 401;
const ID_EXT: i32 = 402;
const ID_KW: i32 = 403;
const EN_CHANGE: u32 = 0x0300;
const RULE_PRESETS_COUNT: usize = 11;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxD {
    pub l: f32,
    pub t: f32,
    pub r: f32,
    pub b: f32,
}

impl BoxD {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.l && x <= self.r && y >= self.t && y <= self.b
    }
    fn w(&self) -> f32 {
        self.r - self.l
    }
    fn h(&self) -> f32 {
        self.b - self.t
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.l, top: self.t, right: self.r, bottom: self.b }
    }
}

fn b(l: f32, t: f32, r: f32, bot: f32) -> BoxD {
    BoxD { l, t, r, b: bot }
}

#[derive(Debug, Clone)]
pub struct ZoneEditorLayout {
    pub pad_x: f32,
    pub divider_x: f32,
    pub back: BoxD,
    pub list_label: BoxD,
    pub rows: Vec<BoxD>,
    pub add_btn: BoxD,
    pub restore_btn: BoxD,
    pub name_label: BoxD,
    pub title_edit: BoxD,
    pub visible_toggle: BoxD,
    pub include_toggle: BoxD,
    pub rule_label: BoxD,
    pub presets: Vec<(usize, BoxD)>,
    pub desc: BoxD,
    pub ext_label: BoxD,
    pub ext_edit: BoxD,
    pub kw_label: BoxD,
    pub kw_edit: BoxD,
    pub sort_label: BoxD,
    pub sort_seg: BoxD,
    pub up_btn: BoxD,
    pub down_btn: BoxD,
    pub delete_btn: BoxD,
    pub cancel_btn: BoxD,
    pub save_btn: BoxD,
}

/// Pure responsive layout for the embedded zone manager. Coordinates are content-area DIPs.
pub fn editor_layout(draft: &DesktopZonesConfig, content_w: f32, content_h: f32) -> ZoneEditorLayout {
    let pad_x = if content_w < 460.0 { 12.0 } else { 20.0 };
    let right = (content_w - pad_x).max(300.0);
    let total_w = (right - pad_x).max(260.0);
    let left_w = (total_w * 0.40).clamp(124.0, 250.0);
    let left_r = pad_x + left_w;
    let divider_x = (left_r + 8.0).round();
    let rx = divider_x + 8.0;
    let rw = (right - rx).max(120.0);

    let footer_y = (content_h - 46.0).max(546.0);
    let rows: Vec<BoxD> = (0..draft.zones.len().min(MAX_DESKTOP_ZONES))
        .map(|i| {
            let top = 76.0 + i as f32 * 36.0;
            b(pad_x, top, left_r, top + 32.0)
        })
        .collect();
    let left_btn_y = (footer_y - 44.0).max(512.0);
    let left_btn_gap = 6.0;
    let left_half = ((left_w - left_btn_gap) * 0.5).max(48.0);

    let mid = rx + rw * 0.5;
    let chip_gap = if rw < 210.0 { 6.0 } else { 8.0 };
    let chip_col_w = ((rw - chip_gap) * 0.5).max(52.0);
    let mut presets = Vec::new();
    for i in 0..RULE_PRESETS_COUNT {
        let col = i % 2;
        let row = i / 2;
        let l = rx + col as f32 * (chip_col_w + chip_gap);
        let t = 164.0 + row as f32 * 27.0;
        presets.push((i, b(l, t, (l + chip_col_w).min(right), t + 22.0)));
    }
    let action_gap = 6.0;
    let action_w = ((rw - action_gap * 2.0) / 3.0).max(36.0);
    let action_y = 506.0;
    let btn_w = (rw * 0.42).clamp(64.0, 92.0);
    ZoneEditorLayout {
        pad_x,
        divider_x,
        back: b(pad_x, 12.0, pad_x + 76.0, 38.0),
        list_label: b(pad_x, 50.0, left_r, 70.0),
        rows,
        add_btn: b(pad_x, left_btn_y, pad_x + left_half, left_btn_y + 28.0),
        restore_btn: b(left_r - left_half, left_btn_y, left_r, left_btn_y + 28.0),
        name_label: b(rx, 48.0, right, 68.0),
        title_edit: b(rx, 70.0, right, 98.0),
        visible_toggle: b(rx, 106.0, mid - 4.0, 130.0),
        include_toggle: b(mid + 4.0, 106.0, right, 130.0),
        rule_label: b(rx, 140.0, right, 160.0),
        presets,
        desc: b(rx, 326.0, right, 356.0),
        ext_label: b(rx, 360.0, right, 376.0),
        ext_edit: b(rx, 376.0, right, 400.0),
        kw_label: b(rx, 404.0, right, 420.0),
        kw_edit: b(rx, 420.0, right, 444.0),
        sort_label: b(rx, 452.0, right, 470.0),
        sort_seg: b(rx, 474.0, right, 498.0),
        up_btn: b(rx, action_y, rx + action_w, action_y + 26.0),
        down_btn: b(
            rx + action_w + action_gap,
            action_y,
            rx + action_w * 2.0 + action_gap,
            action_y + 26.0,
        ),
        delete_btn: b(rx + action_w * 2.0 + action_gap * 2.0, action_y, right, action_y + 26.0),
        cancel_btn: b(right - btn_w * 2.0 - 8.0, footer_y, right - btn_w - 8.0, footer_y + 28.0),
        save_btn: b(right - btn_w, footer_y, right, footer_y + 28.0),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoneEditorClick {
    Back,
    Cancel,
    Save,
    AddZone,
    RestoreDefaults,
    SelectRow(usize),
    ToggleRowVisible(usize),
    ToggleVisible,
    ToggleIncludeDirs,
    SetPreset(usize),
    SetSort(usize),
    MoveUp,
    MoveDown,
    DeleteZone,
    None,
}

fn seg_index(r: BoxD, count: usize, x: f32, y: f32) -> Option<usize> {
    if !r.contains(x, y) || count == 0 {
        return None;
    }
    let idx = ((x - r.l) / (r.w() / count as f32)).floor() as usize;
    Some(idx.min(count - 1))
}

pub fn classify_click(
    layout: &ZoneEditorLayout,
    zones_len: usize,
    is_custom: bool,
    x: f32,
    y: f32,
) -> ZoneEditorClick {
    if layout.back.contains(x, y) {
        return ZoneEditorClick::Back;
    }
    if layout.cancel_btn.contains(x, y) {
        return ZoneEditorClick::Cancel;
    }
    if layout.save_btn.contains(x, y) {
        return ZoneEditorClick::Save;
    }
    if layout.add_btn.contains(x, y) {
        return ZoneEditorClick::AddZone;
    }
    if layout.restore_btn.contains(x, y) {
        return ZoneEditorClick::RestoreDefaults;
    }
    for (i, row) in layout.rows.iter().enumerate() {
        if i >= zones_len {
            break;
        }
        if row.contains(x, y) {
            let toggle_hit = b(row.r - 48.0, row.t, row.r, row.b);
            return if toggle_hit.contains(x, y) {
                ZoneEditorClick::ToggleRowVisible(i)
            } else {
                ZoneEditorClick::SelectRow(i)
            };
        }
    }
    if layout.visible_toggle.contains(x, y) {
        return ZoneEditorClick::ToggleVisible;
    }
    if is_custom && layout.include_toggle.contains(x, y) {
        return ZoneEditorClick::ToggleIncludeDirs;
    }
    for (i, rect) in &layout.presets {
        if rect.contains(x, y) {
            return ZoneEditorClick::SetPreset(*i);
        }
    }
    if let Some(i) = seg_index(layout.sort_seg, 3, x, y) {
        return ZoneEditorClick::SetSort(i);
    }
    if layout.up_btn.contains(x, y) {
        return ZoneEditorClick::MoveUp;
    }
    if layout.down_btn.contains(x, y) {
        return ZoneEditorClick::MoveDown;
    }
    if layout.delete_btn.contains(x, y) {
        return ZoneEditorClick::DeleteZone;
    }
    ZoneEditorClick::None
}

/// Splits extension input by comma / Chinese comma / semicolon / whitespace and lowercases it.
pub fn split_extension_list(text: &str) -> Vec<String> {
    text.split(|c: char| c == ',' || c == '，' || c == ';' || c == '；' || c.is_whitespace())
        .map(|s| s.trim().trim_start_matches('.').to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Splits keyword input by comma / Chinese comma / semicolon (spaces stay inside a keyword).
pub fn split_keyword_list(text: &str) -> Vec<String> {
    text.split(|c: char| c == ',' || c == '，' || c == ';' || c == '；')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn join_list(items: &[String]) -> String {
    items.join(", ")
}

/// Toggles one zone's desktop visibility while keeping at least one zone visible.
pub fn toggle_zone_visible(draft: &mut DesktopZonesConfig, idx: usize) -> bool {
    if idx >= draft.zones.len() {
        return false;
    }
    let currently = draft.zones[idx].visible;
    if currently && draft.zones.iter().filter(|z| z.visible).count() <= 1 {
        return false;
    }
    draft.zones[idx].visible = !currently;
    true
}

/// Applies a preset rule to `zone`; choosing "custom" converts the current rule (keeping its
/// extension list as editable starting point).
pub fn apply_preset(zone: &mut DesktopZoneConfig, preset_index: usize) {
    let presets = ZoneRule::presets();
    let Some(target) = presets.get(preset_index) else {
        return;
    };
    zone.rule = match target {
        ZoneRule::Custom { .. } => zone.rule.to_custom(),
        other => other.clone(),
    };
}

/// Swaps the selected zone with its neighbour and returns the new selected index.
pub fn move_zone(draft: &mut DesktopZonesConfig, idx: usize, delta: isize) -> usize {
    let len = draft.zones.len();
    if idx >= len {
        return idx;
    }
    let target = idx as isize + delta;
    if target < 0 || target >= len as isize {
        return idx;
    }
    let target = target as usize;
    draft.zones.swap(idx, target);
    target
}

struct ZoneD2d {
    _factory: ID2D1Factory,
    typo: TypographyContext,
    rt: ID2D1HwndRenderTarget,
    font_body: IDWriteTextFormat,
    font_bold: IDWriteTextFormat,
    font_small: IDWriteTextFormat,
    font_tiny: IDWriteTextFormat,
    font_seg: IDWriteTextFormat,
    font_wrap: IDWriteTextFormat,
}

struct ZoneEditorState {
    hwnd: HWND,
    parent: HWND,
    draft: DesktopZonesConfig,
    selected: usize,
    hover: ZoneEditorClick,
    tracking_mouse: bool,
    dark: bool,
    scale: f32,
    refreshing: bool,
    font: HFONT,
    field_brush: HBRUSH,
    d2d: Option<ZoneD2d>,
}

thread_local! {
    static EDITOR_HWND: RefCell<Option<HWND>> = const { RefCell::new(None) };
    static SAVE_SLOT: RefCell<Option<DesktopZonesConfig>> = const { RefCell::new(None) };
    static PARENT_SIDEBAR_W: RefCell<f32> = const { RefCell::new(166.0) };
}

pub fn is_open() -> bool {
    EDITOR_HWND.with(|s| {
        s.borrow()
            .map(|h| unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(h).as_bool() })
            .unwrap_or(false)
    })
}

pub fn take_save_request() -> Option<DesktopZonesConfig> {
    SAVE_SLOT.with(|s| s.borrow_mut().take())
}

pub fn open(settings_hwnd: HWND, draft: DesktopZonesConfig, dark: bool, sidebar_w: f32) {
    close(settings_hwnd);
    SAVE_SLOT.with(|s| *s.borrow_mut() = None);
    PARENT_SIDEBAR_W.with(|s| *s.borrow_mut() = sidebar_w);
    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else {
            return;
        };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(zone_editor_wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: ZONE_EDITOR_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let dpi = GetDpiForWindow(settings_hwnd).max(96);
        let scale = dpi as f32 / 96.0;
        let mut crc = RECT::default();
        let _ = GetClientRect(settings_hwnd, &mut crc);
        let child_x_px = (sidebar_w * scale).round() as i32;
        let child_w_px = ((crc.right - crc.left) - child_x_px).max(1);
        let child_h_px = (crc.bottom - crc.top).max(1);

        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            ZONE_EDITOR_CLASS,
            w!("布吉岛桌面分区与规则"),
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
            child_x_px,
            0,
            child_w_px,
            child_h_px,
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
        let field_brush = CreateSolidBrush(rgb_to_colorref(field_rgb(dark)));
        let mut draft_norm = draft;
        draft_norm.normalize();
        let st = Box::new(ZoneEditorState {
            hwnd,
            parent: settings_hwnd,
            draft: draft_norm,
            selected: 0,
            hover: ZoneEditorClick::None,
            tracking_mouse: false,
            dark,
            scale,
            refreshing: false,
            font,
            field_brush,
            d2d: init_zone_d2d(hwnd).ok(),
        });
        let ptr = Box::into_raw(st);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        EDITOR_HWND.with(|s| *s.borrow_mut() = Some(hwnd));

        create_edits(hwnd, font, dark);
        refresh_edits(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = InvalidateRect(hwnd, None, false);
        let _ = InvalidateRect(settings_hwnd, None, false);
        if let Ok(title) = GetDlgItem(hwnd, ID_TITLE) {
            let _ = SetFocus(title);
        }
    }
}

pub fn close(settings_hwnd: HWND) {
    let hwnd = EDITOR_HWND.with(|s| s.borrow_mut().take());
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = DestroyWindow(hwnd);
            let _ = InvalidateRect(settings_hwnd, None, false);
        }
    }
}

pub fn sync_bounds(settings_hwnd: HWND) {
    if let Some(hwnd) = EDITOR_HWND.with(|s| *s.borrow()) {
        unsafe {
            if windows::Win32::UI::WindowsAndMessaging::IsWindow(hwnd).as_bool() {
                let sidebar_w = PARENT_SIDEBAR_W.with(|s| *s.borrow());
                let scale = GetDpiForWindow(settings_hwnd).max(96) as f32 / 96.0;
                let mut crc = RECT::default();
                let _ = GetClientRect(settings_hwnd, &mut crc);
                let x = (sidebar_w * scale).round() as i32;
                let w = ((crc.right - crc.left) - x).max(1);
                let h = (crc.bottom - crc.top).max(1);
                let _ = MoveWindow(hwnd, x, 0, w, h, false);
            } else {
                EDITOR_HWND.with(|s| *s.borrow_mut() = None);
            }
        }
    }
}

fn state(hwnd: HWND) -> Option<&'static ZoneEditorState> {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const ZoneEditorState;
        if ptr.is_null() {
            None
        } else {
            Some(&*ptr)
        }
    }
}

fn state_mut(hwnd: HWND) -> Option<&'static mut ZoneEditorState> {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ZoneEditorState;
        if ptr.is_null() {
            None
        } else {
            Some(&mut *ptr)
        }
    }
}

fn content_size_dip(hwnd: HWND) -> (f32, f32) {
    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        (((rc.right - rc.left) as f32 / scale).max(1.0), ((rc.bottom - rc.top) as f32 / scale).max(1.0))
    }
}

fn field_rgb(dark: bool) -> [f32; 3] {
    if dark {
        [0.116, 0.124, 0.144]
    } else {
        [1.0, 1.0, 1.0]
    }
}

fn input_border(dark: bool) -> [f32; 4] {
    if dark {
        [1.0, 1.0, 1.0, 0.12]
    } else {
        [0.059, 0.090, 0.165, 0.15]
    }
}

fn rgb_to_colorref(rgb: [f32; 3]) -> COLORREF {
    let r = (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u32;
    COLORREF(r | (g << 8) | (b << 16))
}

fn solid(rgba: [f32; 4]) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: rgba[0], g: rgba[1], b: rgba[2], a: rgba[3] }
}

fn pt(x: f32, y: f32) -> D2D_POINT_2F {
    D2D_POINT_2F { x, y }
}

unsafe fn mk_brush(rt: &ID2D1HwndRenderTarget, rgba: [f32; 4]) -> Option<ID2D1SolidColorBrush> {
    let target: ID2D1RenderTarget = rt.clone().into();
    d2d_kit::cached_brush(&target, rgba)
}

unsafe fn fill_box(rt: &ID2D1HwndRenderTarget, r: BoxD, radius: f32, brush: &ID2D1SolidColorBrush) {
    rt.FillRoundedRectangle(
        &D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius },
        brush,
    );
}

unsafe fn draw_str(
    rt: &ID2D1HwndRenderTarget,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: D2D_RECT_F,
    brush: &ID2D1SolidColorBrush,
    align: i32,
) {
    match align {
        1 => {
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
        }
        2 => {
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        }
        _ => {
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        }
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    rt.DrawText(
        &wide,
        fmt,
        &rect,
        brush,
        windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
        DWRITE_MEASURING_MODE_NATURAL,
    );
}

unsafe fn draw_switch(rt: &ID2D1HwndRenderTarget, x: f32, y: f32, checked: bool, enabled: bool, pal: &ThemePalette) {
    let track = if !enabled {
        pal.row_selected
    } else if checked {
        pal.accent
    } else {
        pal.row_selected
    };
    if let Some(br) = mk_brush(rt, track) {
        fill_box(rt, b(x, y, x + 32.0, y + 17.0), 8.5, &br);
    }
    if let Some(b) = mk_brush(rt, [1.0, 1.0, 1.0, if enabled { 1.0 } else { 0.55 }]) {
        let kx = if checked { x + 22.5 } else { x + 8.5 };
        rt.FillEllipse(
            &windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE { point: pt(kx, y + 8.5), radiusX: 6.0, radiusY: 6.0 },
            &b,
        );
    }
}

unsafe fn draw_button(
    rt: &ID2D1HwndRenderTarget,
    d2d: &ZoneD2d,
    r: BoxD,
    label: &str,
    primary: bool,
    danger: bool,
    enabled: bool,
    hovered: bool,
    pal: &ThemePalette,
) {
    let bg = if primary && enabled {
        if hovered {
            [
                (pal.accent[0] + 0.07).min(1.0),
                (pal.accent[1] + 0.07).min(1.0),
                (pal.accent[2] + 0.07).min(1.0),
                1.0,
            ]
        } else {
            pal.accent
        }
    } else if danger && enabled && hovered {
        [
            pal.status_danger[0],
            pal.status_danger[1],
            pal.status_danger[2],
            0.16,
        ]
    } else if enabled && hovered {
        pal.btn_hover
    } else {
        pal.row_selected
    };
    if let Some(b) = mk_brush(rt, bg) {
        fill_box(rt, r, UiRadius::CONTROL, &b);
    }
    let text_col = if primary && enabled {
        [1.0, 1.0, 1.0, 1.0]
    } else if danger && enabled {
        pal.status_danger
    } else if enabled {
        pal.ink_primary
    } else {
        [pal.ink_muted[0], pal.ink_muted[1], pal.ink_muted[2], pal.ink_muted[3] * 0.7]
    };
    if let Some(b) = mk_brush(rt, text_col) {
        draw_str(rt, &d2d.font_seg, label, r.d2d(), &b, 2);
    }
}

unsafe fn draw_segmented(
    rt: &ID2D1HwndRenderTarget,
    d2d: &ZoneD2d,
    r: BoxD,
    labels: &[&str],
    selected: usize,
    hovered_idx: Option<usize>,
    pal: &ThemePalette,
) {
    if let Some(b) = mk_brush(rt, pal.row_selected) {
        fill_box(rt, r, UiRadius::CONTROL, &b);
    }
    let n = labels.len().max(1);
    let cw = r.w() / n as f32;
    for (i, label) in labels.iter().enumerate() {
        let cell = b(r.l + i as f32 * cw, r.t, r.l + (i + 1) as f32 * cw, r.b);
        let on = i == selected;
        if on {
            if let Some(br) = mk_brush(rt, pal.accent) {
                fill_box(
                    rt,
                    b(cell.l + 1.5, cell.t + 1.5, cell.r - 1.5, cell.b - 1.5),
                    UiRadius::CONTROL_INNER,
                    &br,
                );
            }
        } else if hovered_idx == Some(i) {
            if let Some(br) = mk_brush(rt, pal.row_hover) {
                fill_box(
                    rt,
                    b(cell.l + 1.5, cell.t + 1.5, cell.r - 1.5, cell.b - 1.5),
                    UiRadius::CONTROL_INNER,
                    &br,
                );
            }
        }
        if let Some(b) = mk_brush(rt, if on { [1.0, 1.0, 1.0, 1.0] } else { pal.ink_secondary }) {
            draw_str(rt, &d2d.font_small, label, cell.d2d(), &b, 2);
        }
    }
}

unsafe fn init_zone_d2d(hwnd: HWND) -> windows::core::Result<ZoneD2d> {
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
    let mk = |size: f32, weight: DWRITE_FONT_WEIGHT, wrap: bool| -> windows::core::Result<IDWriteTextFormat> {
        let f = typo.create_ui_format(weight, size)?;
        let _ = f.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP });
        let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        typo.apply_ellipsis_trimming(&f);
        Ok(f)
    };
    let font_body = mk(12.0, DWRITE_FONT_WEIGHT_NORMAL, false)?;
    let font_bold = mk(14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?;
    let font_small = mk(11.0, DWRITE_FONT_WEIGHT_NORMAL, false)?;
    let font_tiny = mk(9.5, DWRITE_FONT_WEIGHT_NORMAL, false)?;
    let font_seg = mk(11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?;
    let _ = font_seg.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
    let font_wrap = mk(10.5, DWRITE_FONT_WEIGHT_NORMAL, true)?;
    let _ = font_wrap.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
    Ok(ZoneD2d {
        _factory: factory,
        typo,
        rt,
        font_body,
        font_bold,
        font_small,
        font_tiny,
        font_seg,
        font_wrap,
    })
}

unsafe fn add_edit(parent: HWND, id: i32, limit: usize, font: HFONT, dark: bool) -> HWND {
    let wide: Vec<u16> = OsStr::new("").encode_wide().chain(Some(0)).collect();
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        w!("EDIT"),
        PCWSTR(wide.as_ptr()),
        WINDOW_STYLE(WS_CHILD.0 | WS_TABSTOP.0 | ES_AUTOHSCROLL as u32),
        0,
        0,
        10,
        10,
        parent,
        HMENU(id as isize as *mut core::ffi::c_void),
        GetModuleHandleW(None).unwrap_or_default(),
        None,
    )
    .unwrap_or_default();
    if !hwnd.is_invalid() {
        let _ = SendMessageW(hwnd, WM_SETFONT, WPARAM(font.0 as isize as usize), LPARAM(1));
        let _ = SendMessageW(hwnd, EM_SETLIMITTEXT, WPARAM(limit), LPARAM(0));
        let theme = if dark { w!("DarkMode_Explorer") } else { w!("Explorer") };
        let _ = SetWindowTheme(hwnd, theme, PCWSTR::null());
    }
    hwnd
}

unsafe fn create_edits(parent: HWND, font: HFONT, dark: bool) {
    add_edit(parent, ID_TITLE, 40, font, dark);
    add_edit(parent, ID_EXT, 400, font, dark);
    add_edit(parent, ID_KW, 400, font, dark);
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

unsafe fn position_edits(hwnd: HWND) {
    let Some(st) = state(hwnd) else {
        return;
    };
    let (cw, ch) = content_size_dip(hwnd);
    let l = editor_layout(&st.draft, cw, ch);
    let scale = st.scale;
    let place = |id: i32, r: BoxD, visible: bool| {
        if let Ok(ctl) = GetDlgItem(hwnd, id) {
            if visible {
                let _ = MoveWindow(
                    ctl,
                    ((r.l + 6.0) * scale).round() as i32,
                    ((r.t + 3.0) * scale).round() as i32,
                    (((r.w() - 12.0).max(8.0)) * scale).round() as i32,
                    (((r.h() - 6.0).max(10.0)) * scale).round() as i32,
                    true,
                );
                let _ = ShowWindow(ctl, SW_SHOW);
            } else {
                let _ = ShowWindow(ctl, SW_HIDE);
            }
        }
    };
    let is_custom = st
        .draft
        .zones
        .get(st.selected)
        .map(|z| matches!(z.rule, ZoneRule::Custom { .. }))
        .unwrap_or(false);
    place(ID_TITLE, l.title_edit, true);
    place(ID_EXT, l.ext_edit, is_custom);
    place(ID_KW, l.kw_edit, is_custom);
}

unsafe fn refresh_edits(hwnd: HWND) {
    let Some(st) = state_mut(hwnd) else {
        return;
    };
    let selected = st.selected;
    let Some(zone) = st.draft.zones.get(selected) else {
        return;
    };
    let title = zone.title.clone();
    let (ext_text, kw_text) = match &zone.rule {
        ZoneRule::Custom { extensions, name_contains, .. } => (join_list(extensions), join_list(name_contains)),
        _ => (String::new(), String::new()),
    };
    // Programmatic SetWindowText fires EN_CHANGE; suppress committing those intermediate
    // states so a freshly converted custom rule keeps its prefilled preset extensions.
    st.refreshing = true;
    set_text(hwnd, ID_TITLE, &title);
    set_text(hwnd, ID_EXT, &ext_text);
    set_text(hwnd, ID_KW, &kw_text);
    st.refreshing = false;
    position_edits(hwnd);
}

unsafe fn commit_inputs(hwnd: HWND) {
    let Some(st) = state_mut(hwnd) else {
        return;
    };
    let title = get_text(hwnd, ID_TITLE).trim().to_string();
    let ext_text = get_text(hwnd, ID_EXT);
    let kw_text = get_text(hwnd, ID_KW);
    let Some(zone) = st.draft.zones.get_mut(st.selected) else {
        return;
    };
    if !title.is_empty() {
        zone.title = title;
    }
    if let ZoneRule::Custom { extensions, name_contains, .. } = &mut zone.rule {
        *extensions = split_extension_list(&ext_text);
        *name_contains = split_keyword_list(&kw_text);
    }
}

unsafe fn paint_editor(st: &ZoneEditorState) {
    let Some(ref d2d) = st.d2d else {
        return;
    };
    let rt = &d2d.rt;
    let pal = if st.dark { ThemePalette::DARK } else { ThemePalette::LIGHT };
    let (cw, ch) = content_size_dip(st.hwnd);
    let l = editor_layout(&st.draft, cw, ch);
    let right = l.save_btn.r;
    let footer_y = l.save_btn.t;

    let rt_generic: windows::Win32::Graphics::Direct2D::ID2D1RenderTarget = rt.clone().into();
    d2d.typo.apply_render_target_tuning(&rt_generic, st.dark);
    rt.BeginDraw();
    rt.Clear(Some(&solid(pal.island_bg)));

    let (Some(b_ink1), Some(b_ink2), Some(b_ink3), Some(b_hair)) = (
        mk_brush(rt, pal.ink_primary),
        mk_brush(rt, pal.ink_secondary),
        mk_brush(rt, pal.ink_muted),
        mk_brush(rt, pal.hairline),
    ) else {
        let _ = rt.EndDraw(None, None);
        return;
    };

    // Header
    draw_button(
        rt,
        d2d,
        l.back,
        "← 返回",
        false,
        false,
        true,
        st.hover == ZoneEditorClick::Back,
        &pal,
    );
    draw_str(
        rt,
        &d2d.font_bold,
        "分区与规则",
        D2D_RECT_F {
            left: l.back.r + 14.0,
            top: 8.0,
            right,
            bottom: 38.0,
        },
        &b_ink1,
        0,
    );

    // Left list
    let visible_count = st.draft.zones.iter().filter(|z| z.visible).count();
    draw_str(
        rt,
        &d2d.font_small,
        &format!("分区 ({}/{})", visible_count, st.draft.zones.len()),
        l.list_label.d2d(),
        &b_ink3,
        0,
    );
    for (i, row) in l.rows.iter().enumerate() {
        let Some(zone) = st.draft.zones.get(i) else {
            continue;
        };
        let selected = i == st.selected;
        let hovered = matches!(
            st.hover,
            ZoneEditorClick::SelectRow(hi) | ZoneEditorClick::ToggleRowVisible(hi) if hi == i
        );
        if selected {
            if let Some(b) = mk_brush(rt, pal.accent_soft) {
                fill_box(rt, *row, UiRadius::ITEM, &b);
            }
            if let Some(b_acc) = mk_brush(rt, pal.accent) {
                fill_box(
                    rt,
                    b(row.l + 2.5, row.t + 7.0, row.l + 5.5, row.b - 7.0),
                    1.5,
                    &b_acc,
                );
            }
        } else if hovered {
            if let Some(b) = mk_brush(rt, pal.row_hover) {
                fill_box(rt, *row, UiRadius::ITEM, &b);
            }
        }
        let title_col = if zone.visible { pal.ink_primary } else { pal.ink_muted };
        if let Some(b) = mk_brush(rt, title_col) {
            let rect = D2D_RECT_F {
                left: row.l + 11.0,
                top: row.t + 1.0,
                right: (row.r - 44.0).max(row.l + 20.0),
                bottom: row.t + 18.0,
            };
            draw_str(rt, &d2d.font_body, &zone.title, rect, &b, 0);
        }
        let summary = zone.rule.summary();
        draw_str(
            rt,
            &d2d.font_tiny,
            &summary,
            D2D_RECT_F {
                left: row.l + 11.0,
                top: row.t + 16.0,
                right: (row.r - 44.0).max(row.l + 20.0),
                bottom: row.b,
            },
            &b_ink3,
            0,
        );
        draw_switch(rt, row.r - 38.0, row.t + 8.0, zone.visible, true, &pal);
    }
    let compact_left = l.add_btn.w() < 86.0;
    draw_button(
        rt,
        d2d,
        l.add_btn,
        if compact_left { "＋ 新增" } else { "＋ 新增分区" },
        false,
        false,
        st.draft.zones.len() < MAX_DESKTOP_ZONES,
        st.hover == ZoneEditorClick::AddZone,
        &pal,
    );
    draw_button(
        rt,
        d2d,
        l.restore_btn,
        if compact_left { "重置" } else { "恢复默认" },
        false,
        false,
        true,
        st.hover == ZoneEditorClick::RestoreDefaults,
        &pal,
    );

    // Responsive Divider
    rt.DrawLine(
        pt(l.divider_x, 46.0),
        pt(l.divider_x, footer_y - 10.0),
        &b_hair,
        1.0,
        None,
    );

    // Right editor
    if let Some(zone) = st.draft.zones.get(st.selected) {
        let is_custom = matches!(zone.rule, ZoneRule::Custom { .. });
        draw_str(rt, &d2d.font_small, "名称", l.name_label.d2d(), &b_ink3, 0);
        if let Some(b_bg) = mk_brush(rt, {
            let [r, g, bl] = field_rgb(st.dark);
            [r, g, bl, 1.0]
        }) {
            fill_box(rt, l.title_edit, UiRadius::CONTROL, &b_bg);
        }
        if let Some(b_bd) = mk_brush(rt, input_border(st.dark)) {
            rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: l.title_edit.d2d(),
                    radiusX: UiRadius::CONTROL,
                    radiusY: UiRadius::CONTROL,
                },
                &b_bd,
                1.0,
                None,
            );
        }
        // Toggles
        draw_str(
            rt,
            &d2d.font_small,
            "桌面显示",
            D2D_RECT_F {
                left: l.visible_toggle.l,
                top: l.visible_toggle.t,
                right: (l.visible_toggle.r - 36.0).max(l.visible_toggle.l),
                bottom: l.visible_toggle.b,
            },
            &b_ink1,
            0,
        );
        draw_switch(
            rt,
            l.visible_toggle.r - 32.0,
            l.visible_toggle.t + 4.0,
            zone.visible,
            true,
            &pal,
        );
        if let Some(b) = mk_brush(rt, if is_custom { pal.ink_primary } else { pal.ink_muted }) {
            draw_str(
                rt,
                &d2d.font_small,
                "含文件夹",
                D2D_RECT_F {
                    left: l.include_toggle.l,
                    top: l.include_toggle.t,
                    right: (l.include_toggle.r - 36.0).max(l.include_toggle.l),
                    bottom: l.include_toggle.b,
                },
                &b,
                0,
            );
        }
        let include_dirs = matches!(zone.rule, ZoneRule::Custom { include_dirs: true, .. });
        draw_switch(
            rt,
            l.include_toggle.r - 32.0,
            l.include_toggle.t + 4.0,
            include_dirs,
            is_custom,
            &pal,
        );

        draw_str(rt, &d2d.font_small, "归类规则", l.rule_label.d2d(), &b_ink3, 0);
        let presets = ZoneRule::presets();
        let active_kind = zone.rule.kind_id();
        for (idx, rect) in &l.presets {
            let Some(preset) = presets.get(*idx) else {
                continue;
            };
            let active = preset.kind_id() == active_kind;
            let hovered = !active && st.hover == ZoneEditorClick::SetPreset(*idx);
            let chip_bg = if active {
                pal.accent
            } else if hovered {
                pal.btn_hover
            } else {
                pal.row_selected
            };
            if let Some(b) = mk_brush(rt, chip_bg) {
                fill_box(rt, *rect, UiRadius::CONTROL, &b);
            }
            if let Some(b) = mk_brush(
                rt,
                if active {
                    [1.0, 1.0, 1.0, 1.0]
                } else {
                    pal.ink_primary
                },
            ) {
                draw_str(rt, &d2d.font_small, preset.label(), rect.d2d(), &b, 2);
            }
        }

        if let Some(b) = mk_brush(rt, pal.row_selected) {
            fill_box(rt, l.desc, UiRadius::ITEM, &b);
        }
        let desc_text = if is_custom {
            "扩展名与关键词共同生效，留空不限。".to_string()
        } else {
            format!("{} · 切至「自定义」可微调", zone.rule.description())
        };
        draw_str(
            rt,
            &d2d.font_wrap,
            &desc_text,
            D2D_RECT_F {
                left: l.desc.l + 8.0,
                top: l.desc.t + 5.0,
                right: l.desc.r - 8.0,
                bottom: l.desc.b - 3.0,
            },
            &b_ink2,
            0,
        );
        if is_custom {
            draw_str(rt, &d2d.font_small, "扩展名（逗号/空格分隔）", l.ext_label.d2d(), &b_ink2, 0);
            draw_str(rt, &d2d.font_small, "文件名关键词（逗号分隔）", l.kw_label.d2d(), &b_ink2, 0);
            for r in [l.ext_edit, l.kw_edit] {
                if let Some(b_bg) = mk_brush(rt, {
                    let [r_, g_, bl] = field_rgb(st.dark);
                    [r_, g_, bl, 1.0]
                }) {
                    fill_box(rt, r, UiRadius::CONTROL, &b_bg);
                }
                if let Some(b_bd) = mk_brush(rt, input_border(st.dark)) {
                    rt.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: r.d2d(),
                            radiusX: UiRadius::CONTROL,
                            radiusY: UiRadius::CONTROL,
                        },
                        &b_bd,
                        1.0,
                        None,
                    );
                }
            }
        }

        draw_str(rt, &d2d.font_small, "排序", l.sort_label.d2d(), &b_ink3, 0);
        let sort_idx = match zone.sort_order {
            ZoneSortOrder::Name => 0,
            ZoneSortOrder::ModifiedDesc => 1,
            ZoneSortOrder::SizeDesc => 2,
        };
        let hovered_sort = match st.hover {
            ZoneEditorClick::SetSort(i) => Some(i),
            _ => None,
        };
        draw_segmented(
            rt,
            d2d,
            l.sort_seg,
            &["名称", "时间", "大小"],
            sort_idx,
            hovered_sort,
            &pal,
        );

        let len = st.draft.zones.len();
        draw_button(
            rt,
            d2d,
            l.up_btn,
            "上移",
            false,
            false,
            st.selected > 0,
            st.hover == ZoneEditorClick::MoveUp,
            &pal,
        );
        draw_button(
            rt,
            d2d,
            l.down_btn,
            "下移",
            false,
            false,
            st.selected + 1 < len,
            st.hover == ZoneEditorClick::MoveDown,
            &pal,
        );
        draw_button(
            rt,
            d2d,
            l.delete_btn,
            "删除",
            false,
            true,
            len > 1,
            st.hover == ZoneEditorClick::DeleteZone,
            &pal,
        );
    }

    // Footer
    rt.DrawLine(
        pt(l.pad_x, footer_y - 10.0),
        pt(right, footer_y - 10.0),
        &b_hair,
        1.0,
        None,
    );
    draw_button(
        rt,
        d2d,
        l.cancel_btn,
        "取消",
        false,
        false,
        true,
        st.hover == ZoneEditorClick::Cancel,
        &pal,
    );
    draw_button(
        rt,
        d2d,
        l.save_btn,
        "保存",
        true,
        false,
        true,
        st.hover == ZoneEditorClick::Save,
        &pal,
    );
    let _ = b_ink3;
    let _ = rt.EndDraw(None, None);
}

unsafe fn apply_click(hwnd: HWND, click: ZoneEditorClick) {
    if matches!(click, ZoneEditorClick::None) {
        return;
    }
    commit_inputs(hwnd);
    let Some(st) = state_mut(hwnd) else {
        return;
    };
    match click {
        ZoneEditorClick::Back | ZoneEditorClick::Cancel => {
            let parent = st.parent;
            let _ = PostMessageW(parent, WM_ZONE_EDITOR_ACTION, WPARAM(0), LPARAM(0));
            return;
        }
        ZoneEditorClick::Save => {
            st.draft.normalize();
            SAVE_SLOT.with(|s| *s.borrow_mut() = Some(st.draft.clone()));
            let parent = st.parent;
            let _ = PostMessageW(parent, WM_ZONE_EDITOR_ACTION, WPARAM(1), LPARAM(0));
            return;
        }
        ZoneEditorClick::AddZone => {
            if let Some(id) = st.draft.add_custom_zone("自定义分区".into()) {
                if let Some(idx) = st.draft.zones.iter().position(|z| z.id == id) {
                    st.selected = idx;
                }
            }
        }
        ZoneEditorClick::RestoreDefaults => {
            st.draft.restore_default_zones();
            st.selected = 0;
        }
        ZoneEditorClick::SelectRow(i) => {
            if i < st.draft.zones.len() {
                st.selected = i;
            }
        }
        ZoneEditorClick::ToggleRowVisible(i) => {
            let _ = toggle_zone_visible(&mut st.draft, i);
        }
        ZoneEditorClick::ToggleVisible => {
            let idx = st.selected;
            let _ = toggle_zone_visible(&mut st.draft, idx);
        }
        ZoneEditorClick::ToggleIncludeDirs => {
            if let Some(zone) = st.draft.zones.get_mut(st.selected) {
                if let ZoneRule::Custom { include_dirs, .. } = &mut zone.rule {
                    *include_dirs = !*include_dirs;
                }
            }
        }
        ZoneEditorClick::SetPreset(i) => {
            if let Some(zone) = st.draft.zones.get_mut(st.selected) {
                apply_preset(zone, i);
            }
        }
        ZoneEditorClick::SetSort(i) => {
            if let Some(zone) = st.draft.zones.get_mut(st.selected) {
                zone.sort_order = match i {
                    0 => ZoneSortOrder::Name,
                    1 => ZoneSortOrder::ModifiedDesc,
                    _ => ZoneSortOrder::SizeDesc,
                };
            }
        }
        ZoneEditorClick::MoveUp => {
            st.selected = move_zone(&mut st.draft, st.selected, -1);
        }
        ZoneEditorClick::MoveDown => {
            st.selected = move_zone(&mut st.draft, st.selected, 1);
        }
        ZoneEditorClick::DeleteZone => {
            if st.draft.zones.len() > 1 {
                let id = st.draft.zones[st.selected].id.clone();
                st.draft.remove_zone(&id);
                st.draft.normalize();
                if st.selected >= st.draft.zones.len() {
                    st.selected = st.draft.zones.len() - 1;
                }
            }
        }
        ZoneEditorClick::None => {}
    }
    refresh_edits(hwnd);
    let _ = InvalidateRect(hwnd, None, false);
}

unsafe extern "system" fn zone_editor_wnd_proc(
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
            if let Some(st) = state(hwnd) {
                paint_editor(st);
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if state(hwnd)
                .map(|st| st.hover != ZoneEditorClick::None)
                .unwrap_or(false)
            {
                if let Ok(cur) = LoadCursorW(None, IDC_HAND) {
                    SetCursor(cur);
                    return LRESULT(1);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let (cw, ch) = content_size_dip(hwnd);
            if let Some(st) = state_mut(hwnd) {
                if !st.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                    st.tracking_mouse = true;
                }
                let x = (lparam.0 & 0xFFFF) as i16 as f32 / st.scale;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / st.scale;
                let is_custom = st
                    .draft
                    .zones
                    .get(st.selected)
                    .map(|z| matches!(z.rule, ZoneRule::Custom { .. }))
                    .unwrap_or(false);
                let layout = editor_layout(&st.draft, cw, ch);
                let next_hover = classify_click(&layout, st.draft.zones.len(), is_custom, x, y);
                if next_hover != st.hover {
                    st.hover = next_hover;
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if let Some(st) = state_mut(hwnd) {
                st.tracking_mouse = false;
                if st.hover != ZoneEditorClick::None {
                    st.hover = ZoneEditorClick::None;
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let w = (lparam.0 & 0xFFFF) as i32;
            let h = ((lparam.0 >> 16) & 0xFFFF) as i32;
            if w > 0 && h > 0 {
                if let Some(st) = state(hwnd) {
                    if let Some(ref d2d) = st.d2d {
                        let _ = d2d.rt.Resize(&D2D_SIZE_U { width: w as u32, height: h as u32 });
                    }
                }
                position_edits(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            if let Some(st) = state(hwnd) {
                let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
                let pal = if st.dark { ThemePalette::DARK } else { ThemePalette::LIGHT };
                let _ = SetBkColor(hdc, rgb_to_colorref(field_rgb(st.dark)));
                let _ = SetTextColor(
                    hdc,
                    rgb_to_colorref([pal.ink_primary[0], pal.ink_primary[1], pal.ink_primary[2]]),
                );
                return LRESULT(st.field_brush.0 as isize);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_COMMAND => {
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if code == EN_CHANGE {
                let suppressed = state(hwnd).map(|st| st.refreshing).unwrap_or(false);
                if !suppressed {
                    commit_inputs(hwnd);
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y, is_custom) = if let Some(st) = state(hwnd) {
                (
                    (lparam.0 & 0xFFFF) as i16 as f32 / st.scale,
                    ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / st.scale,
                    st.draft
                        .zones
                        .get(st.selected)
                        .map(|z| matches!(z.rule, ZoneRule::Custom { .. }))
                        .unwrap_or(false),
                )
            } else {
                return LRESULT(0);
            };
            commit_inputs(hwnd);
            let _ = SetFocus(hwnd);
            let (cw, ch) = content_size_dip(hwnd);
            let layout = state(hwnd)
                .map(|st| editor_layout(&st.draft, cw, ch))
                .unwrap_or_else(|| editor_layout(&DesktopZonesConfig::default(), cw, ch));
            let zones_len = state(hwnd).map(|st| st.draft.zones.len()).unwrap_or(0);
            let click = classify_click(&layout, zones_len, is_custom, x, y);
            apply_click(hwnd, click);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if (wparam.0 & 0xFFFF) as u32 == VK_ESCAPE.0 as u32 {
                apply_click(hwnd, ZoneEditorClick::Back);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_NCDESTROY => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ZoneEditorState;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if !ptr.is_null() {
                let st = Box::from_raw(ptr);
                if let Some(ref d2d) = st.d2d {
                    let target: ID2D1RenderTarget = d2d.rt.clone().into();
                    d2d_kit::release_render_target_brushes(&target);
                }
                let _ = DeleteObject(st.font);
                let _ = DeleteObject(st.field_brush);
                drop(st);
            }
            EDITOR_HWND.with(|s| {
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
    fn layout_fits_narrow_compact_and_wide_window_sizes() {
        let mut draft = DesktopZonesConfig::default();
        while draft.zones.len() < 12 {
            let _ = draft.add_custom_zone(format!("自定义 {}", draft.zones.len()));
        }
        for (cw, ch) in [
            (360.0f32, 600.0f32),
            (440.0, 600.0),
            (534.0, 620.0),
            (594.0, 640.0),
            (900.0, 700.0),
        ] {
            let l = editor_layout(&draft, cw, ch);
            assert_eq!(l.rows.len(), 12);
            assert_eq!(l.presets.len(), RULE_PRESETS_COUNT);
            let all: Vec<BoxD> = std::iter::once(l.back)
                .chain([
                    l.add_btn,
                    l.restore_btn,
                    l.title_edit,
                    l.visible_toggle,
                    l.include_toggle,
                    l.desc,
                    l.sort_seg,
                    l.up_btn,
                    l.down_btn,
                    l.delete_btn,
                    l.cancel_btn,
                    l.save_btn,
                ])
                .chain(l.rows.iter().copied())
                .chain(l.presets.iter().map(|(_, r)| *r))
                .collect();
            for r in all {
                assert!(r.l >= 0.0 && r.t >= 0.0, "negative rect {r:?} at {cw}x{ch}");
                assert!(r.r <= cw - l.pad_x + 0.5, "right overflow {r:?} at {cw}x{ch}");
                assert!(r.b <= ch + 0.5, "bottom overflow {r:?} at {cw}x{ch}");
            }
            assert!(l.rows[0].r < l.divider_x && l.divider_x < l.title_edit.l);
            assert!(l.save_btn.t > l.delete_btn.b, "footer below actions");
            assert!(l.delete_btn.b < l.save_btn.t - 8.0, "no action/footer overlap");
            for pair in l.presets.windows(2) {
                if pair[0].0 % 2 == 0 {
                    assert!(!pair[0].1.contains(pair[1].1.l + 1.0, pair[1].1.t + 1.0));
                }
            }
        }
    }

    #[test]
    fn click_routing_matches_rows_buttons_and_presets() {
        let draft = DesktopZonesConfig::default();
        let l = editor_layout(&draft, 594.0, 640.0);
        let row = l.rows[1];
        assert_eq!(classify_click(&l, 4, false, row.l + 30.0, row.t + 10.0), ZoneEditorClick::SelectRow(1));
        assert_eq!(
            classify_click(&l, 4, false, row.r - 20.0, row.t + 16.0),
            ZoneEditorClick::ToggleRowVisible(1)
        );
        assert_eq!(classify_click(&l, 4, false, l.add_btn.l + 10.0, l.add_btn.t + 10.0), ZoneEditorClick::AddZone);
        assert_eq!(classify_click(&l, 4, false, l.save_btn.l + 10.0, l.save_btn.t + 10.0), ZoneEditorClick::Save);
        assert_eq!(classify_click(&l, 4, false, l.back.l + 10.0, l.back.t + 10.0), ZoneEditorClick::Back);
        let (preset_idx, chip) = l.presets[2];
        assert_eq!(preset_idx, 2);
        assert_eq!(classify_click(&l, 4, false, chip.l + 10.0, chip.t + 10.0), ZoneEditorClick::SetPreset(2));
        let sort_mid = (l.sort_seg.l + l.sort_seg.r) * 0.5;
        assert_eq!(classify_click(&l, 4, false, sort_mid, l.sort_seg.t + 10.0), ZoneEditorClick::SetSort(1));
        let include_mid = (l.include_toggle.l + l.include_toggle.r) * 0.5;
        assert_eq!(
            classify_click(&l, 4, false, include_mid, l.include_toggle.t + 10.0),
            ZoneEditorClick::None,
            "include-dirs toggle is inactive for preset rules"
        );
        assert_eq!(
            classify_click(&l, 4, true, include_mid, l.include_toggle.t + 10.0),
            ZoneEditorClick::ToggleIncludeDirs
        );
    }

    #[test]
    fn visibility_toggle_never_hides_last_visible_zone() {
        let mut draft = DesktopZonesConfig::default();
        for z in &mut draft.zones {
            z.visible = false;
        }
        draft.zones[0].visible = true;
        assert!(!toggle_zone_visible(&mut draft, 0), "last visible zone cannot be hidden");
        assert!(toggle_zone_visible(&mut draft, 2));
        assert!(draft.zones[2].visible);
        assert!(toggle_zone_visible(&mut draft, 0));
        assert!(!draft.zones[0].visible);
    }

    #[test]
    fn presets_custom_conversion_and_move_helpers_work() {
        let mut draft = DesktopZonesConfig::default();
        // Docs -> Custom keeps docs extension list for editing.
        apply_preset(&mut draft.zones[1], 10);
        match &draft.zones[1].rule {
            ZoneRule::Custom { extensions, .. } => {
                assert!(extensions.contains(&"pdf".to_string()));
                assert!(extensions.contains(&"docx".to_string()));
            }
            other => panic!("expected custom, got {other:?}"),
        }
        // Switching from Custom to Images keeps editable path clean.
        apply_preset(&mut draft.zones[1], 2);
        assert_eq!(draft.zones[1].rule, ZoneRule::Images);

        let new_idx = move_zone(&mut draft, 1, -1);
        assert_eq!(new_idx, 0);
        assert_eq!(draft.zones[0].id, "docs");
        assert_eq!(move_zone(&mut draft, 0, -1), 0, "cannot move above first");
        assert_eq!(move_zone(&mut draft, 3, 1), 3, "cannot move past last");
    }

    #[test]
    fn list_inputs_are_split_and_normalised() {
        assert_eq!(
            split_extension_list(" .PSD, fig  svg;png，jpg "),
            vec!["psd", "fig", "svg", "png", "jpg"]
        );
        assert_eq!(split_keyword_list("Hero, 报告  final；Draft"), vec!["hero", "报告  final", "draft"]);
        assert_eq!(join_list(&["psd".into(), "fig".into()]), "psd, fig");
    }
}
