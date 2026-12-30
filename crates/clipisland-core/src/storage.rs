use crate::config::HistoryConfig;
use crate::diagnostics::dir_size_bytes;
use crate::model::{
    ClearFilter, ClearPreview, ClearResult, ClearSourceFilter, ClearTypeFilter, ClipboardItem,
    CoreError, FileEntry, ItemType, ListQuery, NormalizedItem, Page, PruneReport, Result,
    SortOrder, SourceAppStat,
};
use crate::privacy::{remove_file_maybe_secure, PrivacyService};
use crate::search::{build_fts_query, tokenize_for_index};
use chrono::Utc;
use rusqlite::{params, Connection, DatabaseName, ErrorCode, OpenFlags, OptionalExtension};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;
use uuid::Uuid;

const MAX_BACKUPS: usize = 3;

/// Directory layout matching PRD Section 8.2:
/// `{root}/db/clip.db`, `blobs/{yyyy-mm}/`, `thumbs/`, `cache/`, `logs/`, `backups/`, `exports/`
#[derive(Debug, Clone)]
pub struct StorageLayout {
    pub root: PathBuf,
    pub db_dir: PathBuf,
    pub db_path: PathBuf,
    pub blobs_dir: PathBuf,
    pub thumbs_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub backups_dir: PathBuf,
    pub exports_dir: PathBuf,
    pub key_path: PathBuf,
}

impl StorageLayout {
    pub fn new(root: PathBuf) -> Self {
        let db_dir = root.join("db");
        let db_path = db_dir.join("clip.db");
        let key_path = db_dir.join("master.key");
        Self {
            db_dir,
            db_path,
            blobs_dir: root.join("blobs"),
            thumbs_dir: root.join("thumbs"),
            cache_dir: root.join("cache"),
            logs_dir: root.join("logs"),
            backups_dir: root.join("backups"),
            exports_dir: root.join("exports"),
            key_path,
            root,
        }
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        for dir in [
            &self.root,
            &self.db_dir,
            &self.blobs_dir,
            &self.thumbs_dir,
            &self.cache_dir,
            &self.logs_dir,
            &self.backups_dir,
            &self.exports_dir,
        ] {
            fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

/// SQLite WAL + FTS5 + External Blob/Thumb storage engine (`IStorage`).
pub struct SqliteStorage {
    layout: StorageLayout,
    conn: Connection,
}

impl SqliteStorage {
    /// Opens or creates the database, runs `PRAGMA quick_check`, and automatically recovers
    /// from the latest healthy backup if corruption is detected (FR-002 / TC-10).
    pub fn open(layout: StorageLayout) -> Result<Self> {
        layout.ensure_dirs()?;

        let conn = match Self::open_and_verify(&layout.db_path) {
            Ok(c) => c,
            Err(CoreError::CorruptDatabase) => Self::recover_from_backup(&layout)?,
            Err(err) => return Err(err),
        };

        let storage = Self { layout, conn };
        storage.init_schema()?;
        Ok(storage)
    }

    fn classify_error(err: rusqlite::Error) -> CoreError {
        match err.sqlite_error_code() {
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => CoreError::CorruptDatabase,
            _ => CoreError::Storage(err.to_string()),
        }
    }

    fn verify(conn: &Connection) -> Result<()> {
        let check: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))
            .map_err(Self::classify_error)?;
        if !check.eq_ignore_ascii_case("ok") {
            return Err(CoreError::CorruptDatabase);
        }
        Ok(())
    }

    fn open_and_verify(db_path: &Path) -> Result<Connection> {
        let conn = Connection::open(db_path).map_err(Self::classify_error)?;
        conn.pragma_update(None, "journal_mode", "WAL").map_err(Self::classify_error)?;
        conn.pragma_update(None, "synchronous", "NORMAL").map_err(Self::classify_error)?;
        conn.pragma_update(None, "foreign_keys", "ON").map_err(Self::classify_error)?;
        // Performance tuning: keep temp B-trees/FTS sorts in RAM, 16 MB page cache,
        // and 64 MB memory-mapped I/O for near-zero-syscall hot reads.
        let _ = conn.pragma_update(None, "temp_store", "MEMORY");
        let _ = conn.pragma_update(None, "cache_size", -16_000i64);
        let _ = conn.pragma_update(None, "mmap_size", 67_108_864i64);
        let _ = conn.pragma_update(None, "busy_timeout", 3_000i64);
        Self::verify(&conn)?;
        Ok(conn)
    }

    fn backups(layout: &StorageLayout) -> Result<Vec<PathBuf>> {
        let mut files: Vec<_> = fs::read_dir(&layout.backups_dir)?
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name.starts_with("clip-backup-") && name.ends_with(".db")
            })
            .map(|entry| entry.path())
            .collect();
        files.sort();
        Ok(files)
    }

    fn verify_snapshot(path: &Path, layout: &StorageLayout) -> Result<()> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(Self::classify_error)?;
        Self::verify(&conn)?;
        // These snapshots restore the index against the existing blob store. A pruned
        // attachment must never silently turn a restored item into a broken preview.
        let mut refs = conn.prepare(
            "SELECT text_ref FROM items UNION ALL SELECT image_ref FROM items
             UNION ALL SELECT rich_ref FROM items"
        ).map_err(Self::classify_error)?;
        let rows = refs.query_map([], |row| row.get::<_, Option<String>>(0))
            .map_err(Self::classify_error)?;
        for row in rows {
            if let Some(name) = row.map_err(Self::classify_error)? {
                if !layout.blobs_dir.join(name).is_file() {
                    return Err(CoreError::Storage("missing snapshot attachment".into()));
                }
            }
        }
        Ok(())
    }

    fn recover_from_backup(layout: &StorageLayout) -> Result<Connection> {
        let candidate = Self::backups(layout)?.into_iter().rev()
            .find(|path| Self::verify_snapshot(path, layout).is_ok())
            .ok_or_else(|| CoreError::Storage("no complete backup; original database retained".into()))?;
        let id = Uuid::new_v4();
        let staged = layout.db_dir.join(format!("restore-{id}.tmp"));
        fs::copy(candidate, &staged)?;
        Self::verify_snapshot(&staged, layout)?;

        // Keep the original DB in place until the final replacement succeeds.
        let archive = layout.backups_dir.join(format!("corrupt-{id}"));
        fs::create_dir(&archive)?;
        fs::copy(&layout.db_path, archive.join("clip.db"))?;
        let mut moved = Vec::new();
        let replace = (|| -> std::io::Result<()> {
            for name in ["clip.db-wal", "clip.db-shm"] {
                let from = layout.db_dir.join(name);
                if from.try_exists()? {
                    let to = archive.join(name);
                    fs::rename(&from, &to)?;
                    moved.push((from, to));
                }
            }
            fs::rename(&staged, &layout.db_path)
        })();
        if let Err(err) = replace {
            let _ = fs::remove_file(&staged);
            for (from, to) in moved {
                fs::rename(to, from)?;
            }
            return Err(err.into());
        }
        Self::open_and_verify(&layout.db_path)
    }

    fn init_schema(&self) -> Result<()> {
        self.conn
            .execute_batch(
                "
                CREATE TABLE IF NOT EXISTS items (
                    id TEXT PRIMARY KEY,
                    type TEXT NOT NULL,
                    hash TEXT NOT NULL,
                    preview TEXT NOT NULL,
                    text_ref TEXT,
                    image_ref TEXT,
                    rich_ref TEXT,
                    thumb_ref TEXT,
                    link_url TEXT,
                    link_title TEXT,
                    source_app TEXT,
                    source_process_path TEXT,
                    window_title TEXT,
                    created_at INTEGER NOT NULL,
                    last_used_at INTEGER,
                    use_count INTEGER DEFAULT 0,
                    pinned INTEGER DEFAULT 0,
                    favorite INTEGER DEFAULT 0,
                    sensitive INTEGER DEFAULT 0,
                    size_bytes INTEGER DEFAULT 0,
                    metadata_json TEXT NOT NULL DEFAULT '{}'
                );

                CREATE INDEX IF NOT EXISTS idx_items_created_at ON items(created_at DESC);
                CREATE INDEX IF NOT EXISTS idx_items_hash_created ON items(hash, created_at DESC);
                CREATE INDEX IF NOT EXISTS idx_items_type ON items(type);
                CREATE INDEX IF NOT EXISTS idx_items_pinned_fav ON items(pinned, favorite);
                CREATE INDEX IF NOT EXISTS idx_items_source_app ON items(LOWER(source_app));

                CREATE TABLE IF NOT EXISTS files (
                    item_id TEXT NOT NULL,
                    path TEXT NOT NULL,
                    name TEXT NOT NULL,
                    size INTEGER NOT NULL DEFAULT 0,
                    mtime INTEGER NOT NULL DEFAULT 0,
                    exists_flag INTEGER NOT NULL DEFAULT 1,
                    FOREIGN KEY (item_id) REFERENCES items(id) ON DELETE CASCADE
                );

                CREATE INDEX IF NOT EXISTS idx_files_item_id ON files(item_id);

                CREATE VIRTUAL TABLE IF NOT EXISTS fts_items USING fts5(
                    item_id UNINDEXED,
                    content,
                    tokenize = 'unicode61'
                );

                CREATE TABLE IF NOT EXISTS settings (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS audit (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    ts INTEGER NOT NULL,
                    action TEXT NOT NULL,
                    item_id TEXT,
                    detail_json TEXT NOT NULL DEFAULT '{}'
                );

                CREATE TABLE IF NOT EXISTS day_tags (
                    day_key TEXT NOT NULL,
                    tag TEXT NOT NULL,
                    created_at INTEGER NOT NULL,
                    PRIMARY KEY (day_key, tag)
                );

                CREATE INDEX IF NOT EXISTS idx_day_tags_day ON day_tags(day_key);
                ",
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        // Idempotent migration for existing databases created before `source_process_path` existed.
        let mut has_proc_path = false;
        {
            let mut stmt = self
                .conn
                .prepare("PRAGMA table_info(items)")
                .map_err(|e| CoreError::Storage(e.to_string()))?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(1))
                .map_err(|e| CoreError::Storage(e.to_string()))?;
            for col in rows.flatten() {
                if col == "source_process_path" {
                    has_proc_path = true;
                    break;
                }
            }
        }
        if !has_proc_path {
            self.conn
                .execute("ALTER TABLE items ADD COLUMN source_process_path TEXT", [])
                .map_err(|e| CoreError::Storage(e.to_string()))?;
        }
        crate::notes::init_schema(&self.conn)?;
        Ok(())
    }

    pub fn layout(&self) -> &StorageLayout {
        &self.layout
    }

    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Creates a backup snapshot and rotates old backups keeping at most 3 (FR-002).
    pub fn create_backup(&self) -> Result<PathBuf> {
        Self::backup_database(&self.layout)
    }

    pub fn backup_database(layout: &StorageLayout) -> Result<PathBuf> {
        let source = Connection::open_with_flags(&layout.db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(Self::classify_error)?;
        let _ = source.busy_timeout(std::time::Duration::from_secs(2));
        let ts = Utc::now().format("%Y%m%d-%H%M%S-%3f");
        let dest = layout.backups_dir.join(format!("clip-backup-{ts}-{}.db", Uuid::new_v4()));
        let staged = dest.with_extension("part");
        let result = source.backup(DatabaseName::Main, &staged, None)
            .map_err(Self::classify_error)
            .and_then(|_| Self::verify_snapshot(&staged, layout))
            .and_then(|_| fs::rename(&staged, &dest).map_err(CoreError::Io));
        if result.is_err() {
            let _ = fs::remove_file(&staged);
        }
        result?;
        let mut backups = Self::backups(layout)?;
        while backups.len() > MAX_BACKUPS {
            if let Some(oldest) = backups.first().cloned() {
                let _ = fs::remove_file(&oldest);
                backups.remove(0);
            }
        }
        Ok(dest)
    }

    /// Inserts or deduplicates a normalized clipboard item (`IStorage::upsert`).
    /// - Within `dedup_window_secs` (default 30s), identical `hash` updates `last_used_at` and `use_count`.
    /// - Within a 10-minute copy session (`600_000 ms`), copying identical `hash` from a *different*
    ///   `source_app` also merges into the existing record, appending the new app to `metadata_json["sources"]`.
    pub fn upsert(
        &mut self,
        norm: NormalizedItem,
        history_cfg: &HistoryConfig,
        privacy: &PrivacyService,
    ) -> Result<(ClipboardItem, bool)> {
        const CROSS_APP_SESSION_MS: i64 = 600_000;
        let window_ms = (history_cfg.dedup_window_secs * 1000) as i64;
        let same_app_min_ts = norm.created_at.saturating_sub(window_ms);
        let session_min_ts = norm.created_at.saturating_sub(CROSS_APP_SESSION_MS.max(window_ms));

        let alt_hash: String = match (norm.item_type, norm.full_text.as_deref()) {
            (ItemType::Text, Some(t)) => crate::normalizer::sha256_hex(b"rich:", t.as_bytes()),
            (ItemType::Rich, Some(t)) => crate::normalizer::sha256_hex(b"text:", t.as_bytes()),
            _ => norm.hash.clone(),
        };

        let candidate: Option<(String, Option<String>, i64, String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT id, source_app, COALESCE(last_used_at, created_at), metadata_json, rich_ref
                 FROM items
                 WHERE hash IN (?1, ?2) AND COALESCE(last_used_at, created_at) >= ?3
                 ORDER BY COALESCE(last_used_at, created_at) DESC LIMIT 1",
                params![norm.hash, alt_hash, session_min_ts],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        if let Some((id, prev_app, prev_ts, prev_meta, prev_rich_ref)) = candidate {
            let within_strict_window = prev_ts >= same_app_min_ts;
            let incoming_app = norm.source_app.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let existing_app = prev_app.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let is_different_app = match (incoming_app, existing_app) {
                (Some(a), Some(b)) => !a.eq_ignore_ascii_case(b),
                _ => false,
            };

            if within_strict_window || is_different_app {
                let merged_meta = merge_dedup_metadata_json(
                    &prev_meta,
                    &norm.metadata_json,
                    existing_app,
                    incoming_app,
                );
                let next_primary_app = existing_app
                    .map(str::to_string)
                    .or_else(|| incoming_app.map(str::to_string));

                // If existing record was plain text and incoming copy carries rich HTML/RTF,
                // upgrade the existing record in-place so rich fidelity is preserved without duplicating!
                let upgraded_rich = if prev_rich_ref.is_none() {
                    if let Some((ref ext, ref body)) = norm.rich_content {
                        let ym = chrono::DateTime::from_timestamp_millis(norm.created_at)
                            .unwrap_or_else(Utc::now)
                            .format("%Y-%m")
                            .to_string();
                        let month_dir = self.layout.blobs_dir.join(&ym);
                        fs::create_dir_all(&month_dir)?;
                        let rel = format!("{ym}/{id}.{ext}");
                        let bytes = privacy.encrypt_bytes(body.as_bytes())?;
                        fs::write(self.layout.blobs_dir.join(&rel), bytes)?;
                        Some(rel)
                    } else {
                        None
                    }
                } else {
                    None
                };

                if let Some(rich_rel) = upgraded_rich {
                    self.conn
                        .execute(
                            "UPDATE items
                             SET type = 'rich',
                                 hash = ?1,
                                 rich_ref = ?2,
                                 size_bytes = MAX(size_bytes, ?3),
                                 last_used_at = ?4,
                                 use_count = use_count + 1,
                                 source_app = COALESCE(source_app, ?5),
                                 source_process_path = COALESCE(source_process_path, ?6),
                                 metadata_json = ?7
                             WHERE id = ?8",
                            params![
                                norm.hash,
                                rich_rel,
                                norm.size_bytes as i64,
                                norm.created_at,
                                next_primary_app,
                                norm.source_process_path,
                                merged_meta,
                                id
                            ],
                        )
                        .map_err(|e| CoreError::Storage(e.to_string()))?;
                } else {
                    self.conn
                        .execute(
                            "UPDATE items
                             SET last_used_at = ?1,
                                 use_count = use_count + 1,
                                 source_app = COALESCE(source_app, ?2),
                                 source_process_path = COALESCE(source_process_path, ?3),
                                 metadata_json = ?4
                             WHERE id = ?5",
                            params![
                                norm.created_at,
                                next_primary_app,
                                norm.source_process_path,
                                merged_meta,
                                id
                            ],
                        )
                        .map_err(|e| CoreError::Storage(e.to_string()))?;
                }
                self.record_audit("dedup_hit", Some(&id), "{}")?;
                let item = self.get_by_id(&id)?;
                return Ok((item, true));
            }
        }

        let id = Uuid::new_v4().to_string();
        let ym = chrono::DateTime::from_timestamp_millis(norm.created_at)
            .unwrap_or_else(Utc::now)
            .format("%Y-%m")
            .to_string();
        let month_dir = self.layout.blobs_dir.join(&ym);
        fs::create_dir_all(&month_dir)?;

        let text_ref = if let Some(ref text) = norm.full_text {
            let rel = format!("{ym}/{id}.txt");
            let bytes = privacy.encrypt_bytes(text.as_bytes())?;
            fs::write(self.layout.blobs_dir.join(&rel), bytes)?;
            Some(rel)
        } else {
            None
        };

        let rich_ref = if let Some((ref ext, ref body)) = norm.rich_content {
            let rel = format!("{ym}/{id}.{ext}");
            let bytes = privacy.encrypt_bytes(body.as_bytes())?;
            fs::write(self.layout.blobs_dir.join(&rel), bytes)?;
            Some(rel)
        } else {
            None
        };

        let image_ref = if let Some(ref png) = norm.image_png {
            let rel = format!("{ym}/{id}.png");
            let bytes = privacy.encrypt_bytes(png)?;
            fs::write(self.layout.blobs_dir.join(&rel), bytes)?;
            Some(rel)
        } else {
            None
        };

        let thumb_ref = if let Some(ref thumb) = norm.image_thumb_png {
            let rel = format!("{id}_160.png");
            let bytes = privacy.encrypt_bytes(thumb)?;
            fs::write(self.layout.thumbs_dir.join(&rel), bytes)?;
            Some(rel)
        } else {
            None
        };

        let tx = self
            .conn
            .transaction()
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        tx.execute(
            "INSERT INTO items (
                id, type, hash, preview, text_ref, image_ref, rich_ref, thumb_ref,
                link_url, link_title, source_app, window_title, created_at,
                last_used_at, use_count, pinned, favorite, sensitive, size_bytes, metadata_json,
                source_process_path
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                ?9, ?10, ?11, ?12, ?13,
                ?14, 0, 0, 0, ?15, ?16, ?17, ?18
            )",
            params![
                id,
                norm.item_type.as_str(),
                norm.hash,
                norm.preview,
                text_ref,
                image_ref,
                rich_ref,
                thumb_ref,
                norm.link_url,
                norm.link_title,
                norm.source_app,
                if norm.sensitive { None } else { norm.window_title },
                norm.created_at,
                norm.created_at,
                norm.sensitive as i32,
                norm.size_bytes as i64,
                norm.metadata_json,
                norm.source_process_path,
            ],
        )
        .map_err(|e| CoreError::Storage(e.to_string()))?;

        for f in &norm.files {
            tx.execute(
                "INSERT INTO files (item_id, path, name, size, mtime, exists_flag)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, f.path, f.name, f.size as i64, f.mtime, f.exists as i32],
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        }

        let indexed = tokenize_for_index(&norm.searchable_text);
        if !indexed.is_empty() {
            tx.execute(
                "INSERT INTO fts_items (item_id, content) VALUES (?1, ?2)",
                params![id, indexed],
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        }

        tx.commit().map_err(|e| CoreError::Storage(e.to_string()))?;
        self.record_audit("insert", Some(&id), &format!("{{\"type\":\"{}\"}}", norm.item_type.as_str()))?;

        let item = self.get_by_id(&id)?;
        Ok((item, false))
    }

    pub fn get_by_id(&self, id: &str) -> Result<ClipboardItem> {
        let mut item = self
            .conn
            .query_row(
                "SELECT id, type, hash, preview, text_ref, image_ref, rich_ref, thumb_ref,
                        link_url, link_title, source_app, window_title, created_at,
                        last_used_at, use_count, pinned, favorite, sensitive, size_bytes, metadata_json,
                        source_process_path
                 FROM items WHERE id = ?1",
                params![id],
                row_to_item,
            )
            .optional()
            .map_err(|e| CoreError::Storage(e.to_string()))?
            .ok_or_else(|| CoreError::NotFound(id.to_string()))?;

        item.files = self.load_files(&item.id)?;
        Ok(item)
    }

    fn load_files(&self, item_id: &str) -> Result<Vec<FileEntry>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path, name, size, mtime FROM files WHERE item_id = ?1")
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let rows = stmt
            .query_map(params![item_id], |r| {
                let path: String = r.get(0)?;
                let exists = Path::new(&path).exists();
                Ok(FileEntry {
                    path,
                    name: r.get(1)?,
                    size: r.get::<_, i64>(2)? as u64,
                    mtime: r.get(3)?,
                    exists,
                })
            })
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| CoreError::Storage(e.to_string()))?);
        }
        Ok(out)
    }

    /// Returns IDs of unpinned, non-favorite `File` items where every referenced file/directory
    /// no longer exists on disk.
    pub fn broken_file_item_ids(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id FROM items WHERE type = 'file' AND pinned = 0 AND favorite = 0",
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let ids: Vec<String> = stmt
            .query_map([], |r| r.get(0))
            .map_err(|e| CoreError::Storage(e.to_string()))?
            .filter_map(|r| r.ok())
            .collect();
        drop(stmt);

        let mut broken = Vec::new();
        for id in ids {
            let entries = self.load_files(&id)?;
            if !entries.is_empty() && entries.iter().all(|f| !f.exists) {
                broken.push(id);
            }
        }
        Ok(broken)
    }

    pub fn count_broken_file_items(&self) -> Result<usize> {
        Ok(self.broken_file_item_ids()?.len())
    }

    pub fn delete_broken_file_items(&mut self, secure_delete: bool) -> Result<PruneReport> {
        let ids = self.broken_file_item_ids()?;
        if ids.is_empty() {
            return Ok(PruneReport::default());
        }
        self.delete(&ids, secure_delete)
    }

    /// Queries items with FTS5 CJK bigram search, category/favorite/time/app filters, and sorting.
    pub fn list(&self, query: &ListQuery) -> Result<Page<ClipboardItem>> {
        let started = Instant::now();
        let mut conditions: Vec<String> = Vec::new();
        let mut sql_params: Vec<rusqlite::types::Value> = Vec::new();

        let mut fts_join = "";
        if let Some(ref kw) = query.keyword {
            if let Some(fts_expr) = build_fts_query(kw) {
                fts_join = "INNER JOIN fts_items ON fts_items.item_id = items.id";
                sql_params.push(fts_expr.into());
                conditions.push(format!("fts_items.content MATCH ?{}", sql_params.len()));
            }
        }

        if let Some(t) = query.item_type {
            sql_params.push(t.as_str().to_string().into());
            conditions.push(format!("items.type = ?{}", sql_params.len()));
        }
        if query.favorite_only {
            conditions.push("items.favorite = 1".into());
        }
        if query.sensitive_only {
            conditions.push("items.sensitive = 1".into());
        }
        if query.has_files_only {
            conditions.push("items.type = 'file'".into());
        }
        if let Some(ref app) = query.source_app {
            sql_params.push(app.clone().into());
            conditions.push(format!("items.source_app = ?{}", sql_params.len()));
        }
        if let Some(from) = query.from_ts_ms {
            sql_params.push(from.into());
            conditions.push(format!("items.created_at >= ?{}", sql_params.len()));
        }
        if let Some(to) = query.to_ts_ms {
            sql_params.push(to.into());
            conditions.push(format!("items.created_at <= ?{}", sql_params.len()));
        }

        let where_clause = if conditions.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conditions.join(" AND "))
        };

        let order_clause = match query.sort {
            SortOrder::Newest => "ORDER BY items.pinned DESC, items.created_at DESC, items.id DESC",
            SortOrder::Oldest => "ORDER BY items.pinned DESC, items.created_at ASC, items.id ASC",
            SortOrder::MostUsed => "ORDER BY items.pinned DESC, items.use_count DESC, items.created_at DESC, items.id DESC",
            SortOrder::FavoriteFirst => "ORDER BY items.pinned DESC, items.favorite DESC, items.created_at DESC, items.id DESC",
        };

        let count_sql = format!("SELECT COUNT(*) FROM items {fts_join} {where_clause}");
        let total: usize = self
            .conn
            .query_row(
                &count_sql,
                rusqlite::params_from_iter(sql_params.iter()),
                |r| r.get::<_, i64>(0).map(|v| v as usize),
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        let limit = if query.limit == 0 { 100 } else { query.limit };
        sql_params.push((limit as i64).into());
        let limit_idx = sql_params.len();
        sql_params.push((query.offset as i64).into());
        let offset_idx = sql_params.len();

        let select_sql = format!(
            "SELECT items.id, items.type, items.hash, items.preview, items.text_ref,
                    items.image_ref, items.rich_ref, items.thumb_ref, items.link_url,
                    items.link_title, items.source_app, items.window_title, items.created_at,
                    items.last_used_at, items.use_count, items.pinned, items.favorite,
                    items.sensitive, items.size_bytes, items.metadata_json,
                    items.source_process_path
             FROM items {fts_join} {where_clause} {order_clause}
             LIMIT ?{limit_idx} OFFSET ?{offset_idx}"
        );

        let mut stmt = self
            .conn
            .prepare(&select_sql)
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(sql_params.iter()), row_to_item)
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        let mut items = Vec::new();
        for r in rows {
            let mut item = r.map_err(|e| CoreError::Storage(e.to_string()))?;
            if item.item_type == ItemType::File {
                item.files = self.load_files(&item.id)?;
            }
            items.push(item);
        }

        Ok(Page {
            items,
            total,
            query_ms: started.elapsed().as_millis() as u64,
        })
    }

    pub fn set_pinned(&self, id: &str, pinned: bool) -> Result<()> {
        let changed = self
            .conn
            .execute(
                "UPDATE items SET pinned = ?1 WHERE id = ?2",
                params![pinned as i32, id],
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        if changed == 0 {
            return Err(CoreError::NotFound(id.to_string()));
        }
        self.record_audit("pin", Some(id), &format!("{{\"pinned\":{pinned}}}"))?;
        Ok(())
    }

    pub fn set_favorite(&self, id: &str, favorite: bool, max_favorites: usize) -> Result<()> {
        if favorite {
            let current_favs: usize = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM items WHERE favorite = 1 AND id != ?1",
                    params![id],
                    |r| r.get::<_, i64>(0).map(|v| v as usize),
                )
                .map_err(|e| CoreError::Storage(e.to_string()))?;
            if current_favs >= max_favorites {
                return Err(CoreError::FavoriteLimitReached(max_favorites));
            }
        }
        let changed = self
            .conn
            .execute(
                "UPDATE items SET favorite = ?1 WHERE id = ?2",
                params![favorite as i32, id],
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        if changed == 0 {
            return Err(CoreError::NotFound(id.to_string()));
        }
        self.record_audit("favorite", Some(id), &format!("{{\"favorite\":{favorite}}}"))?;
        Ok(())
    }

    pub fn mark_used(&self, id: &str, now_ms: i64) -> Result<()> {
        self.conn
            .execute(
                "UPDATE items SET last_used_at = ?1, use_count = use_count + 1 WHERE id = ?2",
                params![now_ms, id],
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        Ok(())
    }

    pub fn read_text_blob(&self, item: &ClipboardItem, privacy: &PrivacyService) -> Result<String> {
        let Some(ref rel) = item.text_ref else {
            return Ok(item.preview.clone());
        };
        let raw = fs::read(self.layout.blobs_dir.join(rel))?;
        let dec = privacy.decrypt_bytes(&raw)?;
        Ok(String::from_utf8_lossy(&dec).into_owned())
    }

    pub fn read_rich_blob(
        &self,
        item: &ClipboardItem,
        privacy: &PrivacyService,
    ) -> Result<Option<(String, String)>> {
        let Some(ref rel) = item.rich_ref else {
            return Ok(None);
        };
        let ext = Path::new(rel)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("html")
            .to_string();
        let raw = fs::read(self.layout.blobs_dir.join(rel))?;
        let dec = privacy.decrypt_bytes(&raw)?;
        Ok(Some((ext, String::from_utf8_lossy(&dec).into_owned())))
    }

    pub fn read_image_blob(
        &self,
        item: &ClipboardItem,
        privacy: &PrivacyService,
    ) -> Result<Vec<u8>> {
        let rel = item
            .image_ref
            .as_ref()
            .ok_or_else(|| CoreError::NotFound(format!("image blob for {}", item.id)))?;
        let raw = fs::read(self.layout.blobs_dir.join(rel))?;
        privacy.decrypt_bytes(&raw)
    }

    pub fn read_thumb_blob(
        &self,
        item: &ClipboardItem,
        privacy: &PrivacyService,
    ) -> Result<Option<Vec<u8>>> {
        let Some(ref rel) = item.thumb_ref else {
            return Ok(None);
        };
        let path = self.layout.thumbs_dir.join(rel);
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read(path)?;
        Ok(Some(privacy.decrypt_bytes(&raw)?))
    }

    /// Deletes specific items and cleans up their external blobs and thumbnails.
    pub fn delete(&mut self, ids: &[String], secure_delete: bool) -> Result<PruneReport> {
        let mut report = PruneReport::default();
        if ids.is_empty() {
            return Ok(report);
        }

        let mut blobs_to_remove = Vec::new();
        let mut thumbs_to_remove = Vec::new();

        for id in ids {
            if let Ok(item) = self.get_by_id(id) {
                if let Some(r) = item.text_ref {
                    blobs_to_remove.push(self.layout.blobs_dir.join(r));
                }
                if let Some(r) = item.image_ref {
                    blobs_to_remove.push(self.layout.blobs_dir.join(r));
                }
                if let Some(r) = item.rich_ref {
                    blobs_to_remove.push(self.layout.blobs_dir.join(r));
                }
                if let Some(r) = item.thumb_ref {
                    thumbs_to_remove.push(self.layout.thumbs_dir.join(r));
                }
                report.deleted_ids.push(id.clone());
            }
        }

        let tx = self
            .conn
            .transaction()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        for id in &report.deleted_ids {
            tx.execute("DELETE FROM fts_items WHERE item_id = ?1", params![id])
                .map_err(|e| CoreError::Storage(e.to_string()))?;
            tx.execute("DELETE FROM items WHERE id = ?1", params![id])
                .map_err(|e| CoreError::Storage(e.to_string()))?;
        }
        tx.commit().map_err(|e| CoreError::Storage(e.to_string()))?;

        for path in blobs_to_remove {
            if path.exists() {
                remove_file_maybe_secure(&path, secure_delete);
                report.removed_blobs += 1;
            }
        }
        for path in thumbs_to_remove {
            if path.exists() {
                remove_file_maybe_secure(&path, secure_delete);
                report.removed_thumbs += 1;
            }
        }

        self.record_audit(
            "delete",
            None,
            &format!("{{\"count\":{}}}", report.deleted_ids.len()),
        )?;
        Ok(report)
    }

    /// Clears all non-favorite items (or everything when `include_protected == true`).
    pub fn clear_all(&mut self, include_protected: bool, secure_delete: bool) -> Result<PruneReport> {
        let sql = if include_protected {
            "SELECT id FROM items"
        } else {
            "SELECT id FROM items WHERE pinned = 0 AND favorite = 0"
        };
        let mut stmt = self
            .conn
            .prepare(sql)
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let ids: Vec<String> = stmt
            .query_map([], |r| r.get(0))
            .map_err(|e| CoreError::Storage(e.to_string()))?
            .filter_map(|r| r.ok())
            .collect();
        drop(stmt);
        self.delete(&ids, secure_delete)
    }

    /// Enforces FR-002 category caps and global total cap while strictly preserving
    /// pinned and favorite items.
    pub fn prune(&mut self, policy: &HistoryConfig, secure_delete: bool) -> Result<PruneReport> {
        let mut to_evict: Vec<String> = Vec::new();

        // 1. Per-category caps: image, rich, file
        let category_caps = [
            (ItemType::Image, policy.image_limit),
            (ItemType::Rich, policy.rich_limit),
            (ItemType::File, policy.file_limit),
        ];

        for (item_type, cap) in category_caps {
            let count: usize = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM items WHERE type = ?1",
                    params![item_type.as_str()],
                    |r| r.get::<_, i64>(0).map(|v| v as usize),
                )
                .map_err(|e| CoreError::Storage(e.to_string()))?;

            if count > cap {
                let excess = count - cap;
                let mut stmt = self
                    .conn
                    .prepare(
                        "SELECT id FROM items
                         WHERE type = ?1 AND pinned = 0 AND favorite = 0
                         ORDER BY use_count ASC, created_at ASC
                         LIMIT ?2",
                    )
                    .map_err(|e| CoreError::Storage(e.to_string()))?;
                let ids = stmt
                    .query_map(params![item_type.as_str(), excess as i64], |r| r.get::<_, String>(0))
                    .map_err(|e| CoreError::Storage(e.to_string()))?;
                for id in ids.flatten() {
                    if !to_evict.contains(&id) {
                        to_evict.push(id);
                    }
                }
            }
        }

        // Delete per-category excess first so total count reflects remaining records
        let mut total_report = self.delete(&to_evict, secure_delete)?;

        // 2. Global total cap (unpinned & non-favorite evicted first by lowest use_count, oldest created_at)
        let total_count: usize = self
            .conn
            .query_row("SELECT COUNT(*) FROM items", [], |r| {
                r.get::<_, i64>(0).map(|v| v as usize)
            })
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        if total_count > policy.total_limit {
            let excess = total_count - policy.total_limit;
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id FROM items
                     WHERE pinned = 0 AND favorite = 0
                     ORDER BY use_count ASC, created_at ASC
                     LIMIT ?1",
                )
                .map_err(|e| CoreError::Storage(e.to_string()))?;
            let ids: Vec<String> = stmt
                .query_map(params![excess as i64], |r| r.get(0))
                .map_err(|e| CoreError::Storage(e.to_string()))?
                .filter_map(|r| r.ok())
                .collect();
            drop(stmt);

            let global_report = self.delete(&ids, secure_delete)?;
            total_report.deleted_ids.extend(global_report.deleted_ids);
            total_report.removed_blobs += global_report.removed_blobs;
            total_report.removed_thumbs += global_report.removed_thumbs;
        }

        Ok(total_report)
    }

    /// Rebuilds the entire FTS5 bigram index from stored records (TC-09).
    /// Stores offline OCR text inside an image item's `metadata_json` and indexes it into FTS5
    /// so screenshots are searchable by Chinese/English words inside them.
    pub fn update_item_ocr_text(&mut self, id: &str, ocr_text: &str) -> Result<bool> {
        let cleaned: String = ocr_text.trim().chars().take(8192).collect();
        if cleaned.is_empty() {
            return Ok(false);
        }
        let item = match self.get_by_id(id) {
            Ok(it) => it,
            Err(_) => return Ok(false),
        };
        if item.sensitive {
            return Ok(false);
        }

        let mut meta: serde_json::Value = serde_json::from_str(&item.metadata_json)
            .unwrap_or_else(|_| serde_json::json!({}));
        if let Some(obj) = meta.as_object_mut() {
            obj.insert("ocr_text".to_string(), serde_json::Value::String(cleaned.clone()));
        } else {
            meta = serde_json::json!({ "ocr_text": cleaned.clone() });
        }
        let meta_str = serde_json::to_string(&meta)?;

        let combined = format!(
            "{} {} {}",
            item.source_app.as_deref().unwrap_or(""),
            item.preview,
            cleaned
        );
        let tokenized = tokenize_for_index(&combined);

        let tx = self
            .conn
            .transaction()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        tx.execute(
            "UPDATE items SET metadata_json = ?1 WHERE id = ?2",
            params![meta_str, id],
        )
        .map_err(|e| CoreError::Storage(e.to_string()))?;
        tx.execute("DELETE FROM fts_items WHERE item_id = ?1", params![id])
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        if !tokenized.is_empty() {
            tx.execute(
                "INSERT INTO fts_items (item_id, content) VALUES (?1, ?2)",
                params![id, tokenized],
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        }
        tx.commit().map_err(|e| CoreError::Storage(e.to_string()))?;
        Ok(true)
    }

    pub fn rebuild_fts_index(&mut self, privacy: &PrivacyService) -> Result<usize> {
        let all = self.list(&ListQuery {
            limit: 100_000,
            ..Default::default()
        })?;

        let mut prepared: Vec<(String, String)> = Vec::new();
        for item in &all.items {
            if item.sensitive {
                continue;
            }
            let raw_text = match item.item_type {
                ItemType::Text | ItemType::Rich => self
                    .read_text_blob(item, privacy)
                    .unwrap_or_else(|_| item.preview.clone()),
                ItemType::Link => format!(
                    "{} {}",
                    item.link_url.as_deref().unwrap_or(""),
                    item.link_title.as_deref().unwrap_or("")
                ),
                ItemType::File => item
                    .files
                    .iter()
                    .map(|f| format!("{} {}", f.name, f.path))
                    .collect::<Vec<_>>()
                    .join(" "),
                ItemType::Image => {
                    let ocr = crate::smart::extract_ocr_text(&item.metadata_json)
                        .unwrap_or_default();
                    format!(
                        "{} {} {}",
                        item.source_app.as_deref().unwrap_or(""),
                        item.preview,
                        ocr
                    )
                }
            };
            let tokenized = tokenize_for_index(&raw_text);
            if !tokenized.is_empty() {
                prepared.push((item.id.clone(), tokenized));
            }
        }

        let tx = self
            .conn
            .transaction()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        tx.execute("DELETE FROM fts_items", [])
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        for (id, tokenized) in &prepared {
            tx.execute(
                "INSERT INTO fts_items (item_id, content) VALUES (?1, ?2)",
                params![id, tokenized],
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        }
        tx.commit().map_err(|e| CoreError::Storage(e.to_string()))?;
        let indexed_count = prepared.len();
        self.record_audit("rebuild_fts", None, &format!("{{\"count\":{indexed_count}}}"))?;
        Ok(indexed_count)
    }

    /// Exports non-sensitive history metadata as JSON to `exports/` (FR-002 / TC-12).
    pub fn export_json(&self, privacy: &PrivacyService) -> Result<PathBuf> {
        let page = self.list(&ListQuery {
            limit: 10_000,
            ..Default::default()
        })?;
        let safe_items: Vec<ClipboardItem> = page
            .items
            .into_iter()
            .map(|i| privacy.mask_item(i))
            .collect();
        let ts = Utc::now().format("%Y%m%d-%H%M%S");
        let dest = self.layout.exports_dir.join(format!("clipisland-export-{ts}.json"));
        fs::write(&dest, serde_json::to_string_pretty(&safe_items)?)?;
        Ok(dest)
    }

    /// Exports selected items (or all items if `ids` is None) as UTF-8 BOM CSV for Excel compatibility.
    pub fn export_csv(&self, ids: Option<&[String]>, privacy: &PrivacyService) -> Result<PathBuf> {
        let items = self.resolve_items_for_export(ids, privacy)?;
        let mut csv = String::from("\u{FEFF}id,type,source_app,created_at,use_count,pinned,favorite,sensitive,size_bytes,preview\r\n");
        for item in &items {
            let row = [
                csv_escape(&item.id),
                csv_escape(item.item_type.as_str()),
                csv_escape(item.source_app.as_deref().unwrap_or("")),
                item.created_at.to_string(),
                item.use_count.to_string(),
                if item.pinned { "1" } else { "0" }.to_string(),
                if item.favorite { "1" } else { "0" }.to_string(),
                if item.sensitive { "1" } else { "0" }.to_string(),
                item.size_bytes.to_string(),
                csv_escape(&item.preview),
            ];
            csv.push_str(&row.join(","));
            csv.push_str("\r\n");
        }
        let ts = Utc::now().format("%Y%m%d-%H%M%S");
        let dest = self.layout.exports_dir.join(format!("clipisland-export-{ts}.csv"));
        fs::write(&dest, csv.as_bytes())?;
        Ok(dest)
    }

    /// Exports image items into a timestamped PNG folder inside `exports/` (FR-002 / TC-12).
    pub fn export_images_bundle(
        &self,
        ids: Option<&[String]>,
        privacy: &PrivacyService,
    ) -> Result<(PathBuf, usize)> {
        let items = self.resolve_items_for_export(ids, privacy)?;
        let ts = Utc::now().format("%Y%m%d-%H%M%S");
        let bundle_dir = self.layout.exports_dir.join(format!("clipisland-images-{ts}"));
        fs::create_dir_all(&bundle_dir)?;

        let mut exported = 0usize;
        for (idx, item) in items.iter().filter(|i| i.item_type == ItemType::Image).enumerate() {
            if let Ok(png) = self.read_image_blob(item, privacy) {
                let filename = format!("{:03}_{}.png", idx + 1, &item.id[..8.min(item.id.len())]);
                fs::write(bundle_dir.join(filename), png)?;
                exported += 1;
            }
        }
        Ok((bundle_dir, exported))
    }

    /// Exports only the selected item IDs to JSON preserving selection order (FR-007).
    pub fn export_selected_json(
        &self,
        ids: &[String],
        privacy: &PrivacyService,
    ) -> Result<PathBuf> {
        let items = self.resolve_items_for_export(Some(ids), privacy)?;
        let ts = Utc::now().format("%Y%m%d-%H%M%S");
        let dest = self
            .layout
            .exports_dir
            .join(format!("clipisland-selected-{ts}.json"));
        fs::write(&dest, serde_json::to_string_pretty(&items)?)?;
        Ok(dest)
    }

    fn resolve_items_for_export(
        &self,
        ids: Option<&[String]>,
        privacy: &PrivacyService,
    ) -> Result<Vec<ClipboardItem>> {
        if let Some(id_list) = ids {
            let mut out = Vec::with_capacity(id_list.len());
            for id in id_list {
                if let Ok(item) = self.get_by_id(id) {
                    out.push(privacy.mask_item(item));
                }
            }
            Ok(out)
        } else {
            let page = self.list(&ListQuery {
                limit: 10_000,
                ..Default::default()
            })?;
            Ok(page.items.into_iter().map(|i| privacy.mask_item(i)).collect())
        }
    }

    /// Clears non-protected items of a specific category (FR-002).
    pub fn clear_by_type(
        &mut self,
        item_type: ItemType,
        secure_delete: bool,
    ) -> Result<PruneReport> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM items WHERE type = ?1 AND pinned = 0 AND favorite = 0")
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let ids: Vec<String> = stmt
            .query_map(params![item_type.as_str()], |r| r.get(0))
            .map_err(|e| CoreError::Storage(e.to_string()))?
            .filter_map(|r| r.ok())
            .collect();
        drop(stmt);
        self.delete(&ids, secure_delete)
    }

    /// Clears non-protected items older than `cutoff_ts_ms` (FR-002).
    pub fn clear_before(&mut self, cutoff_ts_ms: i64, secure_delete: bool) -> Result<PruneReport> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM items WHERE created_at < ?1 AND pinned = 0 AND favorite = 0")
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let ids: Vec<String> = stmt
            .query_map(params![cutoff_ts_ms], |r| r.get(0))
            .map_err(|e| CoreError::Storage(e.to_string()))?
            .filter_map(|r| r.ok())
            .collect();
        drop(stmt);
        self.delete(&ids, secure_delete)
    }

    fn build_clear_sql_parts(
        filter: &ClearFilter,
        apply_source: bool,
        apply_protection: bool,
    ) -> (&'static str, Vec<String>, Vec<rusqlite::types::Value>) {
        let mut conditions: Vec<String> = Vec::new();
        let mut sql_params: Vec<rusqlite::types::Value> = Vec::new();
        let mut fts_join = "";

        if let Some(ref kw) = filter.keyword {
            if let Some(fts_expr) = build_fts_query(kw) {
                fts_join = "INNER JOIN fts_items ON fts_items.item_id = items.id";
                sql_params.push(fts_expr.into());
                conditions.push(format!("fts_items.content MATCH ?{}", sql_params.len()));
            }
        }
        if let Some(from) = filter.from_ts_ms {
            sql_params.push(from.into());
            conditions.push(format!("items.created_at >= ?{}", sql_params.len()));
        }
        if let Some(to) = filter.to_ts_ms {
            sql_params.push(to.into());
            conditions.push(format!("items.created_at < ?{}", sql_params.len()));
        }
        match filter.type_filter {
            ClearTypeFilter::All => {}
            ClearTypeFilter::Text => {
                conditions.push("items.type IN ('text', 'rich')".into());
            }
            ClearTypeFilter::Image => {
                conditions.push("items.type = 'image'".into());
            }
            ClearTypeFilter::Link => {
                conditions.push("items.type = 'link'".into());
            }
            ClearTypeFilter::File => {
                conditions.push("items.type = 'file'".into());
            }
            ClearTypeFilter::Sensitive => {
                conditions.push("items.sensitive = 1".into());
            }
        }
        if apply_source {
            match &filter.source_filter {
                ClearSourceFilter::All => {}
                ClearSourceFilter::App(app_key) => {
                    sql_params.push(app_key.trim().to_ascii_lowercase().into());
                    conditions.push(format!(
                        "LOWER(COALESCE(TRIM(items.source_app), '')) = ?{}",
                        sql_params.len()
                    ));
                }
                ClearSourceFilter::Unknown => {
                    conditions.push("(items.source_app IS NULL OR TRIM(items.source_app) = '')".into());
                }
            }
        }
        if apply_protection && !filter.include_protected {
            conditions.push("items.pinned = 0 AND items.favorite = 0".into());
        }
        (fts_join, conditions, sql_params)
    }

    fn where_sql(conditions: &[String]) -> String {
        if conditions.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conditions.join(" AND "))
        }
    }

    /// Computes a dry-run preview of what `clear_by_filter` will delete, including
    /// protected item counts and whether the newest item is targeted.
    pub fn preview_clear(&self, filter: &ClearFilter) -> Result<ClearPreview> {
        let (fts_join, conds, params_vec) = Self::build_clear_sql_parts(filter, true, true);
        let where_clause = Self::where_sql(&conds);
        let sql = format!(
            "SELECT COUNT(*), COALESCE(SUM(items.size_bytes), 0)
             FROM items {fts_join} {where_clause}"
        );
        let (match_count, estimated_bytes): (usize, u64) = self
            .conn
            .query_row(
                &sql,
                rusqlite::params_from_iter(params_vec.iter()),
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?.max(0) as usize,
                        r.get::<_, i64>(1)?.max(0) as u64,
                    ))
                },
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        let protected_skipped = if filter.include_protected {
            0
        } else {
            let (p_join, mut p_conds, p_params) =
                Self::build_clear_sql_parts(filter, true, false);
            p_conds.push("(items.pinned = 1 OR items.favorite = 1)".into());
            let p_where = Self::where_sql(&p_conds);
            let p_sql = format!("SELECT COUNT(*) FROM items {p_join} {p_where}");
            self.conn
                .query_row(
                    &p_sql,
                    rusqlite::params_from_iter(p_params.iter()),
                    |r| Ok(r.get::<_, i64>(0)?.max(0) as usize),
                )
                .map_err(|e| CoreError::Storage(e.to_string()))?
        };

        let includes_latest = if match_count == 0 {
            false
        } else {
            let latest_id: Option<String> = self
                .conn
                .query_row(
                    "SELECT id FROM items ORDER BY created_at DESC, id DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| CoreError::Storage(e.to_string()))?;
            if let Some(lid) = latest_id {
                let (l_join, mut l_conds, mut l_params) =
                    Self::build_clear_sql_parts(filter, true, true);
                l_params.push(lid.into());
                l_conds.push(format!("items.id = ?{}", l_params.len()));
                let l_where = Self::where_sql(&l_conds);
                let l_sql = format!("SELECT COUNT(*) FROM items {l_join} {l_where}");
                let hit: i64 = self
                    .conn
                    .query_row(
                        &l_sql,
                        rusqlite::params_from_iter(l_params.iter()),
                        |r| r.get(0),
                    )
                    .map_err(|e| CoreError::Storage(e.to_string()))?;
                hit > 0
            } else {
                false
            }
        };

        Ok(ClearPreview {
            match_count,
            estimated_bytes,
            protected_skipped,
            includes_latest,
        })
    }

    /// Aggregates distinct source apps (case-insensitive) together with live counts and byte sizes
    /// matching the current `time × type × keyword × protection` filter (ignoring `source_filter`).
    pub fn list_source_app_stats(&self, filter: &ClearFilter) -> Result<Vec<SourceAppStat>> {
        use std::collections::HashMap;

        let mut map: HashMap<String, SourceAppStat> = HashMap::new();
        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT
                        LOWER(COALESCE(TRIM(source_app), '')) AS app_key,
                        MAX(CASE WHEN TRIM(COALESCE(source_app, '')) != '' THEN TRIM(source_app) END) AS display_app,
                        MAX(CASE WHEN TRIM(COALESCE(source_process_path, '')) != '' THEN TRIM(source_process_path) END) AS proc_path,
                        COUNT(*) AS total_cnt
                     FROM items
                     GROUP BY app_key",
                )
                .map_err(|e| CoreError::Storage(e.to_string()))?;
            let rows = stmt
                .query_map([], |r| {
                    let key: String = r.get(0)?;
                    let display: Option<String> = r.get(1)?;
                    let proc_path: Option<String> = r.get(2)?;
                    let total_cnt = r.get::<_, i64>(3)?.max(0) as usize;
                    Ok(SourceAppStat {
                        key,
                        source_app: display,
                        process_path: proc_path,
                        matched_count: 0,
                        matched_bytes: 0,
                        total_count: total_cnt,
                    })
                })
                .map_err(|e| CoreError::Storage(e.to_string()))?;
            for row in rows {
                let st = row.map_err(|e| CoreError::Storage(e.to_string()))?;
                map.insert(st.key.clone(), st);
            }
        }

        let (fts_join, conds, params_vec) = Self::build_clear_sql_parts(filter, false, true);
        let where_clause = Self::where_sql(&conds);
        let sql = format!(
            "SELECT
                LOWER(COALESCE(TRIM(items.source_app), '')) AS app_key,
                COUNT(*) AS matched_cnt,
                COALESCE(SUM(items.size_bytes), 0) AS matched_bytes
             FROM items {fts_join} {where_clause}
             GROUP BY app_key"
        );
        {
            let mut stmt = self
                .conn
                .prepare(&sql)
                .map_err(|e| CoreError::Storage(e.to_string()))?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(params_vec.iter()), |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?.max(0) as usize,
                        r.get::<_, i64>(2)?.max(0) as u64,
                    ))
                })
                .map_err(|e| CoreError::Storage(e.to_string()))?;
            for row in rows {
                let (key, cnt, bytes) = row.map_err(|e| CoreError::Storage(e.to_string()))?;
                if let Some(entry) = map.get_mut(&key) {
                    entry.matched_count = cnt;
                    entry.matched_bytes = bytes;
                }
            }
        }

        let mut list: Vec<SourceAppStat> = map.into_values().collect();
        list.sort_by(|a, b| {
            b.matched_count
                .cmp(&a.matched_count)
                .then_with(|| b.matched_bytes.cmp(&a.matched_bytes))
                .then_with(|| b.total_count.cmp(&a.total_count))
                .then_with(|| a.key.is_empty().cmp(&b.key.is_empty()))
                .then_with(|| a.key.cmp(&b.key))
        });
        Ok(list)
    }

    /// Executes a composable multi-dimensional clear, creating a silent backup snapshot before
    /// large deletions (>= 20 items) and checkpointing WAL afterward.
    pub fn clear_by_filter(
        &mut self,
        filter: &ClearFilter,
        secure_delete: bool,
    ) -> Result<ClearResult> {
        let preview = self.preview_clear(filter)?;
        if preview.match_count == 0 {
            return Ok(ClearResult {
                report: PruneReport::default(),
                estimated_bytes: 0,
                protected_skipped: preview.protected_skipped,
                cleared_latest: false,
                backup_created: false,
            });
        }

        let (fts_join, conds, params_vec) = Self::build_clear_sql_parts(filter, true, true);
        let where_clause = Self::where_sql(&conds);
        let sql = format!("SELECT items.id FROM items {fts_join} {where_clause}");
        let ids: Vec<String> = {
            let mut stmt = self
                .conn
                .prepare(&sql)
                .map_err(|e| CoreError::Storage(e.to_string()))?;
            let collected: Vec<String> = stmt
                .query_map(rusqlite::params_from_iter(params_vec.iter()), |r| r.get(0))
                .map_err(|e| CoreError::Storage(e.to_string()))?
                .filter_map(|r| r.ok())
                .collect();
            collected
        };

        let backup_created = if ids.len() >= 20 {
            self.create_backup().is_ok()
        } else {
            false
        };

        let report = self.delete(&ids, secure_delete)?;

        if report.deleted_ids.len() >= 20 {
            let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        }

        let type_tag = match filter.type_filter {
            ClearTypeFilter::All => "all",
            ClearTypeFilter::Text => "text",
            ClearTypeFilter::Image => "image",
            ClearTypeFilter::Link => "link",
            ClearTypeFilter::File => "file",
            ClearTypeFilter::Sensitive => "sensitive",
        };
        let has_source = !matches!(filter.source_filter, ClearSourceFilter::All);
        let has_time = filter.from_ts_ms.is_some() || filter.to_ts_ms.is_some();
        let _ = self.record_audit(
            "clear_by_filter",
            None,
            &format!(
                "{{\"count\":{},\"type\":\"{}\",\"has_time\":{},\"has_source\":{},\"include_protected\":{}}}",
                report.deleted_ids.len(),
                type_tag,
                has_time,
                has_source,
                filter.include_protected
            ),
        );

        Ok(ClearResult {
            report,
            estimated_bytes: preview.estimated_bytes,
            protected_skipped: preview.protected_skipped,
            cleared_latest: preview.includes_latest,
            backup_created,
        })
    }

    /// Enforces the disk thumbnail cache LRU limit (default 128 MB, FR-010).
    pub fn enforce_thumb_cache_limit(&self, max_bytes: u64) -> Result<usize> {
        let mut entries: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
        let mut total_size = 0u64;

        for entry in fs::read_dir(&self.layout.thumbs_dir)?.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Ok(meta) = entry.metadata() {
                    let len = meta.len();
                    let mtime = meta
                        .modified()
                        .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                    total_size = total_size.saturating_add(len);
                    entries.push((path, len, mtime));
                }
            }
        }

        if total_size <= max_bytes {
            return Ok(0);
        }

        // Oldest modified first (LRU eviction)
        entries.sort_by_key(|(_, _, mtime)| *mtime);
        let mut removed = 0usize;
        for (path, len, _) in entries {
            if total_size <= max_bytes {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                total_size = total_size.saturating_sub(len);
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Returns SQLite page-cache memory to the allocator (used after the UI has been idle).
    pub fn release_memory(&self) {
        let _ = self.conn.execute_batch("PRAGMA shrink_memory;");
    }

    /// Clears all cached thumbnails from disk (FR-010).
    pub fn clear_thumb_cache(&self) -> Result<usize> {
        let mut removed = 0usize;
        for entry in fs::read_dir(&self.layout.thumbs_dir)?.flatten() {
            let path = entry.path();
            if path.is_file() && fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Re-encrypts or decrypts all stored blobs and thumbnails when toggling `privacy.encrypt_db` (TC-11).
    pub fn migrate_encryption(
        &self,
        old_privacy: &PrivacyService,
        new_privacy: &PrivacyService,
    ) -> Result<usize> {
        let mut migrated = 0usize;
        let mut files_to_migrate: Vec<PathBuf> = Vec::new();

        collect_files_recursive(&self.layout.blobs_dir, &mut files_to_migrate)?;
        collect_files_recursive(&self.layout.thumbs_dir, &mut files_to_migrate)?;

        for path in files_to_migrate {
            let raw = fs::read(&path)?;
            let plain = old_privacy.decrypt_bytes(&raw)?;
            let next = new_privacy.encrypt_bytes(&plain)?;
            let tmp = path.with_extension("migrating");
            fs::write(&tmp, next)?;
            fs::rename(&tmp, &path)?;
            migrated += 1;
        }
        migrated += self.migrate_notes_encryption(old_privacy, new_privacy)?;
        self.record_audit(
            "migrate_encryption",
            None,
            &format!(
                "{{\"encrypted\":{},\"files\":{}}}",
                new_privacy.is_encryption_active(),
                migrated
            ),
        )?;
        Ok(migrated)
    }

    /// Restores a previously deleted item snapshot for Undo Delete support.
    pub fn restore_snapshot(
        &mut self,
        item: &ClipboardItem,
        text_bytes: Option<&[u8]>,
        rich_bytes: Option<&[u8]>,
        image_bytes: Option<&[u8]>,
        thumb_bytes: Option<&[u8]>,
        privacy: &PrivacyService,
    ) -> Result<()> {
        if let (Some(ref rel), Some(raw)) = (&item.text_ref, text_bytes) {
            let p = self.layout.blobs_dir.join(rel);
            if let Some(parent) = p.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(p, privacy.encrypt_bytes(raw)?)?;
        }
        if let (Some(ref rel), Some(raw)) = (&item.rich_ref, rich_bytes) {
            let p = self.layout.blobs_dir.join(rel);
            if let Some(parent) = p.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(p, privacy.encrypt_bytes(raw)?)?;
        }
        if let (Some(ref rel), Some(raw)) = (&item.image_ref, image_bytes) {
            let p = self.layout.blobs_dir.join(rel);
            if let Some(parent) = p.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(p, privacy.encrypt_bytes(raw)?)?;
        }
        if let (Some(ref rel), Some(raw)) = (&item.thumb_ref, thumb_bytes) {
            fs::write(self.layout.thumbs_dir.join(rel), privacy.encrypt_bytes(raw)?)?;
        }

        let tx = self
            .conn
            .transaction()
            .map_err(|e| CoreError::Storage(e.to_string()))?;

        tx.execute(
            "INSERT OR REPLACE INTO items (
                id, type, hash, preview, text_ref, image_ref, rich_ref, thumb_ref,
                link_url, link_title, source_app, window_title, created_at,
                last_used_at, use_count, pinned, favorite, sensitive, size_bytes, metadata_json,
                source_process_path
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                ?9, ?10, ?11, ?12, ?13,
                ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21
            )",
            params![
                item.id,
                item.item_type.as_str(),
                item.hash,
                item.preview,
                item.text_ref,
                item.image_ref,
                item.rich_ref,
                item.thumb_ref,
                item.link_url,
                item.link_title,
                item.source_app,
                item.window_title,
                item.created_at,
                item.last_used_at,
                item.use_count as i64,
                item.pinned as i32,
                item.favorite as i32,
                item.sensitive as i32,
                item.size_bytes as i64,
                item.metadata_json,
                item.source_process_path,
            ],
        )
        .map_err(|e| CoreError::Storage(e.to_string()))?;

        for f in &item.files {
            tx.execute(
                "INSERT INTO files (item_id, path, name, size, mtime, exists_flag)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![item.id, f.path, f.name, f.size as i64, f.mtime, f.exists as i32],
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        }

        if !item.sensitive {
            let searchable = match item.item_type {
                ItemType::Text | ItemType::Rich => text_bytes
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .unwrap_or_else(|| item.preview.clone()),
                ItemType::Link => format!(
                    "{} {}",
                    item.link_url.as_deref().unwrap_or(""),
                    item.link_title.as_deref().unwrap_or("")
                ),
                ItemType::File => item
                    .files
                    .iter()
                    .map(|f| format!("{} {}", f.name, f.path))
                    .collect::<Vec<_>>()
                    .join(" "),
                ItemType::Image => format!(
                    "{} {}",
                    item.source_app.as_deref().unwrap_or(""),
                    item.preview
                ),
            };
            let indexed = tokenize_for_index(&searchable);
            if !indexed.is_empty() {
                tx.execute(
                    "INSERT INTO fts_items (item_id, content) VALUES (?1, ?2)",
                    params![item.id, indexed],
                )
                .map_err(|e| CoreError::Storage(e.to_string()))?;
            }
        }

        tx.commit().map_err(|e| CoreError::Storage(e.to_string()))?;
        self.record_audit("undo_delete", Some(&item.id), "{}")?;
        Ok(())
    }

    pub fn database_stats(&self) -> Result<(usize, u64)> {
        let count: usize = self
            .conn
            .query_row("SELECT COUNT(*) FROM items", [], |r| {
                r.get::<_, i64>(0).map(|v| v as usize)
            })
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let db_size = fs::metadata(&self.layout.db_path).map(|m| m.len()).unwrap_or(0);
        Ok((count, db_size))
    }

    pub fn storage_dirs(&self) -> (PathBuf, PathBuf) {
        (self.layout.blobs_dir.clone(), self.layout.thumbs_dir.clone())
    }

    pub fn stats(&self) -> Result<(usize, u64, u64, u64)> {
        let (count, db_size) = self.database_stats()?;
        let blob_size = dir_size_bytes(&self.layout.blobs_dir);
        let thumb_size = dir_size_bytes(&self.layout.thumbs_dir);
        Ok((count, db_size, blob_size, thumb_size))
    }

    pub fn add_day_tag(&self, day_key: &str, tag: &str, now_ms: i64) -> Result<bool> {
        let clean: String = tag.trim().chars().take(24).collect();
        if clean.is_empty() || crate::calendar::parse_day_key(day_key).is_none() {
            return Ok(false);
        }
        let changed = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO day_tags (day_key, tag, created_at) VALUES (?1, ?2, ?3)",
                params![day_key, clean, now_ms],
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        Ok(changed > 0)
    }

    pub fn remove_day_tag(&self, day_key: &str, tag: &str) -> Result<bool> {
        let clean = tag.trim();
        if clean.is_empty() {
            return Ok(false);
        }
        let changed = self
            .conn
            .execute(
                "DELETE FROM day_tags WHERE day_key = ?1 AND tag = ?2",
                params![day_key, clean],
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        Ok(changed > 0)
    }

    /// Toggles a day tag; returns `true` if the tag is now attached, `false` if removed.
    pub fn toggle_day_tag(&self, day_key: &str, tag: &str, now_ms: i64) -> Result<bool> {
        if self.remove_day_tag(day_key, tag)? {
            return Ok(false);
        }
        self.add_day_tag(day_key, tag, now_ms)
    }

    pub fn list_day_tags(&self, day_key: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT tag FROM day_tags WHERE day_key = ?1 ORDER BY rowid ASC")
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let rows = stmt
            .query_map(params![day_key], |r| r.get::<_, String>(0))
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| CoreError::Storage(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn list_day_tags_in_range(
        &self,
        from_key: &str,
        to_key: &str,
    ) -> Result<std::collections::HashMap<String, Vec<String>>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT day_key, tag FROM day_tags
                 WHERE day_key >= ?1 AND day_key <= ?2
                 ORDER BY day_key ASC, rowid ASC",
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let rows = stmt
            .query_map(params![from_key, to_key], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let mut map: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        for r in rows {
            let (k, t) = r.map_err(|e| CoreError::Storage(e.to_string()))?;
            map.entry(k).or_default().push(t);
        }
        Ok(map)
    }

    /// Aggregates clipboard counts and day tags across all 42 cells of a calendar month grid.
    pub fn calendar_month_summaries(
        &self,
        year: i32,
        month: u32,
    ) -> Result<std::collections::HashMap<String, crate::calendar::CalendarDaySummary>> {
        let (start_ms, end_ms, from_key, to_key) =
            crate::calendar::local_month_grid_bounds_ms(year, month);
        let mut stmt = self
            .conn
            .prepare(
                "SELECT created_at, type, favorite
                 FROM items
                 WHERE created_at >= ?1 AND created_at < ?2",
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let rows_iter = stmt
            .query_map(params![start_ms, end_ms], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    ItemType::from_db(&r.get::<_, String>(1)?),
                    r.get::<_, i32>(2)? != 0,
                ))
            })
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let mut rows = Vec::new();
        for r in rows_iter {
            rows.push(r.map_err(|e| CoreError::Storage(e.to_string()))?);
        }
        let tags_by_day = self.list_day_tags_in_range(&from_key, &to_key)?;
        Ok(crate::calendar::assemble_month_summaries(&rows, tags_by_day))
    }

    /// Builds a complete 24-hour context digest (buckets, narrative, highlights, tags) for one local day.
    pub fn calendar_day_digest(
        &self,
        year: i32,
        month: u32,
        day: u32,
    ) -> Result<crate::calendar::DayContextDigest> {
        let (start_ms, end_ms) = crate::calendar::local_day_bounds_ms(year, month, day);
        let day_key = crate::calendar::format_day_key(year, month, day);
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, type, hash, preview, text_ref, image_ref, rich_ref, thumb_ref,
                        link_url, link_title, source_app, window_title, created_at, last_used_at,
                        use_count, pinned, favorite, sensitive, size_bytes, metadata_json,
                        source_process_path
                 FROM items
                 WHERE created_at >= ?1 AND created_at < ?2
                 ORDER BY created_at DESC",
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let rows = stmt
            .query_map(params![start_ms, end_ms], row_to_item)
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let mut items = Vec::new();
        for r in rows {
            items.push(r.map_err(|e| CoreError::Storage(e.to_string()))?);
        }
        let tags = self.list_day_tags(&day_key)?;
        Ok(crate::calendar::assemble_day_digest(
            year, month, day, &items, tags,
        ))
    }

    fn record_audit(&self, action: &str, item_id: Option<&str>, detail_json: &str) -> Result<()> {
        let ts = Utc::now().timestamp_millis();
        self.conn
            .execute(
                "INSERT INTO audit (ts, action, item_id, detail_json) VALUES (?1, ?2, ?3, ?4)",
                params![ts, action, item_id, detail_json],
            )
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        Ok(())
    }
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn collect_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            collect_files_recursive(&path, out)?;
        } else if kind.is_file() {
            if path.extension().is_some_and(|ext| ext == "migrating") {
                // The authoritative file remains intact until the final rename.
                fs::remove_file(path)?;
            } else {
                out.push(path);
            }
        }
    }
    Ok(())
}

fn row_to_item(r: &rusqlite::Row<'_>) -> rusqlite::Result<ClipboardItem> {
    Ok(ClipboardItem {
        id: r.get(0)?,
        item_type: ItemType::from_db(&r.get::<_, String>(1)?),
        hash: r.get(2)?,
        preview: r.get(3)?,
        text_ref: r.get(4)?,
        image_ref: r.get(5)?,
        rich_ref: r.get(6)?,
        thumb_ref: r.get(7)?,
        link_url: r.get(8)?,
        link_title: r.get(9)?,
        source_app: r.get(10)?,
        source_process_path: r.get(20)?,
        window_title: r.get(11)?,
        created_at: r.get(12)?,
        last_used_at: r.get(13)?,
        use_count: r.get::<_, i64>(14)? as u64,
        pinned: r.get::<_, i32>(15)? != 0,
        favorite: r.get::<_, i32>(16)? != 0,
        sensitive: r.get::<_, i32>(17)? != 0,
        size_bytes: r.get::<_, i64>(18)? as usize,
        metadata_json: r.get(19)?,
        files: Vec::new(),
    })
}

fn merge_dedup_metadata_json(
    prev_json: &str,
    incoming_json: &str,
    existing_primary: Option<&str>,
    incoming_app: Option<&str>,
) -> String {
    let mut base: serde_json::Value =
        serde_json::from_str(prev_json).unwrap_or_else(|_| serde_json::json!({}));
    if !base.is_object() {
        base = serde_json::json!({});
    }
    let inc: serde_json::Value =
        serde_json::from_str(incoming_json).unwrap_or_else(|_| serde_json::json!({}));

    if let Some(obj) = base.as_object_mut() {
        // 1. Merge unique source apps (up to 6) preserving encounter order
        let mut sources: Vec<String> = obj
            .get("sources")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(str::trim))
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        for candidate in [existing_primary, incoming_app].into_iter().flatten() {
            let trimmed = candidate.trim();
            if !trimmed.is_empty()
                && !sources.iter().any(|s| s.eq_ignore_ascii_case(trimmed))
                && sources.len() < 6
            {
                sources.push(trimmed.to_string());
            }
        }
        if !sources.is_empty() {
            obj.insert("sources".to_string(), serde_json::json!(sources));
        }

        // 2. Keep whichever format_manifest has richer format detail
        let prev_fmt_len = obj
            .get("formats")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        if let Some(inc_fmts) = inc.get("formats").and_then(|v| v.as_array()) {
            if inc_fmts.len() > prev_fmt_len {
                obj.insert(
                    "formats".to_string(),
                    serde_json::Value::Array(inc_fmts.clone()),
                );
            }
        }
    }

    serde_json::to_string(&base).unwrap_or_else(|_| prev_json.to_string())
}

