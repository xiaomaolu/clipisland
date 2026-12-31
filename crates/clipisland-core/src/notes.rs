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
use crate::widgets::{DesktopWidgetConfig, DesktopWidgetsConfig, WIDGET_MAX_BODY_CHARS, WIDGET_MAX_TITLE_CHARS};
use rusqlite::{params, Connection, OptionalExtension};

/// Same limit as the sticky card body so a card cache never truncates its note.
pub const NOTE_MAX_BODY_CHARS: usize = WIDGET_MAX_BODY_CHARS;
pub const NOTE_MAX_TITLE_CHARS: usize = WIDGET_MAX_TITLE_CHARS;
/// Notes in the recycle bin are purged permanently after this many days.
pub const NOTE_TRASH_RETENTION_DAYS: i64 = 30;
/// Hard cap on stored notes (active + trash) to keep in-memory search cheap.
pub const MAX_NOTES: usize = 5_000;
/// Maximum historical snapshots kept per note.
pub const NOTE_MAX_VERSIONS: usize = 10;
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

/// Historical snapshot of a note saved automatically before edits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteVersion {
    pub id: String,
    pub note_id: String,
    pub title: String,
    pub body: String,
    pub saved_at: i64,
}

impl NoteVersion {
    pub fn preview(&self, max_chars: usize) -> String {
        preview_body(&self.body, max_chars)
    }

    pub fn char_count(&self) -> usize {
        self.body.chars().filter(|c| !c.is_control()).count()
    }
}

/// Single open checklist item surfaced in the cross-note Todo Aggregate view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoAggregateItem {
    pub note_id: String,
    pub note_title: String,
    pub line_idx: usize,
    pub text: String,
    pub high_priority: bool,
    pub note_updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NoteFilter {
    #[default]
    All,
    /// Cross-note unfinished todo aggregate view (also matches notes with open todos in `filter_notes`).
    OpenTodos,
    Trash,
}

/// Aggregate counts used by the Notes page filter chips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NoteCounts {
    pub all: usize,
    pub open_todos: usize,
    pub open_todo_items: usize,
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

/// Parses an optional high-priority marker (`!` or `！`) at the start of a checklist item's text.
/// Returns `(is_high_priority, display_text)`.
pub fn parse_todo_priority(rest: &str) -> (bool, &str) {
    let trimmed = rest.trim_start();
    if let Some(after) = trimmed.strip_prefix('!').or_else(|| trimmed.strip_prefix('！')) {
        let clean = after.trim_start();
        if !clean.is_empty() {
            return (true, clean);
        }
    }
    (false, trimmed)
}

/// Toggles `- [ ] ` <-> `- [x] ` on `line_idx`, preserving indentation and `!` priority marker.
pub fn toggle_todo_checked_line(body: &str, line_idx: usize) -> Option<String> {
    let norm = body.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = norm.lines().map(String::from).collect();
    let line = lines.get_mut(line_idx)?;
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];
    if let Some(rest) = trimmed.strip_prefix("- [ ] ") {
        *line = format!("{indent}- [x] {rest}");
    } else if let Some(rest) = trimmed
        .strip_prefix("- [x] ")
        .or_else(|| trimmed.strip_prefix("- [X] "))
    {
        *line = format!("{indent}- [ ] {rest}");
    } else {
        return None;
    }
    Some(lines.join("\n"))
}

/// Toggles the high-priority `! ` marker on a checklist line at `line_idx`.
pub fn toggle_todo_priority_line(body: &str, line_idx: usize) -> Option<String> {
    let norm = body.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = norm.lines().map(String::from).collect();
    let line = lines.get_mut(line_idx)?;
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];
    let (prefix, rest) = if let Some(r) = trimmed.strip_prefix("- [ ] ") {
        ("- [ ] ", r)
    } else if let Some(r) = trimmed
        .strip_prefix("- [x] ")
        .or_else(|| trimmed.strip_prefix("- [X] "))
    {
        ("- [x] ", r)
    } else {
        return None;
    };
    let (is_high, clean) = parse_todo_priority(rest);
    if is_high {
        *line = format!("{indent}{prefix}{clean}");
    } else if !clean.is_empty() {
        *line = format!("{indent}{prefix}! {clean}");
    } else {
        return None;
    }
    Some(lines.join("\n"))
}

fn strip_markdown_line_for_preview(line: &str) -> Option<String> {
    if line.starts_with("```") {
        return None;
    }
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.len() >= 3
        && matches!(compact.as_bytes()[0], b'-' | b'*' | b'_')
        && compact.bytes().all(|b| b == compact.as_bytes()[0])
    {
        return None;
    }
    let mut s = line;
    for prefix in ["### ", "## ", "# ", "> ", "- ", "* "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim_start();
            break;
        }
    }
    let flat = crate::markdown::flatten_inline_utf16(&crate::markdown::parse_inline(s)).text;
    let trimmed = flat.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn preview_body(body: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let piece = match checklist_state(line) {
            Some((true, rest)) => {
                let (_, clean) = parse_todo_priority(rest);
                let flat =
                    crate::markdown::flatten_inline_utf16(&crate::markdown::parse_inline(clean))
                        .text;
                format!("☑ {}", flat.trim())
            }
            Some((false, rest)) => {
                let (high, clean) = parse_todo_priority(rest);
                let flat =
                    crate::markdown::flatten_inline_utf16(&crate::markdown::parse_inline(clean))
                        .text;
                if high {
                    format!("☐ ! {}", flat.trim())
                } else {
                    format!("☐ {}", flat.trim())
                }
            }
            None => match strip_markdown_line_for_preview(line) {
                Some(clean) => clean,
                None => continue,
            },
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

fn clip_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

impl Note {
    /// Place an existing note without changing its position, size or theme on a repeat pin.
    pub fn show_on_desktop(&self, cards: &mut DesktopWidgetsConfig, dark: bool) -> Result<()> {
        use crate::widgets::{WidgetKind, MAX_DESKTOP_WIDGETS};
        if self.deleted_at.is_some() || self.id.is_empty() {
            return Err(CoreError::InvalidArgument("便签已移除".into()));
        }
        let card = if let Some(existing) = cards.widgets.iter_mut()
            .find(|w| w.kind.is_sticky_note() && w.note_id == self.id)
        {
            existing
        } else {
            let idx = cards.widgets.len();
            if idx >= MAX_DESKTOP_WIDGETS {
                return Err(CoreError::InvalidArgument(format!("桌面卡已达上限 ({MAX_DESKTOP_WIDGETS})")));
            }
            cards.widgets.push(DesktopWidgetConfig::for_kind_with_theme(WidgetKind::StickyNote, idx, dark));
            &mut cards.widgets[idx]
        };
        card.note_id.clone_from(&self.id);
        card.title.clone_from(&self.title);
        card.body.clone_from(&self.body);
        card.visible = true;
        cards.enabled = true;
        Ok(())
    }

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

    /// Title shown in lists: explicit title (unless it is the generic default), else a leading
    /// Markdown `# Heading`, else the first non-empty body line stripped of checklist/heading markers.
    pub fn display_title(&self) -> String {
        if let Some(h1) = crate::markdown::extract_h1_title(&self.body) {
            let t = self.title.trim();
            if t.is_empty() || t == "便签" {
                return h1;
            }
        }
        let t = self.title.trim();
        if !t.is_empty() && t != "便签" {
            return t.to_string();
        }
        self.body
            .lines()
            .map(|l| {
                let s = checklist_state(l)
                    .map(|(_, rest)| parse_todo_priority(rest).1)
                    .unwrap_or(l)
                    .trim();
                s.trim_start_matches('#').trim()
            })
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

    /// Number of unfinished high-priority (`!`) checklist items in this note.
    pub fn high_priority_open_todos(&self) -> usize {
        self.body
            .lines()
            .filter(|l| matches!(checklist_state(l), Some((false, rest)) if parse_todo_priority(rest).0))
            .count()
    }

    pub fn has_open_todo(&self) -> bool {
        has_unfinished_todo(&self.body)
    }

    /// Single-line body preview (checklist markers rendered as ☐/☑).
    pub fn preview(&self, max_chars: usize) -> String {
        preview_body(&self.body, max_chars)
    }

    /// Secondary line for compact pickers that already show the title.
    pub fn list_subtitle(&self, title: &str, max_chars: usize) -> String {
        let (done, total) = self.todo_counts();
        if total > 0 {
            return format!("待办 {done}/{total}");
        }
        let preview = self.preview(max_chars + title.chars().count() + 2);
        let rest = preview.strip_prefix(title)
            .filter(|s| s.is_empty() || s.starts_with("  "))
            .unwrap_or(&preview);
        clip_chars(rest.trim(), max_chars)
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

/// Collects all unfinished checklist items across active notes, sorted with high-priority (`!`)
/// items first, then by note `updated_at` descending and line index ascending.
pub fn collect_open_todos(notes: &[Note], query: &str) -> Vec<TodoAggregateItem> {
    let q = query.trim().to_lowercase();
    let terms: Vec<&str> = q.split_whitespace().collect();
    let mut out = Vec::new();
    for note in notes.iter().filter(|n| n.deleted_at.is_none()) {
        let note_title = note.display_title();
        for (line_idx, line) in note.body.lines().enumerate() {
            let Some((false, rest)) = checklist_state(line) else {
                continue;
            };
            let (high_priority, clean) = parse_todo_priority(rest);
            if clean.is_empty() {
                continue;
            }
            if !terms.is_empty() {
                let hay = format!("{clean}\n{note_title}").to_lowercase();
                if !terms.iter().all(|t| hay.contains(t)) {
                    continue;
                }
            }
            out.push(TodoAggregateItem {
                note_id: note.id.clone(),
                note_title: note_title.clone(),
                line_idx,
                text: clean.to_string(),
                high_priority,
                note_updated_at: note.updated_at,
            });
        }
    }
    out.sort_by(|a, b| {
        b.high_priority
            .cmp(&a.high_priority)
            .then_with(|| b.note_updated_at.cmp(&a.note_updated_at))
            .then_with(|| a.line_idx.cmp(&b.line_idx))
    });
    out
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
    // The write boundary rejects oversize notes. Never drop the tail of a todo list.
    out.join("\n")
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

/// Preserve the complete append so callers can reject oversized writes atomically.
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
    next
}

pub(crate) fn checked_note_body(body: &str) -> Result<String> {
    let normalized = DesktopWidgetConfig::normalize_body_newlines(body);
    if normalized.chars().nth(NOTE_MAX_BODY_CHARS).is_some() {
        return Err(CoreError::InvalidArgument(format!("便签正文不能超过 {NOTE_MAX_BODY_CHARS} 字")));
    }
    Ok(normalized)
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

        CREATE TABLE IF NOT EXISTS note_versions (
            id TEXT PRIMARY KEY,
            note_id TEXT NOT NULL,
            title BLOB NOT NULL,
            body BLOB NOT NULL,
            saved_at INTEGER NOT NULL,
            FOREIGN KEY (note_id) REFERENCES notes(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_note_versions_note_time
            ON note_versions(note_id, saved_at DESC);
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

/// Formats a note as a clean UTF-8 Markdown document.
pub fn format_note_markdown(note: &Note) -> String {
    let title = note.display_title();
    let body = note.body.trim_end();
    if body.is_empty() {
        format!("# {title}\n")
    } else {
        format!("# {title}\n\n{body}\n")
    }
}

/// Produces a filesystem-safe stem for exported `.md` filenames.
pub fn sanitize_export_stem(title: &str) -> String {
    let cleaned: String = title
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .take(40)
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '.' || c == ' ' || c == '_');
    if trimmed.is_empty() {
        "note".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Builds a standard PKZIP archive (Deflate + UTF-8 filenames) using `flate2`.
pub fn write_zip_archive(entries: &[(String, Vec<u8>)]) -> Result<Vec<u8>> {
    use flate2::write::DeflateEncoder;
    use flate2::{Compression, Crc};
    use std::io::Write;

    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    let mut count: u16 = 0;

    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let name_len = name_bytes.len().min(u16::MAX as usize) as u16;

        let mut crc = Crc::new();
        crc.update(data);
        let crc32 = crc.sum();

        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(data)?;
        let compressed = encoder.finish()?;

        // Fall back to STORE if deflate didn't shrink (e.g. tiny files)
        let (method, payload): (u16, &[u8]) = if compressed.len() < data.len() {
            (8, &compressed)
        } else {
            (0, data)
        };

        let local_offset = out.len() as u32;
        let comp_size = payload.len() as u32;
        let uncomp_size = data.len() as u32;
        let flags: u16 = 1 << 11; // UTF-8 filename flag (EFS)

        // Local file header
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed: 2.0
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc32.to_le_bytes());
        out.extend_from_slice(&comp_size.to_le_bytes());
        out.extend_from_slice(&uncomp_size.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(&name_bytes[..name_len as usize]);
        out.extend_from_slice(payload);

        // Central directory header
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&flags.to_le_bytes());
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc32.to_le_bytes());
        central.extend_from_slice(&comp_size.to_le_bytes());
        central.extend_from_slice(&uncomp_size.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&local_offset.to_le_bytes());
        central.extend_from_slice(&name_bytes[..name_len as usize]);

        count = count.saturating_add(1);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);

    // End of central directory record
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // disk number
    out.extend_from_slice(&0u16.to_le_bytes()); // disk with cd
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len

    Ok(out)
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

    fn record_note_version_snapshot(
        &self,
        note: &Note,
        privacy: &PrivacyService,
        saved_at: i64,
    ) -> Result<()> {
        if note.title.trim().is_empty() && note.body.trim().is_empty() {
            return Ok(());
        }
        // Skip duplicate consecutive snapshot with identical title + body.
        let latest: Option<(Vec<u8>, Vec<u8>)> = self
            .conn()
            .query_row(
                "SELECT title, body FROM note_versions WHERE note_id = ?1
                 ORDER BY saved_at DESC, rowid DESC LIMIT 1",
                params![note.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(se)?;
        if let Some((lt, lb)) = latest {
            if dec(privacy, &lt)? == note.title && dec(privacy, &lb)? == note.body {
                return Ok(());
            }
        }
        let ver_id = uuid::Uuid::new_v4().to_string();
        self.conn()
            .execute(
                "INSERT INTO note_versions (id, note_id, title, body, saved_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    ver_id,
                    note.id,
                    enc(privacy, &note.title)?,
                    enc(privacy, &note.body)?,
                    saved_at
                ],
            )
            .map_err(se)?;
        // Trim to the most recent NOTE_MAX_VERSIONS snapshots.
        self.conn()
            .execute(
                "DELETE FROM note_versions
                 WHERE note_id = ?1
                   AND id NOT IN (
                       SELECT id FROM note_versions
                       WHERE note_id = ?1
                       ORDER BY saved_at DESC, rowid DESC
                       LIMIT ?2
                   )",
                params![note.id, NOTE_MAX_VERSIONS as i64],
            )
            .map_err(se)?;
        Ok(())
    }

    /// Updates title/body (title `None` keeps the stored title). Automatically snapshots the
    /// Updates a note's title/body, automatically syncing a leading `# Heading` as the title when
    /// `title` is `None`, and archiving the previous version (up to 10 kept) when content changes.
    pub fn update_note_content(
        &self,
        id: &str,
        title: Option<&str>,
        body: &str,
        privacy: &PrivacyService,
        now_ms: i64,
    ) -> Result<bool> {
        self.update_note_content_with_opts(id, title, body, privacy, now_ms, true)
    }

    /// Live debounced autosave: persists title/body immediately without churning the 10-slot
    /// version history during active typing.
    pub fn update_note_content_live(
        &self,
        id: &str,
        title: Option<&str>,
        body: &str,
        privacy: &PrivacyService,
        now_ms: i64,
    ) -> Result<bool> {
        self.update_note_content_with_opts(id, title, body, privacy, now_ms, false)
    }

    fn update_note_content_with_opts(
        &self,
        id: &str,
        title: Option<&str>,
        body: &str,
        privacy: &PrivacyService,
        now_ms: i64,
        record_version: bool,
    ) -> Result<bool> {
        let Some(existing) = self.get_note(id, privacy)? else {
            return Ok(false);
        };
        let next_body = checked_note_body(body)?;
        let h1_auto = if title.is_none() {
            crate::markdown::extract_h1_title(&next_body)
        } else {
            None
        };
        let effective_title = title.map(|t| clip_chars(t.trim(), NOTE_MAX_TITLE_CHARS)).or(h1_auto);
        let next_title = effective_title
            .clone()
            .unwrap_or_else(|| existing.title.clone());
        let content_changed = existing.title != next_title || existing.body != next_body;
        if record_version && content_changed {
            let _ = self.record_note_version_snapshot(&existing, privacy, existing.updated_at.max(1));
        }
        let n = match effective_title {
            Some(_) => self.conn().execute(
                "UPDATE notes SET title = ?1, body = ?2, updated_at = ?3 WHERE id = ?4",
                params![
                    enc(privacy, &next_title)?,
                    enc(privacy, &next_body)?,
                    now_ms,
                    id
                ],
            ),
            None => self.conn().execute(
                "UPDATE notes SET body = ?1, updated_at = ?2 WHERE id = ?3",
                params![enc(privacy, &next_body)?, now_ms, id],
            ),
        }
        .map_err(se)?;
        Ok(n > 0)
    }

    /// Lists up to 10 saved historical versions of `note_id`, newest first.
    pub fn list_note_versions(
        &self,
        note_id: &str,
        privacy: &PrivacyService,
    ) -> Result<Vec<NoteVersion>> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT id, note_id, title, body, saved_at FROM note_versions
                 WHERE note_id = ?1
                 ORDER BY saved_at DESC, rowid DESC
                 LIMIT ?2",
            )
            .map_err(se)?;
        let rows = stmt
            .query_map(params![note_id, NOTE_MAX_VERSIONS as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })
            .map_err(se)?;
        let mut out = Vec::new();
        for row in rows {
            let (id, nid, title, body, saved_at) = row.map_err(se)?;
            out.push(NoteVersion {
                id,
                note_id: nid,
                title: dec(privacy, &title)?,
                body: dec(privacy, &body)?,
                saved_at,
            });
        }
        Ok(out)
    }

    /// Restores a historical version back into the note (saving the pre-restore state as a version).
    pub fn restore_note_version(
        &self,
        note_id: &str,
        version_id: &str,
        privacy: &PrivacyService,
        now_ms: i64,
    ) -> Result<Note> {
        let ver: Option<(Vec<u8>, Vec<u8>)> = self
            .conn()
            .query_row(
                "SELECT title, body FROM note_versions WHERE id = ?1 AND note_id = ?2",
                params![version_id, note_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(se)?;
        let Some((vt, vb)) = ver else {
            return Err(CoreError::NotFound(version_id.to_string()));
        };
        let title = dec(privacy, &vt)?;
        let body = dec(privacy, &vb)?;
        if !self.update_note_content(note_id, Some(&title), &body, privacy, now_ms)? {
            return Err(CoreError::NotFound(note_id.to_string()));
        }
        self.get_note(note_id, privacy)?
            .ok_or_else(|| CoreError::NotFound(note_id.to_string()))
    }

    /// Exports a single note as UTF-8 `.md` into `{exports_dir}`.
    pub fn export_note_markdown(
        &self,
        id: &str,
        privacy: &PrivacyService,
    ) -> Result<std::path::PathBuf> {
        let note = self
            .get_note(id, privacy)?
            .ok_or_else(|| CoreError::NotFound(id.to_string()))?;
        std::fs::create_dir_all(&self.layout().exports_dir)?;
        let stem = sanitize_export_stem(&note.display_title());
        let ts = chrono::Utc::now().format("%Y%m%d-%H%M%S");
        let dest = self.layout().exports_dir.join(format!("{stem}-{ts}.md"));
        std::fs::write(&dest, format_note_markdown(&note).as_bytes())?;
        Ok(dest)
    }

    /// Exports all active (non-trashed) notes as a UTF-8 `.zip` of `.md` files into `{exports_dir}`.
    pub fn export_all_notes_zip(
        &self,
        privacy: &PrivacyService,
    ) -> Result<(std::path::PathBuf, usize)> {
        let notes = self.list_notes_raw(false, privacy)?;
        std::fs::create_dir_all(&self.layout().exports_dir)?;
        let mut entries = Vec::with_capacity(notes.len());
        for (idx, note) in notes.iter().enumerate() {
            let stem = sanitize_export_stem(&note.display_title());
            let filename = format!("{:03}_{stem}.md", idx + 1);
            entries.push((filename, format_note_markdown(note).into_bytes()));
        }
        let zip_bytes = write_zip_archive(&entries)?;
        let ts = chrono::Utc::now().format("%Y%m%d-%H%M%S");
        let dest = self.layout().exports_dir.join(format!("clipisland-notes-{ts}.zip"));
        std::fs::write(&dest, zip_bytes)?;
        Ok((dest, notes.len()))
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

    pub fn toggle_note_pinned(&self, id: &str) -> Result<Option<bool>> {
        let current: Option<i64> = self
            .conn()
            .query_row(
                "SELECT pinned FROM notes WHERE id = ?1 AND deleted_at IS NULL",
                params![id],
                |r| r.get(0),
            )
            .optional()
            .map_err(se)?;
        let Some(cur) = current else {
            return Ok(None);
        };
        let next = cur == 0;
        self.conn()
            .execute(
                "UPDATE notes SET pinned = ?1 WHERE id = ?2",
                params![next as i64, id],
            )
            .map_err(se)?;
        Ok(Some(next))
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

    /// Re-encrypts (or decrypts) note and version title/body when toggling `privacy.encrypt_db`.
    pub fn migrate_notes_encryption(
        &self,
        old_privacy: &PrivacyService,
        new_privacy: &PrivacyService,
    ) -> Result<usize> {
        let mut n = 0;
        for table in ["notes", "note_versions"] {
            let rows: Vec<(String, Vec<u8>, Vec<u8>)> = {
                let mut stmt = self
                    .conn()
                    .prepare(&format!("SELECT id, title, body FROM {table}"))
                    .map_err(se)?;
                let mapped = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .map_err(se)?;
                mapped.collect::<rusqlite::Result<Vec<_>>>().map_err(se)?
            };
            let update_sql = format!("UPDATE {table} SET title = ?1, body = ?2 WHERE id = ?3");
            for (id, title, body) in rows {
                let t = new_privacy.encrypt_bytes(&old_privacy.decrypt_bytes(&title)?)?;
                let b = new_privacy.encrypt_bytes(&old_privacy.decrypt_bytes(&body)?)?;
                self.conn().execute(&update_sql, params![t, b, id]).map_err(se)?;
                n += 1;
            }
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
        assert_eq!(n.list_subtitle("a", 28), "待办 1/2");
        assert_eq!(Note::new("", "一行", None, 1).list_subtitle("一行", 28), "");
        assert_eq!(Note::new("", "标题\n正文", None, 1).list_subtitle("标题", 28), "正文");
        assert!(n.has_open_todo());
        assert_eq!(n.display_title(), "a");
        assert_eq!(n.preview(40), "☐ a  ☑ b  普通行");
        let t = Note::new("会议纪要", "x", None, 1);
        assert_eq!(t.display_title(), "会议纪要");
        assert!(!Note::new("", "- [x] done", None, 1).has_open_todo());
        let md = Note::new("", "测试\n## 你好\n### 重点\n* **为什么**\n---", None, 1);
        assert_eq!(md.preview(40), "测试  你好  重点  为什么");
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
    fn pinning_a_todo_reuses_its_note_and_preserves_standalone_cards() {
        use crate::widgets::MAX_DESKTOP_WIDGETS;
        let mut cards = DesktopWidgetsConfig::default();
        cards.widgets.push(DesktopWidgetConfig::for_kind(WidgetKind::Text, 0));
        let original = cards.widgets[0].clone();
        let mut note = Note::new("项目", "- [ ] 检查", Some("clip"), 1);
        note.show_on_desktop(&mut cards, true).unwrap();
        let id = cards.widgets[1].id.clone();
        cards.widgets[1].visible = false;
        cards.enabled = false;
        cards.widgets[1].x = 333;
        for idx in 2..MAX_DESKTOP_WIDGETS {
            cards.widgets.push(DesktopWidgetConfig::for_kind(WidgetKind::Text, idx));
        }
        note.body = "- [x] 检查".into();
        note.show_on_desktop(&mut cards, false).unwrap();
        assert!(cards.enabled && cards.widgets[1].visible);
        assert_eq!(cards.widgets.len(), MAX_DESKTOP_WIDGETS);
        assert_eq!(cards.widgets[0], original);
        assert_eq!(cards.widgets[1].id, id);
        assert_eq!(cards.widgets[1].x, 333);
        assert_eq!(cards.widgets[1].body, note.body);
        assert_eq!(cards.widgets[1].note_id, note.id);
        assert!(Note::new("", "another", None, 2).show_on_desktop(&mut cards, false).is_err());
        note.deleted_at = Some(3);
        assert!(note.show_on_desktop(&mut cards, false).is_err());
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

    #[test]
    fn priority_parsing_toggling_and_todo_aggregate_sorting() {
        assert_eq!(parse_todo_priority("! 紧急修复"), (true, "紧急修复"));
        assert_eq!(parse_todo_priority("！马上处理"), (true, "马上处理"));
        assert_eq!(parse_todo_priority("普通任务!"), (false, "普通任务!"));
        assert_eq!(parse_todo_priority("! "), (false, "! "));

        let body = "- [ ] 普通\n- [ ] ! 紧急";
        let toggled_prio = toggle_todo_priority_line(body, 0).unwrap();
        assert_eq!(toggled_prio, "- [ ] ! 普通\n- [ ] ! 紧急");
        let untoggled = toggle_todo_priority_line(&toggled_prio, 1).unwrap();
        assert_eq!(untoggled, "- [ ] ! 普通\n- [ ] 紧急");
        let checked = toggle_todo_checked_line(&untoggled, 0).unwrap();
        assert_eq!(checked, "- [x] ! 普通\n- [ ] 紧急");

        let n1 = Note::new("旧便签", "- [ ] 普通A\n- [ ] ! 高优A", None, 1_000);
        let n2 = Note::new("新便签", "- [ ] 普通B\n- [x] ! 已完成", None, 2_000);
        let mut trashed = Note::new("已删", "- [ ] ! 不应出现", None, 3_000);
        trashed.deleted_at = Some(3_000);

        assert_eq!(n1.high_priority_open_todos(), 1);
        let todos = collect_open_todos(&[n1, n2, trashed], "");
        assert_eq!(todos.len(), 3);
        assert!(todos[0].high_priority);
        assert_eq!(todos[0].text, "高优A");
        assert_eq!(todos[1].text, "普通B"); // newer note before older note
        assert_eq!(todos[2].text, "普通A");

        let filtered = collect_open_todos(
            &[Note::new("工作", "- [ ] 发周报\n- [ ] ! 改 Bug", None, 1)],
            "bug",
        );
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].text, "改 Bug");
    }

    #[test]
    fn note_versions_keep_last_10_restore_and_migrate_encryption() {
        use crate::privacy::PlainKeyProtector;
        let dir = tempdir().unwrap();
        let s = storage(dir.path());
        let p = plain();

        let n = Note::new("方案", "v0", None, 100);
        s.insert_note(&n, &p).unwrap();

        for i in 1..=12 {
            s.update_note_content(&n.id, None, &format!("v{i}"), &p, 100 + i * 10)
                .unwrap();
        }
        let versions = s.list_note_versions(&n.id, &p).unwrap();
        assert_eq!(versions.len(), NOTE_MAX_VERSIONS);
        // Latest snapshot before v12 was v11; oldest retained is v2.
        assert_eq!(versions[0].body, "v11");
        assert_eq!(versions[9].body, "v2");

        // Restore v2; current v12 is saved as the newest snapshot.
        let restored = s
            .restore_note_version(&n.id, &versions[9].id, &p, 500)
            .unwrap();
        assert_eq!(restored.body, "v2");
        let after = s.list_note_versions(&n.id, &p).unwrap();
        assert_eq!(after.len(), NOTE_MAX_VERSIONS);
        assert_eq!(after[0].body, "v12");

        // Encryption migration covers note_versions as well.
        let mut cfg = PrivacyConfig::default();
        cfg.encrypt_db = true;
        let mut encp = PrivacyService::new(cfg);
        encp.init_encryption(&s.layout().key_path, &PlainKeyProtector)
            .unwrap();
        s.migrate_notes_encryption(&p, &encp).unwrap();
        let raw: Vec<u8> = s
            .conn()
            .query_row(
                "SELECT body FROM note_versions WHERE note_id = ?1 LIMIT 1",
                params![n.id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("v12"));
        assert_eq!(s.list_note_versions(&n.id, &encp).unwrap()[0].body, "v12");
    }

    #[test]
    fn export_single_markdown_and_zip_archive() {
        let dir = tempdir().unwrap();
        let s = storage(dir.path());
        let p = plain();

        let n1 = Note::new("会议/纪要:一", "- [ ] ! 确认发布时间\n- [ ] 同步文档", None, 1_000);
        let n2 = Note::new("第二条", "普通正文内容", None, 2_000);
        let mut n3 = Note::new("回收站", "不应导出", None, 3_000);
        n3.deleted_at = Some(3_000);
        s.insert_note(&n1, &p).unwrap();
        s.insert_note(&n2, &p).unwrap();
        s.insert_note(&n3, &p).unwrap();

        let md_path = s.export_note_markdown(&n1.id, &p).unwrap();
        assert!(md_path.is_file());
        let md = std::fs::read_to_string(&md_path).unwrap();
        assert!(md.starts_with("# 会议/纪要:一\n\n"));
        assert!(md.contains("- [ ] ! 确认发布时间"));

        let (zip_path, count) = s.export_all_notes_zip(&p).unwrap();
        assert_eq!(count, 2);
        let bytes = std::fs::read(&zip_path).unwrap();
        // Verify PKZIP local header + central directory + EOCD signatures.
        assert_eq!(&bytes[0..4], &0x0403_4b50u32.to_le_bytes());
        let eocd_pos = bytes
            .windows(4)
            .rposition(|w| w == 0x0605_4b50u32.to_le_bytes())
            .expect("EOCD present");
        let total_entries = u16::from_le_bytes([bytes[eocd_pos + 10], bytes[eocd_pos + 11]]);
        assert_eq!(total_entries, 2);
    }
}
