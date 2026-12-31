//! Cross-source actions from the clipboard search field. Do not hold APP across modal UI.
use super::*;

pub(super) fn can_search_files(rt: &AppRuntime) -> bool {
    rt.ui.active_view == IslandView::Clipboard
        && rt.engine.config().file_search.enabled
        && !rt.ui.search_query.trim().is_empty()
}

enum Action {
    Copy(String),
    Note(Option<String>),
    Reveal(PathBuf),
    Files,
    Info,
}

struct Row(String, &'static str, Action);

fn label(value: &str) -> String {
    let mut label = String::new();
    for c in value.trim().chars().take(46) {
        label.push(if c.is_control() { ' ' } else { c });
    }
    if label.is_empty() {
        "无标题".into()
    } else {
        label
    }
}

fn results(rt: &AppRuntime) -> Vec<Row> {
    let mut rows = Vec::new();
    let q = rt.ui.search_query.trim();
    if !q.is_empty() {
        for item in rt
            .ui
            .items
            .iter()
            .filter(|i| !is_sensitive_locked(rt, i))
            .take(3)
        {
            rows.push(Row(
                label(&item.preview),
                "复制",
                Action::Copy(item.id.clone()),
            ));
        }
        match rt.engine.list_notes(NoteFilter::All, q) {
            Ok(notes) => {
                for note in notes.into_iter().take(3) {
                    rows.push(Row(
                        label(&note.display_title()),
                        "便签",
                        Action::Note(Some(note.id)),
                    ));
                }
            }
            Err(_) => rows.push(Row("暂时无法读取便签".into(), "", Action::Info)),
        }
        if can_search_files(rt) && rt.unified_files_for.as_ref() == Some(&rt.ui.search_query) {
            for hit in rt.ui.file_search_hits.iter().take(3) {
                rows.push(Row(
                    label(&hit.name),
                    "定位",
                    Action::Reveal(hit.path.clone().into()),
                ));
            }
        }
        if can_search_files(rt) && rt.unified_files_for.is_none() {
            rows.push(Row("查看文件搜索进度".into(), "", Action::Files));
        } else if rows.is_empty() {
            rows.push(Row("暂无匹配结果".into(), "", Action::Info));
        }
    } else {
        rows.push(Row("输入关键词后点「全搜」".into(), "", Action::Info));
    }
    if rt.engine.config().file_search.enabled && !rows.iter().any(|r| matches!(r.2, Action::Files))
    {
        rows.push(Row("查看文件搜索".into(), "", Action::Files));
    }
    rows.push(Row("快速记录".into(), "Ctrl+Shift+N", Action::Note(None)));
    rows
}

pub(super) fn show() {
    let Some((hwnd, dark, anchor, rows)) = APP.with(|slot| {
        let guard = slot.try_borrow().ok()?;
        let rt = guard.as_ref()?;
        let r = rt.last_panel_screen_rect;
        let scale = rt.panel_scale;
        let (x, y) = if rt.ui.is_horizontal() {
            (314., 39.)
        } else {
            (
                12.,
                rt.ui.toolbar_top_y(
                    rt.engine.is_paused(),
                    rt.engine.runtime_state().fullscreen_detected,
                ) + 40.,
            )
        };
        let pt = POINT {
            x: r.left + (x * scale) as i32,
            y: r.top + (y * scale) as i32,
        };
        Some((rt.hwnd, rt.ui.dark_mode, pt, results(rt)))
    }) else {
        return;
    };
    let mut entries = Vec::new();
    let mut prev = None;
    for (i, Row(text, meta, action)) in rows.iter().enumerate() {
        let (group, icon) = match action {
            Action::Copy(_) => (0, KubaiIcon::Clipboard),
            Action::Note(Some(_)) => (1, KubaiIcon::FileText),
            Action::Reveal(_) | Action::Files => (2, KubaiIcon::Folder),
            _ => (3, KubaiIcon::FileText),
        };
        if prev.is_some_and(|n| n != group) {
            entries.push(MenuEntry::Separator);
        }
        prev = Some(group);
        entries.push(
            MenuEntry::action(i + 1, text)
                .with_icon(icon)
                .with_meta(meta)
                .with_enabled(!matches!(action, Action::Info)),
        );
    }
    let chosen = show_popup_menu(hwnd, Some(anchor), dark, false, &entries);
    let Some(Row(_, _, action)) = rows.get(chosen.wrapping_sub(1)) else {
        return;
    };
    match action {
        Action::Note(id) => edit_note(id.as_deref()),
        Action::Reveal(path) => run_file_search_open_deferred(path, true),
        Action::Files | Action::Copy(_) => APP.with(|slot| {
            let mut guard = slot.borrow_mut();
            let Some(rt) = guard.as_mut() else { return };
            if let Action::Copy(id) = action {
                if let Some(item) = rt
                    .ui
                    .items
                    .iter()
                    .find(|i| &i.id == id && !is_sensitive_locked(rt, i))
                    .cloned()
                {
                    copy_item(rt, item, false);
                }
            } else {
                set_preview_open(rt, false);
                rt.ui.clear_batch();
                rt.ui.active_view = IslandView::Files;
                restart_results(rt);
                render_and_present(rt);
            }
        }),
        Action::Info => {}
    }
}

pub(super) fn edit_note(id: Option<&str>) {
    let Some(owner) = APP.with(|slot| {
        let mut guard = slot.try_borrow_mut().ok()?;
        let rt = guard.as_mut()?;
        if rt.ui.visibility == IslandVisibility::Expanded {
            collapse_to_pill(rt);
        }
        Some(rt.hwnd)
    }) else {
        return;
    };
    open_notes_settings_from_anywhere();
    if let Some(id) = id {
        let snap = APP.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|rt| build_notes_snapshot(rt, NoteFilter::All, "", None))
        });
        if let Some(snap) = snap {
            notes_view::update_snapshot(snap);
            notes_view::select_and_edit_note(id);
        }
    } else {
        notes_view::request_new_note(owner);
    }
}

#[cfg(test)]
mod tests {
    use super::label;
    #[test]
    fn unified_labels_stay_single_line_and_unicode_safe() {
        assert_eq!(label(" 甲\n乙 "), "甲 乙");
        assert_eq!(label(&"📝".repeat(60)).chars().count(), 46);
        assert_eq!(label("\n"), "无标题");
    }
}
