//! 便签底座 (v0.6.0): notes live in SQLite (`notes` table) as the single source of truth.
//!
//! Desktop Sticky Note cards are *views* of a note: each card carries a `note_id`, and its
//! `body`/`title` fields are kept as a render cache (so older app versions can still roll back
//! and render the card). Every config update syncs changed sticky cards back into the table.
//!
//! Note title/body are stored as BLOBs passed through [`PrivacyService::encrypt_bytes`], so they
//! are AES-GCM encrypted at rest whenever `privacy.encrypt_db` is enabled. Search therefore
//! runs in memory over decrypted rows (note counts are small; capped at [`MAX_NOTES`]).

use crate::model::{CoreError, Result};
use crate::privacy::PrivacyService;
use crate::storage::SqliteStorage;
use crate::widgets::{DesktopWidgetsConfig, WIDGET_MAX_BODY_CHARS, WIDGET_MAX_TITLE_CHARS};
use rusqlite::{params, Connection, OptionalExtension};

/// Same limit as the sticky card body so a card cache never truncates its note.
pub const NOTE_MAX_BODY_CHARS: usize = WIDGET_MAX_BODY_CHARS;
pub const NOTE_MAX_TITLE_CHARS: usize = WIDGET_MAX_TITLE_CHARS;
/// Notes in the recycle bin are purged permanently after this many days.
pub const NOTE_TRASH_RETENTION_DAYS: i64 = 30;
/// Hard cap on stored notes (active + trash) to keep in-memory search cheap.
pub const MAX_NOTES: usize = 5_000;
const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub id: String,
    pub title: String,
    pub body: String,
    pub color: String,
    pub pinned: bool,
    /// Clipboard history item this note was created from (kept even if the item is pruned).
    pub source_clipboard_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    /// `Some(ts)` when the note sits in the recycle bin.
    pub deleted_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NoteFilter {
    #[default]
    All,
    /// Notes with at least one unchecked `- [ ] ` line.
    OpenTodos,
    Trash,
}

/// Aggregate counts used by the Notes page filter chips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NoteCounts {
    pub all: usize,
    pub open_todos: usize,
    pub trash: usize,
}

fn checklist_state(line: &str) -> Option<(bool, &str)> {
    let t = line.trim_start();
    if let Some(rest) = t.strip_prefix("- [ ] ") {
        Some((false, rest))
    } else if let Some(rest) = t.strip_prefix("- [x] ").or_else(|| t.strip_prefix("- [X] ")) {
        Some((true, rest))
    } else {
        None
    }
}

fn clip_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

impl Note {
    pub fn new(title: &str, body: &str, source_clipboard_id: Option<&str>, now_ms: i64) -> Self {
        let mut n = Self {
            id: uuid::Uuid::new_v4().to_string(),
            title: title.to_string(),
            body: body.to_string(),
            color: String::new(),
            pinned: false,
            source_clipboard_id: source_clipboard_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            created_at: now_ms,
            updated_at: now_ms,
            deleted_at: None,
        };
        n.normalize();
        n
    }

    pub fn normalize(&mut self) {
        self.title = clip_chars(self.title.trim(), NOTE_MAX_TITLE_CHARS);
        self.body = clip_chars(&self.body.replace("\r\n", "\n").replace('\r', "\n"), NOTE_MAX_BODY_CHARS);
    }

    /// Title shown in lists: explicit title (unless it is the generic default), else the first
    /// non-empty body line stripped of checklist markers.
    pub fn display_title(&self) -> String {
        let t = self.title.trim();
        if !t.is_empty() && t != "便签" {
            return t.to_string();
        }
        self.body
            .lines()
            .map(|l| checklist_state(l).map(|(_, rest)| rest).unwrap_or(l).trim())
            .find(|l| !l.is_empty())
            .map(|l| clip_chars(l, 40))
            .unwrap_or_else(|| if t.is_empty() { "无标题便签".to_string() } else { t.to_string() })
    }

    /// `(done, total)` checklist line counts.
    pub fn todo_counts(&self) -> (usize, usize) {
        let mut done = 0;
        let mut total = 0;
        for line in self.body.lines() {
            if let Some((checked, _)) = checklist_state(line) {
                total += 1;
                if checked {
                    done += 1;
                }
            }
        }
        (done, total)
    }

    pub fn has_open_todo(&self) -> bool {
        has_unfinished_todo(&self.body)
    }

    /// Single-line body preview (checklist markers rendered as ☐/☑).
    pub fn preview(&self, max_chars: usize) -> String {
        let mut out = String::new();
        for line in self.body.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let piece = match checklist_state(line) {
                Some((true, rest)) => format!("☑ {}", rest.trim()),
                Some((false, rest)) => format!("☐ {}", rest.trim()),
                None => line.to_string(),
            };
            if !out.is_empty() {
                out.push_str("  ");
            }
            out.push_str(&piece);
            if out.chars().count() >= max_chars {
                break;
            }
        }
        clip_chars(&out, max_chars)
    }

    /// Case-insensitive match of every whitespace-separated term against title + body.
    pub fn matches_query(&self, query: &str) -> bool {
        let q = query.trim();
        if q.is_empty() {
            return true;
        }
        let hay = format!("{}\n{}", self.title, self.body).to_lowercase();
        q.split_whitespace().all(|term| hay.contains(&term.to_lowercase()))
    }
}

pub fn has_unfinished_todo(body: &str) -> bool {
    body.lines().any(|l| matches!(checklist_state(l), Some((false, _))))
}

/// Converts multi-line text into unchecked todo lines (`- [ ] …`), one per non-empty line.
/// Existing checklist lines are kept as-is; common bullets / ordinal prefixes are stripped.
pub fn split_lines_to_todos(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for raw in text.replace("\r\n", "\n").replace('\r', "\n").lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if checklist_state(line).is_some() {
            out.push(line.to_string());
            continue;
        }
        if matches!(line, "- [ ]" | "- [x]" | "- [X]") {
            continue;
        }
        out.push(format!("- [ ] {}", strip_bullet(line)));
    }
    clip_chars(&out.join("\n"), NOTE_MAX_BODY_CHARS)
}

fn strip_bullet(line: &str) -> &str {
    for p in ["- ", "* ", "• ", "· ", "+ "] {
        if let Some(rest) = line.strip_prefix(p) {
            let rest = rest.trim_start();
            if !rest.is_empty() {
                return rest;
            }
        }
    }
    // "1. foo" / "1) foo" / "1、foo"
    let digits = line.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits <= 3 {
        let rest = &line[digits..];
        for sep in [". ", ") ", "、", "．"] {
            if let Some(r) = rest.strip_prefix(sep) {
                let r = r.trim_start();
                if !r.is_empty() {
                    return r;
                }
            }
        }
    }
    line
}

/// Appends `text` to `body` on a new line (respecting the body char limit).
pub fn append_text(body: &str, text: &str) -> String {
    let addition = text.replace("\r\n", "\n").replace('\r', "\n");
    let addition = addition.trim_matches('\n');
    if addition.is_empty() {
        return body.to_string();
    }
    let mut next = body.trim_end_matches('\n').to_string();
    if !next.is_empty() {
        next.push('\n');
    }
    next.push_str(addition);
    clip_chars(&next, NOTE_MAX_BODY_CHARS)
}

pub(crate) fn init_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS notes (
            id TEXT PRIMARY KEY,
            title BLOB NOT NULL,
            body BLOB NOT NULL,
            color TEXT NOT NULL DEFAULT '',
            pinned INTEGER NOT NULL DEFAULT 0,
            source_clipboard_id TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            deleted_at INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_notes_updated ON notes(updated_at DESC);
        CREATE INDEX IF NOT EXISTS idx_notes_deleted ON notes(deleted_at);
        ",
    )
    .map_err(se)
}

fn se(e: rusqlite::Error) -> CoreError {
    CoreError::Storage(e.to_string())
}

fn enc(privacy: &PrivacyService, s: &str) -> Result<Vec<u8>> {
    privacy.encrypt_bytes(s.as_bytes())
}

fn dec(privacy: &PrivacyService, raw: &[u8]) -> Result<String> {
    Ok(String::from_utf8_lossy(&privacy.decrypt_bytes(raw)?).into_owned())
}

type RawNoteRow = (String, Vec<u8>, Vec<u8>, String, i64, Option<String>, i64, i64, Option<i64>);

const NOTE_COLS: &str =
    "id, title, body, color, pinned, source_clipboard_id, created_at, updated_at, deleted_at";

fn read_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawNoteRow> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
    ))
}

fn decode_row(privacy: &PrivacyService, row: RawNoteRow) -> Result<Note> {
    let (id, title, body, color, pinned, source, created_at, updated_at, deleted_at) = row;
    Ok(Note {
        id,
        title: dec(privacy, &title)?,
        body: dec(privacy, &body)?,
        color,
        pinned: pinned != 0,
        source_clipboard_id: source,
        created_at,
        updated_at,
        deleted_at,
    })
}

impl SqliteStorage {
    pub fn insert_note(&self, note: &Note, privacy: &PrivacyService) -> Result<()> {
        let total: i64 = self
            .conn()
            .query_row("SELECT COUNT(*) FROM notes", [], |r| r.get(0))
            .map_err(se)?;
        if total as usize >= MAX_NOTES {
            return Err(CoreError::InvalidArgument(format!("便签数量已达上限 {MAX_NOTES}")));
        }
        self.conn()
            .execute(
                "INSERT INTO notes (id, title, body, color, pinned, source_clipboard_id,
                                    created_at, updated_at, deleted_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    note.id,
                    enc(privacy, &note.title)?,
                    enc(privacy, &note.body)?,
                    note.color,
                    note.pinned as i64,
                    note.source_clipboard_id,
                    note.created_at,
                    note.updated_at,
                    note.deleted_at
                ],
            )
            .map_err(se)?;
        Ok(())
    }

    pub fn get_note(&self, id: &str, privacy: &PrivacyService) -> Result<Option<Note>> {
        let row = self
            .conn()
            .query_row(
                &format!("SELECT {NOTE_COLS} FROM notes WHERE id = ?1"),
                params![id],
                read_row,
            )
            .optional()
            .map_err(se)?;
        row.map(|r| decode_row(privacy, r)).transpose()
    }

    /// Updates title/body (title `None` keeps the stored title). Returns `false` if missing.
    pub fn update_note_content(
        &self,
        id: &str,
        title: Option<&str>,
        body: &str,
        privacy: &PrivacyService,
        now_ms: i64,
    ) -> Result<bool> {
        let body = clip_chars(&body.replace("\r\n", "\n"), NOTE_MAX_BODY_CHARS);
        let n = match title {
            Some(t) => self.conn().execute(
                "UPDATE notes SET title = ?1, body = ?2, updated_at = ?3 WHERE id = ?4",
                params![
                    enc(privacy, &clip_chars(t.trim(), NOTE_MAX_TITLE_CHARS))?,
                    enc(privacy, &body)?,
                    now_ms,
                    id
                ],
            ),
            None => self.conn().execute(
                "UPDATE notes SET body = ?1, updated_at = ?2 WHERE id = ?3",
                params![enc(privacy, &body)?, now_ms, id],
            ),
        }
        .map_err(se)?;
        Ok(n > 0)
    }

    /// All notes in the active list (`trash = false`) or the recycle bin (`trash = true`),
    /// pinned first, most recently updated first.
    pub fn list_notes_raw(&self, trash: bool, privacy: &PrivacyService) -> Result<Vec<Note>> {
        let sql = format!(
            "SELECT {NOTE_COLS} FROM notes WHERE deleted_at IS {} NULL
             ORDER BY pinned DESC, updated_at DESC LIMIT {MAX_NOTES}",
            if trash { "NOT" } else { "" }
        );
        let mut stmt = self.conn().prepare(&sql).map_err(se)?;
        let rows = stmt.query_map([], read_row).map_err(se)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(decode_row(privacy, row.map_err(se)?)?);
        }
        Ok(out)
    }

    pub fn set_note_deleted(&self, id: &str, deleted_at: Option<i64>) -> Result<bool> {
        let n = self
            .conn()
            .execute("UPDATE notes SET deleted_at = ?1 WHERE id = ?2", params![deleted_at, id])
            .map_err(se)?;
        Ok(n > 0)
    }

    pub fn delete_note_forever(&self, id: &str) -> Result<bool> {
        let n = self
            .conn()
            .execute("DELETE FROM notes WHERE id = ?1", params![id])
            .map_err(se)?;
        Ok(n > 0)
    }

    pub fn empty_note_trash(&self) -> Result<usize> {
        self.conn()
            .execute("DELETE FROM notes WHERE deleted_at IS NOT NULL", [])
            .map_err(se)
    }

    /// Permanently removes notes that have been in the recycle bin for more than 30 days.
    pub fn purge_note_trash(&self, now_ms: i64) -> Result<usize> {
        let cutoff = now_ms - NOTE_TRASH_RETENTION_DAYS * DAY_MS;
        self.conn()
            .execute(
                "DELETE FROM notes WHERE deleted_at IS NOT NULL AND deleted_at < ?1",
                params![cutoff],
            )
            .map_err(se)
    }

    /// Most recently updated active note id.
    pub fn latest_note_id(&self) -> Result<Option<String>> {
        self.conn()
            .query_row(
                "SELECT id FROM notes WHERE deleted_at IS NULL ORDER BY updated_at DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(se)
    }

    /// Re-encrypts (or decrypts) note title/body when toggling `privacy.encrypt_db`.
    pub fn migrate_notes_encryption(
        &self,
        old_privacy: &PrivacyService,
        new_privacy: &PrivacyService,
    ) -> Result<usize> {
        let rows: Vec<(String, Vec<u8>, Vec<u8>)> = {
            let mut stmt = self.conn().prepare("SELECT id, title, body FROM notes").map_err(se)?;
            let mapped = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map_err(se)?;
            mapped.collect::<rusqlite::Result<Vec<_>>>().map_err(se)?
        };
        let mut n = 0;
        for (id, title, body) in rows {
            let t = new_privacy.encrypt_bytes(&old_privacy.decrypt_bytes(&title)?)?;
            let b = new_privacy.encrypt_bytes(&old_privacy.decrypt_bytes(&body)?)?;
            self.conn()
                .execute("UPDATE notes SET title = ?1, body = ?2 WHERE id = ?3", params![t, b, id])
                .map_err(se)?;
            n += 1;
        }
        Ok(n)
    }
}

/// Filters + searches notes in memory.
pub fn filter_notes(notes: Vec<Note>, filter: NoteFilter, query: &str) -> Vec<Note> {
    notes
        .into_iter()
        .filter(|n| filter != NoteFilter::OpenTodos || n.has_open_todo())
        .filter(|n| n.matches_query(query))
        .collect()
}

/// Formats a multi-line todo conversion preview block for confirmation dialogs.
/// Returns `(total_non_empty_lines, preview_text)`.
pub fn format_todo_confirm_preview(todos: &str, max_lines: usize) -> (usize, String) {
    let lines: Vec<&str> = todos.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let total = lines.len();
    let cap = max_lines.max(1);
    let mut out: Vec<String> = Vec::with_capacity(cap + 1);
    for line in lines.iter().take(cap) {
        if line.chars().count() > 48 {
            let short: String = line.chars().take(47).collect();
            out.push(format!("{short}…"));
        } else {
            out.push((*line).to_string());
        }
    }
    if total > cap {
        out.push(format!("… 另外还有 {} 条", total - cap));
    }
    (total, out.join("\n"))
}

/// Syncs Sticky Note desktop cards into the notes table.
///
/// * Cards without `note_id` (legacy cards / newly added cards) get a fresh note.
/// * Cards whose title/body changed vs `prev` (or vs the stored note when `prev` is `None`,
///   i.e. at startup) update their note; sibling cards linked to the same note follow.
/// * A card linked to a hard-deleted note recreates the note under the same id; a card linked
///   to a trashed note restores it (the card being present means the user still wants it).
///
/// Returns `true` when `widgets` was modified (note ids assigned / sibling caches refreshed).
pub fn sync_sticky_widgets(
    storage: &SqliteStorage,
    privacy: &PrivacyService,
    widgets: &mut DesktopWidgetsConfig,
    prev: Option<&DesktopWidgetsConfig>,
    now_ms: i64,
) -> Result<bool> {
    let mut changed = false;
    let mut updated: Vec<(String, String, String, String)> = Vec::new(); // (note_id, card_id, title, body)
    for w in widgets.widgets.iter_mut().filter(|w| w.kind.is_sticky_note()) {
        if w.note_id.trim().is_empty() {
            let note = Note::new(&w.title, &w.body, None, now_ms);
            storage.insert_note(&note, privacy)?;
            w.note_id = note.id;
            changed = true;
            continue;
        }
        if updated.iter().any(|(nid, ..)| nid == &w.note_id) {
            continue;
        }
        let norm_body = crate::widgets::DesktopWidgetConfig::normalize_body_newlines(&w.body);
        if let Some(p) = prev {
            let dirty = match p.widgets.iter().find(|x| x.id == w.id) {
                Some(pw) => pw.body != w.body || pw.title != w.title || pw.note_id != w.note_id,
                None => true,
            };
            if !dirty {
                continue;
            }
        }
        match storage.get_note(&w.note_id, privacy)? {
            None => {
                let mut note = Note::new(&w.title, &norm_body, None, now_ms);
                note.id = w.note_id.clone();
                storage.insert_note(&note, privacy)?;
            }
            Some(note) => {
                if note.deleted_at.is_some() {
                    storage.set_note_deleted(&note.id, None)?;
                }
                let title = clip_chars(w.title.trim(), NOTE_MAX_TITLE_CHARS);
                if note.body != norm_body || note.title != title {
                    storage.update_note_content(&note.id, Some(&title), &norm_body, privacy, now_ms)?;
                    updated.push((note.id, w.id.clone(), w.title.clone(), norm_body));
                }
            }
        }
    }
    for (note_id, card_id, title, body) in updated {
        for w in widgets.widgets.iter_mut() {
            if w.id != card_id && w.note_id == note_id && (w.body != body || w.title != title) {
                w.body = body.clone();
                w.title = title.clone();
                changed = true;
            }
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PrivacyConfig;
    use crate::storage::StorageLayout;
    use crate::widgets::{DesktopWidgetConfig, WidgetKind};
    use tempfile::tempdir;

    fn storage(dir: &std::path::Path) -> SqliteStorage {
        SqliteStorage::open(StorageLayout::new(dir.to_path_buf())).unwrap()
    }

    fn plain() -> PrivacyService {
        PrivacyService::new(PrivacyConfig::default())
    }

    #[test]
    fn split_lines_to_todos_strips_bullets_and_keeps_checklists() {
        let out = split_lines_to_todos("买牛奶\r\n\n- 回邮件\n2. 交周报\n- [x] 已完成\n• 订机票\n");
        assert_eq!(out, "- [ ] 买牛奶\n- [ ] 回邮件\n- [ ] 交周报\n- [x] 已完成\n- [ ] 订机票");
        assert_eq!(split_lines_to_todos("  \n "), "");
    }

    #[test]
    fn todo_counts_preview_and_titles() {
        let n = Note::new("", "- [ ] a\n- [x] b\n普通行", None, 1);
        assert_eq!(n.todo_counts(), (1, 2));
        assert!(n.has_open_todo());
        assert_eq!(n.display_title(), "a");
        assert_eq!(n.preview(40), "☐ a  ☑ b  普通行");
        let t = Note::new("会议纪要", "x", None, 1);
        assert_eq!(t.display_title(), "会议纪要");
        assert!(!Note::new("", "- [x] done", None, 1).has_open_todo());
    }

    #[test]
    fn append_and_query() {
        assert_eq!(append_text("a\n", "b\r\nc"), "a\nb\nc");
        assert_eq!(append_text("", "x"), "x");
        assert_eq!(append_text("a", "\n\n"), "a");
        let n = Note::new("Weekly", "Ship v0.6 便签", None, 1);
        assert!(n.matches_query("weekly 便签"));
        assert!(!n.matches_query("weekly nope"));
        assert!(n.matches_query("  "));
    }

    #[test]
    fn crud_trash_restore_and_purge() {
        let dir = tempdir().unwrap();
        let s = storage(dir.path());
        let p = plain();
        let a = Note::new("A", "- [ ] todo", Some("clip-1"), 1_000);
        let b = Note::new("B", "plain", None, 2_000);
        s.insert_note(&a, &p).unwrap();
        s.insert_note(&b, &p).unwrap();
        assert_eq!(s.latest_note_id().unwrap().as_deref(), Some(b.id.as_str()));
        let got = s.get_note(&a.id, &p).unwrap().unwrap();
        assert_eq!(got.source_clipboard_id.as_deref(), Some("clip-1"));

        assert!(s.update_note_content(&a.id, None, "- [x] todo", &p, 3_000).unwrap());
        assert_eq!(s.latest_note_id().unwrap().as_deref(), Some(a.id.as_str()));
        let active = s.list_notes_raw(false, &p).unwrap();
        assert_eq!(active.len(), 2);
        assert!(filter_notes(active, NoteFilter::OpenTodos, "").is_empty());

        let now = 10 * DAY_MS;
        s.set_note_deleted(&b.id, Some(now)).unwrap();
        assert_eq!(s.list_notes_raw(true, &p).unwrap().len(), 1);
        assert_eq!(s.purge_note_trash(now + 29 * DAY_MS).unwrap(), 0);
        s.set_note_deleted(&b.id, None).unwrap();
        assert_eq!(s.list_notes_raw(false, &p).unwrap().len(), 2);
        s.set_note_deleted(&b.id, Some(now)).unwrap();
        assert_eq!(s.purge_note_trash(now + 31 * DAY_MS).unwrap(), 1);
        assert!(s.get_note(&b.id, &p).unwrap().is_none());
        assert!(s.delete_note_forever(&a.id).unwrap());
    }

    #[test]
    fn notes_encrypted_at_rest_and_migratable() {
        use crate::privacy::PlainKeyProtector;
        let dir = tempdir().unwrap();
        let s = storage(dir.path());
        let mut cfg = PrivacyConfig::default();
        cfg.encrypt_db = true;
        let mut encp = PrivacyService::new(cfg);
        encp.init_encryption(&s.layout().key_path, &PlainKeyProtector).unwrap();
        let n = Note::new("机密", "银行卡尾号 1234", None, 1);
        s.insert_note(&n, &encp).unwrap();
        let raw: Vec<u8> = s
            .conn()
            .query_row("SELECT body FROM notes WHERE id = ?1", params![n.id], |r| r.get(0))
            .unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("1234"));
        assert_eq!(s.get_note(&n.id, &encp).unwrap().unwrap().body, "银行卡尾号 1234");
        // Decrypt back to plaintext.
        s.migrate_notes_encryption(&encp, &plain()).unwrap();
        assert_eq!(s.get_note(&n.id, &plain()).unwrap().unwrap().body, "银行卡尾号 1234");
    }

    #[test]
    fn sync_assigns_ids_updates_notes_and_siblings() {
        let dir = tempdir().unwrap();
        let s = storage(dir.path());
        let p = plain();
        let mut widgets = DesktopWidgetsConfig::default();
        let mut card = DesktopWidgetConfig::for_kind(WidgetKind::StickyNote, 0);
        card.body = "- [ ] 原始".into();
        widgets.widgets.push(card);
        widgets.widgets.push(DesktopWidgetConfig::for_kind(WidgetKind::Text, 1));

        // Migration: legacy card gets a note.
        assert!(sync_sticky_widgets(&s, &p, &mut widgets, None, 1).unwrap());
        let note_id = widgets.widgets[0].note_id.clone();
        assert!(!note_id.is_empty());
        assert!(widgets.widgets[1].note_id.is_empty());
        assert_eq!(s.get_note(&note_id, &p).unwrap().unwrap().body, "- [ ] 原始");
        // Idempotent.
        assert!(!sync_sticky_widgets(&s, &p, &mut widgets, None, 2).unwrap());
        assert_eq!(s.list_notes_raw(false, &p).unwrap().len(), 1);

        // Second card viewing the same note.
        let mut twin = DesktopWidgetConfig::for_kind(WidgetKind::StickyNote, 2);
        twin.note_id = note_id.clone();
        twin.title = widgets.widgets[0].title.clone();
        twin.body = widgets.widgets[0].body.clone();
        let prev = widgets.clone();
        widgets.widgets.push(twin);
        assert!(!sync_sticky_widgets(&s, &p, &mut widgets, Some(&prev), 3).unwrap());

        // Edit on the first card propagates to the note and the twin.
        let prev = widgets.clone();
        widgets.widgets[0].body = "- [x] 原始".into();
        assert!(sync_sticky_widgets(&s, &p, &mut widgets, Some(&prev), 4).unwrap());
        assert_eq!(s.get_note(&note_id, &p).unwrap().unwrap().body, "- [x] 原始");
        assert_eq!(widgets.widgets[2].body, "- [x] 原始");

        // Geometry-only change touches nothing.
        let prev = widgets.clone();
        widgets.widgets[0].x += 10;
        assert!(!sync_sticky_widgets(&s, &p, &mut widgets, Some(&prev), 5).unwrap());

        // Startup with a newer card cache (e.g. edited by an older app version) wins.
        widgets.widgets[0].body = "外部修改".into();
        sync_sticky_widgets(&s, &p, &mut widgets, None, 6).unwrap();
        assert_eq!(s.get_note(&note_id, &p).unwrap().unwrap().body, "外部修改");
        assert_eq!(widgets.widgets[2].body, "外部修改");

        // Trashed note with a live card is restored; hard-deleted note is recreated.
        s.set_note_deleted(&note_id, Some(7)).unwrap();
        sync_sticky_widgets(&s, &p, &mut widgets, None, 8).unwrap();
        assert!(s.get_note(&note_id, &p).unwrap().unwrap().deleted_at.is_none());
        s.delete_note_forever(&note_id).unwrap();
        sync_sticky_widgets(&s, &p, &mut widgets, None, 9).unwrap();
        assert_eq!(s.get_note(&note_id, &p).unwrap().unwrap().body, "外部修改");
    }

    #[test]
    fn format_todo_confirm_preview_truncates_lines_and_count() {
        let long = format!("- [ ] {}", "长".repeat(60));
        let todos = format!("- [ ] 一\n{long}\n- [ ] 三\n\n- [ ] 四\n");
        let (total, preview) = format_todo_confirm_preview(&todos, 2);
        assert_eq!(total, 4);
        let lines: Vec<&str> = preview.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "- [ ] 一");
        assert!(lines[1].ends_with('…'));
        assert_eq!(lines[1].chars().count(), 48);
        assert_eq!(lines[2], "… 另外还有 2 条");

        let (small_total, small_preview) = format_todo_confirm_preview("- [ ] a\n- [ ] b", 5);
        assert_eq!(small_total, 2);
        assert_eq!(small_preview, "- [ ] a\n- [ ] b");
    }
}
