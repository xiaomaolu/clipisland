//! Island-wide search. Only the visible results handle input. No APP borrow crosses a window change.
use super::*;
use clipisland_core::model::ListQuery;

pub(super) fn can_search_files(rt: &AppRuntime) -> bool {
    rt.ui.active_view == IslandView::Clipboard
        && rt.engine.config().file_search.enabled
        && !rt.ui.search_query.trim().is_empty()
}
const ROW: f32 = 48.;
const LABELS: [&str; 4] = ["全部", "剪贴板", "便签", "文件"];
#[derive(Clone, PartialEq, Eq, Debug)]
enum Action {
    Copy(String),
    Read(String),
    Reveal(PathBuf),
}
struct Row {
    title: String,
    subtitle: String,
    action: Action,
}
impl Row {
    fn group(&self) -> usize {
        match self.action {
            Action::Copy(_) => 1,
            Action::Read(_) => 2,
            Action::Reveal(_) => 3,
        }
    }
    fn verb(&self) -> &'static str {
        match self.action {
            Action::Copy(_) => "复制",
            Action::Read(_) => "打开",
            Action::Reveal(_) => "定位",
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    rows: Vec<Row>,
    tab: usize,
    selected: usize,
    pub(super) offset: usize,
    pending: bool,
    error: Option<&'static str>,
}
impl State {
    fn visible(&self) -> impl Iterator<Item = &Row> {
        self.rows
            .iter()
            .filter(|r| self.tab == 0 || r.group() == self.tab)
    }
    fn select(&mut self, index: usize, count: usize) {
        let n = self.visible().count();
        self.selected = index.min(n.saturating_sub(1));
        self.offset = self
            .offset
            .clamp((self.selected + 1).saturating_sub(count), self.selected)
            .min(n.saturating_sub(count));
    }
    fn set_tab(&mut self, tab: usize) {
        self.tab = tab;
        self.selected = 0;
        self.offset = 0;
    }
}
fn label(value: &str) -> String {
    let s: String = value
        .trim()
        .chars()
        .take(100)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if s.is_empty() {
        "无标题".into()
    } else {
        s
    }
}

pub(super) fn active(rt: &AppRuntime) -> bool {
    rt.search_page.is_some()
        && rt.ui.active_view == IslandView::Clipboard
        && rt.ui.visibility == IslandVisibility::Expanded
}
pub(super) fn show() {
    APP.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(rt) = guard.as_mut() else { return };
        if active(rt) {
            rt.search_page = None;
        } else {
            set_preview_open(rt, false);
            rt.ui.preview_pinned = false;
            rt.ui.clear_batch();
            rt.search_page = Some(State::default());
            refresh(rt);
        }
        rt.trigger.set_interaction_locks(
            rt.ui.preview_pinned,
            active(rt) || !rt.ui.search_query.is_empty(),
        );
        render_and_present(rt);
    });
}

// Never let Enter, mouse or Alt+number act on a previous query during debounce.
pub(super) fn schedule(rt: &mut AppRuntime) {
    if !active(rt) {
        rt.search_page = None;
        return;
    }
    let page = rt.search_page.as_mut().unwrap();
    *page = State {
        tab: page.tab,
        pending: true,
        ..Default::default()
    };
    if rt.ui.search_query.trim().is_empty()
        || unsafe { SetTimer(rt.hwnd, TIMER_LOCAL_SEARCH, 85, None) } == 0
    {
        refresh(rt);
    }
}

pub(super) fn refresh(rt: &mut AppRuntime) {
    unsafe {
        let _ = KillTimer(rt.hwnd, TIMER_LOCAL_SEARCH);
    }
    if !active(rt) {
        rt.search_page = None;
        return;
    }
    let mut page = State {
        tab: rt.search_page.as_ref().unwrap().tab,
        ..Default::default()
    };
    let q = rt.ui.search_query.trim();
    if !q.is_empty() {
        // History and favourites have separate quotas. Never inherit a category, day or favourites filter.
        let mut query = ListQuery {
            keyword: Some(q.into()),
            limit: 256,
            ..Default::default()
        };
        loop {
            match rt.engine.list(&query) {
                Ok(results) => {
                    if results.items.is_empty() {
                        break;
                    }
                    query.offset += results.items.len();
                    for item in results.items {
                        if !is_sensitive_locked(rt, &item) {
                            page.rows.push(Row {
                                title: label(&item.preview),
                                subtitle: item.source_app.unwrap_or_default(),
                                action: Action::Copy(item.id),
                            });
                        }
                    }
                    if query.offset >= results.total {
                        break;
                    }
                }
                Err(_) => {
                    page.error = Some("剪贴板读取失败");
                    break;
                }
            }
        }
        match rt.engine.list_notes(NoteFilter::All, q) {
            Ok(notes) => {
                for note in notes {
                    let title = label(&note.display_title());
                    let (done, total) = note.todo_counts();
                    let preview = note.preview(72);
                    let subtitle = if total > 0 {
                        format!("待办 {done}/{total}")
                    } else if preview == title {
                        String::new()
                    } else {
                        preview
                    };
                    page.rows.push(Row {
                        title,
                        subtitle,
                        action: Action::Read(note.id),
                    });
                }
            }
            Err(_) => page.error = Some("便签读取失败"),
        }
    }
    rt.search_page = Some(page);
    files_ready(rt);
}

pub(super) fn files_ready(rt: &mut AppRuntime) {
    if !active(rt)
        || !can_search_files(rt)
        || rt.unified_files_for.as_ref() != Some(&rt.ui.search_query)
    {
        return;
    }
    let count = capacity(rt);
    let page = rt.search_page.as_mut().unwrap();
    if page.pending {
        return;
    }
    let selected = page.visible().nth(page.selected).map(|r| r.action.clone());
    page.rows.retain(|r| r.group() != 3);
    for hit in &rt.ui.file_search_hits {
        let path = PathBuf::from(&hit.path);
        let subtitle = path
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        page.rows.push(Row {
            title: label(&hit.name),
            subtitle,
            action: Action::Reveal(path),
        });
    }
    if let Some(action) = selected {
        let idx = page.visible().position(|r| r.action == action).unwrap_or(0);
        page.select(idx, count);
    }
}
fn capacity(rt: &AppRuntime) -> usize {
    let top = rt.ui.list_top_y(
        rt.engine.is_paused(),
        rt.engine.runtime_state().fullscreen_detected,
    );
    (((rt.ui.expanded_size().1 - IslandUiModel::FOOTER_HEIGHT - top) / ROW) as usize).max(1)
}
pub(super) fn hit(rt: &AppRuntime, x: f32, y: f32) -> Option<HoverTarget> {
    if !active(rt) {
        return None;
    }
    let paused = rt.engine.is_paused();
    let fs = rt.engine.runtime_state().fullscreen_detected;
    let w = rt.ui.expanded_size().0;
    let top = rt.ui.list_top_y(paused, fs);
    if y < rt.ui.filter_top_y(paused, fs) {
        return None;
    }
    if x < 10. || x >= w - 10. {
        return Some(HoverTarget::None);
    }
    if y < top {
        let tab = ((x - 10.) / ((w - 20.) / 5.)) as usize;
        return Some(HoverTarget::UnifiedTab(tab.min(4)));
    }
    let i = ((y - top) / ROW) as usize;
    let page = rt.search_page.as_ref()?;
    Some(
        if i < capacity(rt) && page.visible().nth(page.offset + i).is_some() {
            HoverTarget::UnifiedRow(page.offset + i)
        } else {
            HoverTarget::None
        },
    )
}
pub(super) fn scroll(rt: &mut AppRuntime, step: isize) {
    let count = capacity(rt);
    if let Some(page) = rt.search_page.as_mut() {
        let max = page.visible().count().saturating_sub(count);
        page.offset = page.offset.saturating_add_signed(step).min(max);
        page.selected = page.selected.clamp(page.offset, page.offset + count - 1);
        render_and_present(rt);
    }
}

pub(super) fn click(rt: &mut AppRuntime, hit: HoverTarget) -> Option<PendingPopupMenu> {
    let count = capacity(rt);
    let page = rt.search_page.as_mut()?;
    match hit {
        HoverTarget::UnifiedTab(4) => return Some(PendingPopupMenu::QuickNote),
        HoverTarget::UnifiedTab(n) => page.set_tab(n),
        HoverTarget::UnifiedRow(i) => {
            let action = page.visible().nth(i).map(|r| r.action.clone())?;
            page.select(i, count);
            match action {
                Action::Copy(id) => {
                    if let Ok(item) = rt.engine.get_raw_item(&id) {
                        if !is_sensitive_locked(rt, &item) {
                            copy_with_policy(rt, item, false, false);
                            return None;
                        }
                    }
                    refresh(rt);
                }
                Action::Read(id) => return Some(PendingPopupMenu::ReadNote(id)),
                Action::Reveal(path) => {
                    return Some(PendingPopupMenu::FileSearchOpen { path, reveal: true })
                }
            }
        }
        _ => return None,
    }
    render_and_present(rt);
    None
}
pub(super) fn key(
    rt: &mut AppRuntime,
    vk: u16,
    ctrl: bool,
    shift: bool,
    pending: &mut Option<PendingPopupMenu>,
) -> bool {
    if !active(rt) {
        return false;
    }
    if ctrl && (vk == VK_F.0 || vk == VK_A.0 || vk == VK_V.0 || (shift && vk == VK_N.0)) {
        return false;
    }
    if !rt.ui.search_query.is_empty()
        && [VK_BACK, VK_DELETE, VK_LEFT, VK_RIGHT, VK_HOME, VK_END]
            .iter()
            .any(|k| k.0 == vk)
    {
        return false;
    }
    if vk == VK_RETURN.0 && rt.search_page.as_ref().is_some_and(|p| p.pending) {
        refresh(rt);
    }
    let count = capacity(rt);
    let page = rt.search_page.as_mut().unwrap();
    if vk == VK_ESCAPE.0 {
        if page.tab != 0 {
            page.set_tab(0);
        } else {
            *pending = Some(PendingPopupMenu::SearchAll);
        }
    } else if vk == VK_TAB.0 {
        page.set_tab((page.tab + if shift { 3 } else { 1 }) % 4);
    } else if vk == VK_RETURN.0 {
        let idx = page.selected;
        *pending = click(rt, HoverTarget::UnifiedRow(idx));
        return true;
    } else if vk == VK_UP.0 || vk == VK_DOWN.0 || (ctrl && (vk == VK_J.0 || vk == VK_K.0)) {
        let step = if vk == VK_UP.0 || vk == VK_K.0 { -1 } else { 1 };
        page.select(page.selected.saturating_add_signed(step), count);
    } else {
        return true;
    }
    render_and_present(rt);
    true
}

#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn draw(
    page: &State,
    ui: &IslandUiModel,
    rt: &ID2D1RenderTarget,
    d2d: &D2dResources,
    x: f32,
    bar: f32,
    top: f32,
    bottom: f32,
    w: f32,
    ink: &ID2D1SolidColorBrush,
    muted: &ID2D1SolidColorBrush,
    accent: &ID2D1SolidColorBrush,
    sel: &ID2D1SolidColorBrush,
    hover: &ID2D1SolidColorBrush,
) {
    let width = (w - 20.) / 5.;
    let rect = |left, top, right, bottom| D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    };
    let fill = |r, b: &ID2D1SolidColorBrush| {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: r,
                radiusX: UiRadius::CONTROL,
                radiusY: UiRadius::CONTROL,
            },
            b,
        )
    };
    let mut counts = [0; 4];
    for row in &page.rows {
        counts[row.group()] += 1;
    }
    counts[0] = page.rows.len();
    for i in 0..5 {
        let left = x + 10. + i as f32 * width;
        let r = rect(left + 1., bar + 4., left + width - 1., bar + 30.);
        if page.tab == i {
            fill(r, sel);
        } else if ui.hover == HoverTarget::UnifiedTab(i) {
            fill(r, hover);
        }
        let text = if i == 4 {
            "+ 记录".into()
        } else if counts[i] > 0 {
            format!("{} {}", LABELS[i], counts[i])
        } else {
            LABELS[i].into()
        };
        draw_text(
            rt,
            &d2d.font_small_center,
            &text,
            r,
            if i == 4 {
                accent
            } else if page.tab == i {
                ink
            } else {
                muted
            },
        );
    }
    let n = page.visible().count();
    if n == 0 {
        let text = if page.pending {
            "搜索中…"
        } else if ui.search_query.trim().is_empty() {
            "输入关键词，搜索剪贴板、便签和文件"
        } else {
            "暂无匹配结果"
        };
        draw_text(
            rt,
            &d2d.font_small_center,
            text,
            rect(x, top, x + w, bottom),
            muted,
        );
        return;
    }
    let count = (((bottom - top) / ROW) as usize).max(1);
    for (idx, row) in page.visible().enumerate().skip(page.offset).take(count) {
        let y = top + (idx - page.offset) as f32 * ROW;
        let r = rect(x + 10., y + 1., x + w - 10., y + ROW - 1.);
        if idx == page.selected {
            fill(r, sel);
        } else if ui.hover == HoverTarget::UnifiedRow(idx) {
            fill(r, hover);
        }
        draw_text(
            rt,
            &d2d.font_medium,
            &row.title,
            rect(x + 20., y + 5., x + w - 74., y + 25.),
            ink,
        );
        draw_text(
            rt,
            &d2d.font_small,
            LABELS[row.group()],
            rect(x + 20., y + 25., x + 65., y + 44.),
            muted,
        );
        draw_text(
            rt,
            &d2d.font_small,
            &row.subtitle,
            rect(x + 68., y + 25., x + w - 74., y + 44.),
            muted,
        );
        draw_text(
            rt,
            &d2d.font_small_center,
            row.verb(),
            rect(x + w - 72., y, x + w - 12., y + ROW),
            accent,
        );
    }
    if n > count {
        let h = (bottom - top) * count as f32 / n as f32;
        let y = top + (bottom - top - h.max(12.)) * page.offset as f32 / (n - count) as f32;
        fill(rect(x + w - 7., y, x + w - 4., y + h.max(12.)), muted);
    }
}

pub(super) fn footer(
    page: &State,
    ui: &IslandUiModel,
    enabled: bool,
    ready: bool,
) -> (String, String) {
    let status = if let Some(msg) = page.error {
        msg
    } else if !enabled {
        "文件搜索未开启"
    } else if ui.search_query.trim().is_empty() {
        ""
    } else if !ui.file_search_status.running {
        "索引未运行"
    } else if !ready {
        "文件搜索中…"
    } else {
        ""
    };
    ("Tab 切换 · Enter 执行 · Esc 返回".into(), status.into())
}

pub(super) fn open_note(id: &str, edit: bool) {
    let exists = APP.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(rt) = guard.as_mut() else {
            return false;
        };
        if !matches!(rt.engine.get_note(id),Ok(Some(n)) if n.deleted_at.is_none()) {
            refresh(rt);
            render_and_present(rt);
            return false;
        }
        if rt.ui.visibility == IslandVisibility::Expanded {
            if let Some(page) = rt.search_page.as_ref() {
                rt.resume_search = Some((
                    rt.ui.search_query.clone(),
                    page.tab,
                    page.selected,
                    page.offset,
                ));
            }
            collapse_to_pill(rt);
        }
        true
    });
    if !exists {
        return;
    }
    open_notes_settings_from_anywhere();
    let snap = APP.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|rt| build_notes_snapshot(rt, NoteFilter::All, "", None))
    });
    if let Some(snap) = snap {
        notes_view::update_snapshot(snap);
        notes_view::select_note(id, edit);
    }
}

pub(super) fn resume(rt: &mut AppRuntime) -> bool {
    if rt.ui.active_view != IslandView::Clipboard {
        return false;
    }
    let Some((query, tab, idx, offset)) = rt.resume_search.take() else {
        return false;
    };
    rt.ui.search_clear();
    rt.ui.search_insert_str(&query);
    rt.search_page = Some(State {
        tab,
        ..Default::default()
    });
    restart_results(rt);
    refresh(rt);
    let count = capacity(rt);
    if let Some(page) = rt.search_page.as_mut() {
        page.offset = offset;
        page.select(idx, count);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn labels_are_single_line_unicode() {
        assert_eq!(label(" 甲\n乙 "), "甲 乙");
        assert_eq!(label(&"📝".repeat(120)).chars().count(), 100);
    }
    #[test]
    fn tabs_limit_both_keyboard_and_mouse_actions() {
        let mut page = State::default();
        for action in [
            Action::Copy("1".into()),
            Action::Read("2".into()),
            Action::Reveal("3".into()),
        ] {
            page.rows.push(Row {
                title: String::new(),
                subtitle: String::new(),
                action,
            });
        }
        page.select(2, 2);
        assert_eq!(page.offset, 1);
        page.set_tab(2);
        page.select(40, 2);
        assert_eq!((page.offset, page.selected), (0, 0));
        assert_eq!(
            page.visible().next().unwrap().action,
            Action::Read("2".into())
        );
        page.rows.clear();
        page.select(5, 1);
        assert_eq!(page.selected, 0);
    }
}
