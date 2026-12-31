pub mod calendar;
pub mod config;
pub mod desktop_zones;
pub mod diagnostics;
pub mod file_search;
pub mod markdown;
pub mod model;
pub mod normalizer;
pub mod notes;
pub mod notifications;
pub mod pinyin_initials;
pub mod popup_blocker;
pub mod preview;
pub mod privacy;
pub mod search;
pub mod shelf;
pub mod smart;
pub mod storage;
pub mod trigger;
pub mod traffic;
pub mod updater;
pub mod widgets; // desktop cards model

use crate::config::{AppConfig, HistoryConfig};
use crate::diagnostics::DiagnosticLogger;
use crate::model::{
    CaptureContext, CaptureDiagEntry, CaptureDiagOutcome, CaptureReliabilitySummary,
    ClipboardFormatEntry, ClipboardItem, ClipboardPayload, CoreError, ItemType, ListQuery,
    NormalizedItem, Page, PerfSnapshot, PruneReport, Result, RuntimeState,
};
use crate::normalizer::DefaultNormalizer;
use crate::preview::{
    build_file_preview, build_link_preview, build_text_preview, FilePreview, ImagePreview,
    LinkPreview, TextPreview,
};
use crate::privacy::{KeyProtector, PrivacyService};
use crate::smart::{encode_white_bg_jpeg, extract_format_manifest};
use crate::storage::{SqliteStorage, StorageLayout};
use chrono::Utc;
use image::GenericImageView;
use std::collections::VecDeque;
use std::path::PathBuf;

pub const CAPTURE_DIAG_RING_CAP: usize = 100;

/// A single authorized capture. The worker needs neither a database connection nor the master key.
pub struct CapturePlan {
    context: CaptureContext,
    history: HistoryConfig,
    privacy: PrivacyService,
    generation: u64,
}

pub struct PreparedCapture {
    item: NormalizedItem,
    generation: u64,
}

impl CapturePlan {
    pub fn source_app(&self) -> Option<&str> {
        self.context.source_app.as_deref()
    }

    pub fn prepare(self, payload: ClipboardPayload) -> Result<Option<PreparedCapture>> {
        self.prepare_with_manifest(payload, Vec::new())
    }

    pub fn prepare_with_manifest(
        self,
        mut payload: ClipboardPayload,
        format_manifest: Vec<ClipboardFormatEntry>,
    ) -> Result<Option<PreparedCapture>> {
        payload.context = self.context;
        if payload.captured_at_ms == 0 {
            payload.captured_at_ms = Utc::now().timestamp_millis();
        }
        let sensitive = payload
            .plain_text
            .as_deref()
            .is_some_and(|text| self.privacy.detect_sensitive_text(text));
        Ok(DefaultNormalizer::new(self.history)
            .to_item_with_manifest(payload, sensitive, format_manifest)?
            .map(|item| PreparedCapture {
                item,
                generation: self.generation,
            }))
    }
}

struct DeletedSnapshot {
    item: ClipboardItem,
    text_bytes: Option<Vec<u8>>,
    rich_bytes: Option<Vec<u8>>,
    image_bytes: Option<Vec<u8>>,
    thumb_bytes: Option<Vec<u8>>,
}

/// High-level coordinator combining clipboard normalization, privacy policy, SQLite/FTS5 storage,
/// pruning, preview loading, undo support, and runtime diagnostics.
pub struct ClipIslandEngine {
    config: AppConfig,
    config_path: PathBuf,
    capture_generation: u64,
    privacy: PrivacyService,
    storage: SqliteStorage,
    logger: DiagnosticLogger,
    state: RuntimeState,
    last_deleted: Option<DeletedSnapshot>,
    capture_diag_ring: VecDeque<CaptureDiagEntry>,
    last_search_ms: u64,
    last_trigger_ms: u64,
}

impl ClipIslandEngine {
    pub fn open(mut config: AppConfig, protector: &dyn KeyProtector) -> Result<Self> {
        config.normalize();
        let data_dir = config.resolve_data_dir();
        let layout = StorageLayout::new(data_dir.clone());
        let config_path = data_dir.join("config.json");

        let logger = DiagnosticLogger::new(&layout.logs_dir);
        let mut privacy = PrivacyService::new(config.privacy.clone());
        privacy.init_encryption(&layout.key_path, protector)?;

        let storage = SqliteStorage::open(layout)?;
        // A crash may leave a mix of encrypted and plain files. The last atomically
        // saved config determines which state to restore before serving any content.
        let pending = storage.layout().db_dir.join("migration.pending");
        if pending.try_exists()? {
            let mut enabled = config.privacy.clone();
            enabled.encrypt_db = true;
            let mut reader = PrivacyService::new(enabled);
            reader.init_encryption(&storage.layout().key_path, protector)?;
            storage.migrate_encryption(&reader, &privacy)?;
            std::fs::remove_file(pending)?;
        }
        Self::migrate_sticky_notes(&storage, &privacy, &logger, &mut config, &config_path);
        let (count, db_size) = storage.database_stats()?;

        let state = RuntimeState {
            paused: false,
            recording_excluded: false,
            fullscreen_detected: false,
            index_rebuilding: false,
            low_power: config.performance.low_power,
            encrypted: privacy.is_encryption_active(),
            db_size,
            item_count: count,
            last_error_code: None,
        };

        logger.info("engine_started", None);

        Ok(Self {
            config,
            config_path,
            capture_generation: 0,
            privacy,
            storage,
            logger,
            state,
            last_deleted: None,
            capture_diag_ring: VecDeque::with_capacity(CAPTURE_DIAG_RING_CAP),
            last_search_ms: 0,
            last_trigger_ms: 0,
        })
    }

    pub fn config(&self) -> &AppConfig {
        &self.config
    }

    pub fn update_config(
        &mut self,
        mut next: AppConfig,
        protector: &dyn KeyProtector,
    ) -> Result<()> {
        next.normalize();
        if let Err(err) = notes::sync_sticky_widgets(
            &self.storage,
            &self.privacy,
            &mut next.desktop_widgets,
            Some(&self.config.desktop_widgets),
            chrono::Utc::now().timestamp_millis(),
        ) {
            self.logger.warn("notes_sync_failed", Some(&err.to_string()));
        }
        let encryption_changed = self.config.privacy.encrypt_db != next.privacy.encrypt_db;
        if encryption_changed {
            let mut next_privacy = PrivacyService::new(next.privacy.clone());
            next_privacy.init_encryption(&self.storage.layout().key_path, protector)?;
            let pending = self.storage.layout().db_dir.join("migration.pending");
            std::fs::write(&pending, b"1")?;
            let reader = if next.privacy.encrypt_db { &next_privacy } else { &self.privacy };
            if let Err(error) = self.storage.migrate_encryption(reader, &next_privacy)
                .and_then(|_| next.save(&self.config_path))
            {
                if self.storage.migrate_encryption(reader, &self.privacy).is_ok() {
                    let _ = std::fs::remove_file(pending);
                }
                return Err(error);
            }
            let _ = std::fs::remove_file(pending);
            self.privacy = next_privacy;
        } else {
            next.save(&self.config_path)?;
            self.privacy.update_config(next.privacy.clone());
        }
        self.capture_generation += 1;
        self.state.low_power = next.performance.low_power;
        self.state.encrypted = self.privacy.is_encryption_active();
        self.config = next;
        let _ = self
            .storage
            .prune(&self.config.history, self.config.privacy.secure_delete_temp);
        self.refresh_counts();
        Ok(())
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.capture_generation += 1;
        self.state.paused = paused;
        self.logger
            .info(if paused { "recording_paused" } else { "recording_resumed" }, None);
    }

    pub fn is_paused(&self) -> bool {
        self.state.paused
    }

    pub fn set_fullscreen_detected(&mut self, detected: bool) {
        self.state.fullscreen_detected = detected;
    }

    pub fn record_trigger_latency(&mut self, ms: u64) {
        self.last_trigger_ms = ms;
    }

    pub fn record_error(&mut self, code: &str) {
        self.state.last_error_code = Some(code.to_string());
        self.logger.warn("runtime_error", Some(code));
    }

    fn push_capture_diag(&mut self, entry: CaptureDiagEntry) {
        if self.capture_diag_ring.len() >= CAPTURE_DIAG_RING_CAP {
            self.capture_diag_ring.pop_front();
        }
        self.capture_diag_ring.push_back(entry);
    }

    pub fn record_capture_diag(
        &mut self,
        outcome: CaptureDiagOutcome,
        source_app: Option<String>,
        format_count: usize,
    ) {
        self.push_capture_diag(CaptureDiagEntry {
            ts_ms: Utc::now().timestamp_millis(),
            outcome,
            item_type: None,
            source_app,
            format_count,
            bytes: 0,
        });
    }

    pub fn capture_diagnostics(&self) -> &VecDeque<CaptureDiagEntry> {
        &self.capture_diag_ring
    }

    pub fn capture_reliability_summary(&self) -> CaptureReliabilitySummary {
        let mut s = CaptureReliabilitySummary {
            total_events: self.capture_diag_ring.len(),
            ..Default::default()
        };
        for ev in &self.capture_diag_ring {
            match ev.outcome {
                CaptureDiagOutcome::Recorded => s.recorded += 1,
                CaptureDiagOutcome::DedupMerged => s.dedup_merged += 1,
                CaptureDiagOutcome::SkippedPrivacyExcluded => s.privacy_excluded += 1,
                CaptureDiagOutcome::ClipboardBusy | CaptureDiagOutcome::DecodeFailed => {
                    s.failures += 1;
                }
                _ => s.skipped_other += 1,
            }
        }
        s
    }

    /// Processes an incoming OS clipboard capture through privacy filter -> normalizer ->
    /// 30s/cross-app dedup -> SQLite+Blob upsert -> category/global pruning -> thumb cache LRU limit.
    pub fn ingest(&mut self, payload: ClipboardPayload) -> Result<Option<ClipboardItem>> {
        let src = payload.context.source_app.clone();
        let Some(plan) = self.plan_capture(payload.context.clone()) else {
            return Ok(None);
        };
        match plan.prepare(payload) {
            Ok(Some(capture)) => self.commit_capture(capture),
            Ok(None) => {
                self.record_capture_diag(CaptureDiagOutcome::SkippedEmpty, src, 0);
                Ok(None)
            }
            Err(err) => {
                let outcome = match err {
                    CoreError::InvalidArgument(_) => CaptureDiagOutcome::SkippedOversize,
                    _ => CaptureDiagOutcome::DecodeFailed,
                };
                self.record_capture_diag(outcome, src, 0);
                Err(err)
            }
        }
    }

    pub fn plan_capture(&mut self, context: CaptureContext) -> Option<CapturePlan> {
        if self.state.paused {
            self.record_capture_diag(
                CaptureDiagOutcome::SkippedPaused,
                context.source_app.clone(),
                0,
            );
            return None;
        }
        self.state.recording_excluded = !self.privacy.should_record(&context);
        if self.state.recording_excluded {
            self.logger.info("capture_excluded_by_privacy", None);
            self.record_capture_diag(
                CaptureDiagOutcome::SkippedPrivacyExcluded,
                context.source_app.clone(),
                0,
            );
            return None;
        }
        Some(CapturePlan {
            context,
            history: self.config.history.clone(),
            privacy: PrivacyService::new(self.config.privacy.clone()),
            generation: self.capture_generation,
        })
    }

    pub fn capture_is_current(&self, plan: &CapturePlan) -> bool {
        !self.state.paused && self.capture_generation == plan.generation
    }

    pub fn commit_capture(&mut self, capture: PreparedCapture) -> Result<Option<ClipboardItem>> {
        if self.state.paused || self.capture_generation != capture.generation {
            return Ok(None);
        }
        let norm = capture.item;
        let has_thumb = norm.image_thumb_png.is_some();
        let format_count = extract_format_manifest(&norm.metadata_json).len().max(1);
        let ts_ms = norm.created_at;
        let item_type = norm.item_type;
        let bytes = norm.size_bytes;
        let src_app = norm.source_app.clone();
        let (item, deduped) = self
            .storage
            .upsert(norm, &self.config.history, &self.privacy)?;

        self.push_capture_diag(CaptureDiagEntry {
            ts_ms,
            outcome: if deduped {
                CaptureDiagOutcome::DedupMerged
            } else {
                CaptureDiagOutcome::Recorded
            },
            item_type: Some(item_type),
            source_app: src_app,
            format_count,
            bytes,
        });

        let _ = self
            .storage
            .prune(&self.config.history, self.config.privacy.secure_delete_temp)?;
        if has_thumb {
            let _ = self
                .storage
                .enforce_thumb_cache_limit(self.config.performance.thumb_cache_max_bytes);
        }
        self.refresh_counts();
        Ok(Some(self.privacy.mask_item(item)))
    }

    pub fn count_broken_file_items(&self) -> usize {
        self.storage.count_broken_file_items().unwrap_or(0)
    }

    pub fn clean_broken_file_items(&mut self) -> Result<PruneReport> {
        let report = self
            .storage
            .delete_broken_file_items(self.config.privacy.secure_delete_temp)?;
        self.refresh_counts();
        Ok(report)
    }

    pub fn list(&mut self, query: &ListQuery) -> Result<Page<ClipboardItem>> {
        let mut page = self.storage.list(query)?;
        self.last_search_ms = page.query_ms;
        page.items = page
            .items
            .into_iter()
            .map(|item| self.privacy.mask_item(item))
            .collect();
        Ok(page)
    }

    pub fn get_raw_item(&self, id: &str) -> Result<ClipboardItem> {
        self.storage.get_by_id(id)
    }

    pub fn set_pinned(&self, id: &str, pinned: bool) -> Result<()> {
        self.storage.set_pinned(id, pinned)
    }

    pub fn set_favorite(&self, id: &str, favorite: bool) -> Result<()> {
        self.storage
            .set_favorite(id, favorite, self.config.history.favorite_limit)
    }

    pub fn mark_used(&self, id: &str) -> Result<()> {
        self.storage.mark_used(id, Utc::now().timestamp_millis())
    }

    pub fn delete(&mut self, ids: &[String]) -> Result<PruneReport> {
        let report = self
            .storage
            .delete(ids, self.config.privacy.secure_delete_temp)?;
        self.refresh_counts();
        Ok(report)
    }

    /// Deletes a single item while keeping a recoverable in-memory snapshot for Undo Delete.
    pub fn delete_with_undo(&mut self, id: &str) -> Result<PruneReport> {
        let item = self.storage.get_by_id(id)?;
        let text_bytes = if item.text_ref.is_some() {
            self.storage
                .read_text_blob(&item, &self.privacy)
                .ok()
                .map(|s| s.into_bytes())
        } else {
            None
        };
        let rich_bytes = if item.rich_ref.is_some() {
            self.storage
                .read_rich_blob(&item, &self.privacy)
                .ok()
                .flatten()
                .map(|(_, body)| body.into_bytes())
        } else {
            None
        };
        let image_bytes = if item.image_ref.is_some() {
            self.storage.read_image_blob(&item, &self.privacy).ok()
        } else {
            None
        };
        let thumb_bytes = if item.thumb_ref.is_some() {
            self.storage
                .read_thumb_blob(&item, &self.privacy)
                .ok()
                .flatten()
        } else {
            None
        };

        self.last_deleted = Some(DeletedSnapshot {
            item,
            text_bytes,
            rich_bytes,
            image_bytes,
            thumb_bytes,
        });
        self.delete(&[id.to_string()])
    }

    pub fn can_undo_delete(&self) -> bool {
        self.last_deleted.is_some()
    }

    pub fn undo_last_delete(&mut self) -> Result<Option<String>> {
        let Some(snap) = self.last_deleted.take() else {
            return Ok(None);
        };
        let id = snap.item.id.clone();
        self.storage.restore_snapshot(
            &snap.item,
            snap.text_bytes.as_deref(),
            snap.rich_bytes.as_deref(),
            snap.image_bytes.as_deref(),
            snap.thumb_bytes.as_deref(),
            &self.privacy,
        )?;
        self.refresh_counts();
        Ok(Some(id))
    }

    /// Joins multiple selected items into one text block in exact selection order (FR-007).
    pub fn batch_join_text(&self, ids: &[String]) -> Result<String> {
        let mut parts = Vec::with_capacity(ids.len());
        for id in ids {
            let item = self.storage.get_by_id(id)?;
            let piece = match item.item_type {
                ItemType::Text | ItemType::Rich => self.storage.read_text_blob(&item, &self.privacy)?,
                ItemType::Link => item.link_url.unwrap_or(item.preview),
                ItemType::File => item
                    .files
                    .iter()
                    .map(|f| f.path.as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
                ItemType::Image => item.preview,
            };
            parts.push(piece);
        }
        Ok(parts.join("\n"))
    }

    pub fn clear_all(&mut self, include_protected: bool) -> Result<PruneReport> {
        let report = self
            .storage
            .clear_all(include_protected, self.config.privacy.secure_delete_temp)?;
        self.refresh_counts();
        Ok(report)
    }

    pub fn clear_by_type(&mut self, item_type: ItemType) -> Result<PruneReport> {
        let report = self
            .storage
            .clear_by_type(item_type, self.config.privacy.secure_delete_temp)?;
        self.refresh_counts();
        Ok(report)
    }

    pub fn clear_before(&mut self, cutoff_ts_ms: i64) -> Result<PruneReport> {
        let report = self
            .storage
            .clear_before(cutoff_ts_ms, self.config.privacy.secure_delete_temp)?;
        self.refresh_counts();
        Ok(report)
    }

    pub fn preview_clear(&self, filter: &crate::model::ClearFilter) -> Result<crate::model::ClearPreview> {
        self.storage.preview_clear(filter)
    }

    pub fn list_source_app_stats(
        &self,
        filter: &crate::model::ClearFilter,
    ) -> Result<Vec<crate::model::SourceAppStat>> {
        self.storage.list_source_app_stats(filter)
    }

    pub fn clear_by_filter(
        &mut self,
        filter: &crate::model::ClearFilter,
    ) -> Result<crate::model::ClearResult> {
        let result = self
            .storage
            .clear_by_filter(filter, self.config.privacy.secure_delete_temp)?;
        self.refresh_counts();
        Ok(result)
    }

    pub fn clear_thumb_cache(&self) -> Result<usize> {
        self.storage.clear_thumb_cache()
    }

    /// Releases cache memory that is cheap to rebuild (called when the island has been idle).
    pub fn release_idle_memory(&self) {
        self.storage.release_memory();
    }

    pub fn update_item_ocr_text(&mut self, id: &str, ocr_text: &str) -> Result<bool> {
        self.storage.update_item_ocr_text(id, ocr_text)
    }

    pub fn preview_text(&self, id: &str) -> Result<TextPreview> {
        let item = self.storage.get_by_id(id)?;
        let full = self.storage.read_text_blob(&item, &self.privacy)?;
        Ok(build_text_preview(
            &full,
            self.config.performance.preview_text_max_bytes,
        ))
    }

    pub fn preview_image(&self, id: &str) -> Result<ImagePreview> {
        let item = self.storage.get_by_id(id)?;
        let png_bytes = self.storage.read_image_blob(&item, &self.privacy)?;
        let img = image::load_from_memory(&png_bytes)
            .map_err(|e| crate::model::CoreError::Image(e.to_string()))?;
        let (width, height) = img.dimensions();
        Ok(ImagePreview {
            size_bytes: png_bytes.len(),
            png_bytes,
            width,
            height,
            format: "PNG".into(),
        })
    }

    pub fn preview_link(&self, id: &str) -> Result<LinkPreview> {
        let item = self.storage.get_by_id(id)?;
        build_link_preview(&item)
    }

    pub fn preview_files(&self, id: &str) -> Result<FilePreview> {
        let item = self.storage.get_by_id(id)?;
        Ok(build_file_preview(&item))
    }

    pub fn read_copy_text(&self, id: &str) -> Result<String> {
        let item = self.storage.get_by_id(id)?;
        self.storage.read_text_blob(&item, &self.privacy)
    }

    pub fn read_copy_rich(&self, id: &str) -> Result<Option<(String, String)>> {
        let item = self.storage.get_by_id(id)?;
        self.storage.read_rich_blob(&item, &self.privacy)
    }

    pub fn read_copy_image_png(&self, id: &str) -> Result<Vec<u8>> {
        let item = self.storage.get_by_id(id)?;
        self.storage.read_image_blob(&item, &self.privacy)
    }

    pub fn read_thumb_png(&self, id: &str) -> Result<Option<Vec<u8>>> {
        let item = self.storage.get_by_id(id)?;
        self.storage.read_thumb_blob(&item, &self.privacy)
    }

    pub fn save_image_to_exports(&self, id: &str) -> Result<PathBuf> {
        let png = self.read_copy_image_png(id)?;
        let ts = Utc::now().format("%Y%m%d-%H%M%S");
        let short_id = &id[..8.min(id.len())];
        let dest = self
            .storage
            .layout()
            .exports_dir
            .join(format!("clipisland-img-{ts}-{short_id}.png"));
        std::fs::write(&dest, png)?;
        Ok(dest)
    }

    pub fn save_image_jpeg_to_exports(
        &self,
        id: &str,
        quality: u8,
        max_edge: Option<u32>,
    ) -> Result<PathBuf> {
        let png = self.read_copy_image_png(id)?;
        let jpg = encode_white_bg_jpeg(&png, quality, max_edge)?;
        let ts = Utc::now().format("%Y%m%d-%H%M%S");
        let short_id = &id[..8.min(id.len())];
        let dest = self
            .storage
            .layout()
            .exports_dir
            .join(format!("clipisland-img-{ts}-{short_id}.jpg"));
        std::fs::write(&dest, jpg)?;
        Ok(dest)
    }

    pub fn add_day_tag(&self, day_key: &str, tag: &str) -> Result<bool> {
        self.storage
            .add_day_tag(day_key, tag, Utc::now().timestamp_millis())
    }

    pub fn remove_day_tag(&self, day_key: &str, tag: &str) -> Result<bool> {
        self.storage.remove_day_tag(day_key, tag)
    }

    pub fn toggle_day_tag(&self, day_key: &str, tag: &str) -> Result<bool> {
        self.storage
            .toggle_day_tag(day_key, tag, Utc::now().timestamp_millis())
    }

    pub fn list_day_tags(&self, day_key: &str) -> Result<Vec<String>> {
        self.storage.list_day_tags(day_key)
    }

    pub fn calendar_month_summaries(
        &self,
        year: i32,
        month: u32,
    ) -> Result<std::collections::HashMap<String, crate::calendar::CalendarDaySummary>> {
        self.storage.calendar_month_summaries(year, month)
    }

    pub fn calendar_day_digest(
        &self,
        year: i32,
        month: u32,
        day: u32,
    ) -> Result<crate::calendar::DayContextDigest> {
        let mut digest = self.storage.calendar_day_digest(year, month, day)?;
        if self.config.privacy.mask_by_default {
            for h in &mut digest.highlights {
                if h.snippet.trim().is_empty() {
                    h.snippet = "剪贴板记录".into();
                }
            }
        }
        Ok(digest)
    }

    pub fn build_nightly_digest_for_day(
        &self,
        year: i32,
        month: u32,
        day: u32,
    ) -> Result<crate::calendar::NightlyDigestNotification> {
        let digest = self.calendar_day_digest(year, month, day)?;
        Ok(crate::calendar::build_nightly_digest_notification(&digest))
    }

    // ---------------------------------------------------------------------------------------
    // 便签 (notes)
    // ---------------------------------------------------------------------------------------

    /// One-time (idempotent) startup migration: every Sticky Note card without `note_id` gets a
    /// note in SQLite. The pre-migration config is copied to `config.pre-notes.json` first so
    /// the user can roll back. Also purges recycle-bin notes older than 30 days.
    fn migrate_sticky_notes(
        storage: &SqliteStorage,
        privacy: &PrivacyService,
        logger: &DiagnosticLogger,
        config: &mut AppConfig,
        config_path: &std::path::Path,
    ) {
        let now = Utc::now().timestamp_millis();
        let needs_migration = config
            .desktop_widgets
            .widgets
            .iter()
            .any(|w| w.kind.is_sticky_note() && w.note_id.is_empty());
        if needs_migration && config_path.is_file() {
            let backup = config_path.with_file_name("config.pre-notes.json");
            if !backup.exists() {
                if let Err(err) = std::fs::copy(config_path, &backup) {
                    logger.warn("notes_config_backup_failed", Some(&err.to_string()));
                    return;
                }
            }
        }
        match notes::sync_sticky_widgets(storage, privacy, &mut config.desktop_widgets, None, now) {
            Ok(true) => {
                if let Err(err) = config.save(config_path) {
                    logger.warn("notes_migration_save_failed", Some(&err.to_string()));
                }
            }
            Ok(false) => {}
            Err(err) => logger.warn("notes_migration_failed", Some(&err.to_string())),
        }
        if let Err(err) = storage.purge_note_trash(now) {
            logger.warn("notes_purge_failed", Some(&err.to_string()));
        }
    }

    /// Lists notes for the Notes page (`Trash` lists the recycle bin) filtered by `query`.
    pub fn list_notes(&self, filter: notes::NoteFilter, query: &str) -> Result<Vec<notes::Note>> {
        let raw = self
            .storage
            .list_notes_raw(filter == notes::NoteFilter::Trash, &self.privacy)?;
        Ok(notes::filter_notes(raw, filter, query))
    }

    pub fn note_counts(&self) -> Result<notes::NoteCounts> {
        let active = self.storage.list_notes_raw(false, &self.privacy)?;
        let trash = self.storage.list_notes_raw(true, &self.privacy)?.len();
        let open_todo_items = active
            .iter()
            .map(|n| {
                let (done, total) = n.todo_counts();
                total.saturating_sub(done)
            })
            .sum();
        Ok(notes::NoteCounts {
            all: active.len(),
            open_todos: active.iter().filter(|n| n.has_open_todo()).count(),
            open_todo_items,
            trash,
        })
    }

    /// Lists all unfinished checklist items across active notes, high-priority (`!`) first.
    pub fn list_open_todos(&self, query: &str) -> Result<Vec<notes::TodoAggregateItem>> {
        let active = self.storage.list_notes_raw(false, &self.privacy)?;
        Ok(notes::collect_open_todos(&active, query))
    }

    /// Toggles checked state of checklist line `line_idx` inside `note_id`, returning the updated note.
    pub fn toggle_note_todo_checked(&mut self, note_id: &str, line_idx: usize) -> Result<notes::Note> {
        let note = self
            .get_note(note_id)?
            .ok_or_else(|| CoreError::NotFound(note_id.to_string()))?;
        let next_body = notes::toggle_todo_checked_line(&note.body, line_idx)
            .ok_or_else(|| CoreError::InvalidArgument("target line is not a checklist item".into()))?;
        self.save_note_content(note_id, None, &next_body)?;
        self.get_note(note_id)?
            .ok_or_else(|| CoreError::NotFound(note_id.to_string()))
    }

    /// Toggles `!` high-priority marker of checklist line `line_idx` inside `note_id`, returning the updated note.
    pub fn toggle_note_todo_priority(&mut self, note_id: &str, line_idx: usize) -> Result<notes::Note> {
        let note = self
            .get_note(note_id)?
            .ok_or_else(|| CoreError::NotFound(note_id.to_string()))?;
        let next_body = notes::toggle_todo_priority_line(&note.body, line_idx)
            .ok_or_else(|| CoreError::InvalidArgument("target line is not a checklist item".into()))?;
        self.save_note_content(note_id, None, &next_body)?;
        self.get_note(note_id)?
            .ok_or_else(|| CoreError::NotFound(note_id.to_string()))
    }

    pub fn list_note_versions(&self, note_id: &str) -> Result<Vec<notes::NoteVersion>> {
        self.storage.list_note_versions(note_id, &self.privacy)
    }

    pub fn restore_note_version(&mut self, note_id: &str, version_id: &str) -> Result<notes::Note> {
        let now = Utc::now().timestamp_millis();
        self.storage
            .restore_note_version(note_id, version_id, &self.privacy, now)
    }

    pub fn export_note_markdown(&self, note_id: &str) -> Result<PathBuf> {
        self.storage.export_note_markdown(note_id, &self.privacy)
    }

    pub fn export_all_notes_zip(&self) -> Result<(PathBuf, usize)> {
        self.storage.export_all_notes_zip(&self.privacy)
    }

    pub fn get_note(&self, id: &str) -> Result<Option<notes::Note>> {
        self.storage.get_note(id, &self.privacy)
    }

    pub fn create_note(
        &mut self,
        title: &str,
        body: &str,
        source_clipboard_id: Option<&str>,
    ) -> Result<notes::Note> {
        let body = notes::checked_note_body(body)?;
        let note = notes::Note::new(title, &body, source_clipboard_id, Utc::now().timestamp_millis());
        self.storage.insert_note(&note, &self.privacy)?;
        Ok(note)
    }

    /// Saves note content (title `None` keeps the current title or syncs a leading `# Heading`).
    /// Linked desktop cards are refreshed by the caller through a config update.
    pub fn save_note_content(&mut self, id: &str, title: Option<&str>, body: &str) -> Result<()> {
        let now = Utc::now().timestamp_millis();
        if !self.storage.update_note_content(id, title, body, &self.privacy, now)? {
            return Err(CoreError::NotFound(id.to_string()));
        }
        Ok(())
    }

    /// Live debounced autosave without churning historical version snapshots.
    pub fn save_note_content_live(&mut self, id: &str, title: Option<&str>, body: &str) -> Result<()> {
        let now = Utc::now().timestamp_millis();
        if !self
            .storage
            .update_note_content_live(id, title, body, &self.privacy, now)?
        {
            return Err(CoreError::NotFound(id.to_string()));
        }
        Ok(())
    }

    /// Appends text on a new line to an existing note and returns the updated note.
    pub fn append_to_note(&mut self, id: &str, text: &str) -> Result<notes::Note> {
        let note = self.get_note(id)?.ok_or_else(|| CoreError::NotFound(id.to_string()))?;
        let body = notes::append_text(&note.body, text);
        if body == note.body {
            return Err(CoreError::InvalidArgument("没有可追加的内容".into()));
        }
        self.save_note_content(id, None, &body)?;
        self.get_note(id)?.ok_or_else(|| CoreError::NotFound(id.to_string()))
    }

    pub fn latest_note_id(&self) -> Result<Option<String>> {
        self.storage.latest_note_id()
    }

    /// Detach cards before trashing. A stale card can otherwise restore the note on restart.
    /// A failed database write leaves the original note accessible in the library.
    pub fn trash_note_and_detach(&mut self, id: &str, protector: &dyn KeyProtector) -> Result<bool> {
        if !self.config.desktop_widgets.widgets.iter()
            .any(|w| w.kind.is_sticky_note() && w.note_id == id)
        {
            return self.trash_note(id);
        }
        let original = self.config.clone();
        let mut next = original.clone();
        next.desktop_widgets.widgets.retain(|w| !(w.kind.is_sticky_note() && w.note_id == id));
        self.update_config(next, protector)?;
        let result = self.trash_note(id);
        if !matches!(result, Ok(true)) {
            self.update_config(original, protector)?;
        }
        result
    }

    /// Moves a note into the recycle bin (kept 30 days).
    pub fn trash_note(&mut self, id: &str) -> Result<bool> {
        self.storage.set_note_deleted(id, Some(Utc::now().timestamp_millis()))
    }

    pub fn restore_note(&mut self, id: &str) -> Result<bool> {
        self.storage.set_note_deleted(id, None)
    }

    pub fn toggle_note_pinned(&mut self, id: &str) -> Result<Option<bool>> {
        self.storage.toggle_note_pinned(id)
    }

    pub fn delete_note_forever(&mut self, id: &str) -> Result<bool> {
        self.storage.delete_note_forever(id)
    }

    pub fn empty_note_trash(&mut self) -> Result<usize> {
        self.storage.empty_note_trash()
    }

    pub fn purge_note_trash(&mut self) -> Result<usize> {
        self.storage.purge_note_trash(Utc::now().timestamp_millis())
    }

    pub fn create_backup(&self) -> Result<PathBuf> {
        self.storage.create_backup()
    }

    pub fn rebuild_index(&mut self) -> Result<usize> {
        self.state.index_rebuilding = true;
        let res = self.storage.rebuild_fts_index(&self.privacy);
        self.state.index_rebuilding = false;
        res
    }

    pub fn export_json(&self) -> Result<PathBuf> {
        self.storage.export_json(&self.privacy)
    }

    pub fn export_selected_json(&self, ids: &[String]) -> Result<PathBuf> {
        self.storage.export_selected_json(ids, &self.privacy)
    }

    pub fn export_csv(&self, ids: Option<&[String]>) -> Result<PathBuf> {
        self.storage.export_csv(ids, &self.privacy)
    }

    pub fn export_images_bundle(&self, ids: Option<&[String]>) -> Result<(PathBuf, usize)> {
        self.storage.export_images_bundle(ids, &self.privacy)
    }

    pub fn runtime_state(&self) -> &RuntimeState {
        &self.state
    }

    pub fn perf_snapshot(&self, working_set_bytes: u64, handle_count: u32) -> PerfSnapshot {
        let (item_count, db_size_bytes, blob_size_bytes, thumb_cache_bytes) =
            self.storage.stats().unwrap_or((0, 0, 0, 0));
        PerfSnapshot {
            working_set_bytes,
            handle_count,
            db_size_bytes,
            blob_size_bytes,
            thumb_cache_bytes,
            item_count,
            last_search_ms: self.last_search_ms,
            last_trigger_ms: self.last_trigger_ms,
        }
    }

    /// O(1) non-blocking performance snapshot for UI thread (skips recursive directory walks).
    pub fn perf_snapshot_fast(
        &self,
        working_set_bytes: u64,
        handle_count: u32,
        cached_blob_bytes: u64,
        cached_thumb_bytes: u64,
    ) -> PerfSnapshot {
        let (item_count, db_size_bytes) = self.storage.database_stats().unwrap_or((0, 0));
        PerfSnapshot {
            working_set_bytes,
            handle_count,
            db_size_bytes,
            blob_size_bytes: cached_blob_bytes,
            thumb_cache_bytes: cached_thumb_bytes,
            item_count,
            last_search_ms: self.last_search_ms,
            last_trigger_ms: self.last_trigger_ms,
        }
    }

    pub fn storage_dirs(&self) -> (PathBuf, PathBuf) {
        self.storage.storage_dirs()
    }

    pub fn log_path(&self) -> &std::path::Path {
        self.logger.log_path()
    }

    fn refresh_counts(&mut self) {
        if let Ok((count, db_size)) = self.storage.database_stats() {
            self.state.item_count = count;
            self.state.db_size = db_size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CaptureContext, ItemType};
    use crate::privacy::PlainKeyProtector;
    use image::{ImageBuffer, Rgba};
    use std::io::Cursor;
    use tempfile::tempdir;

    fn sample_png_bytes(w: u32, h: u32, seed: u8) -> Vec<u8> {
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_fn(w, h, |x, y| Rgba([((x as u8).wrapping_add(seed)), y as u8, 128, 255]));
        let mut buf = Vec::new();
        img.write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        buf
    }

    fn test_engine(dir: &std::path::Path) -> ClipIslandEngine {
        let mut cfg = AppConfig::default();
        cfg.data_dir = Some(dir.to_path_buf());
        ClipIslandEngine::open(cfg, &PlainKeyProtector).unwrap()
    }

    #[test]
    fn pause_invalidates_pending_work_even_after_resume() {
        let dir = tempdir().unwrap();
        let mut engine = test_engine(dir.path());
        let plan = engine.plan_capture(CaptureContext::default()).unwrap();
        engine.set_paused(true);
        assert!(engine.plan_capture(CaptureContext::default()).is_none());
        engine.set_paused(false);
        let capture = plan.prepare(ClipboardPayload {
            plain_text: Some("pending".into()), ..Default::default()
        }).unwrap().unwrap();
        assert!(engine.commit_capture(capture).unwrap().is_none());
        assert_eq!(engine.list(&ListQuery::default()).unwrap().total, 0);
    }

    #[test]
    fn tc01_dedup_within_30s_and_chinese_2char_search() {
        let dir = tempdir().unwrap();
        let mut engine = test_engine(dir.path());

        let p1 = ClipboardPayload {
            plain_text: Some("增值税电子发票开票信息：星海智研".into()),
            captured_at_ms: 1_700_000_000_000,
            ..Default::default()
        };
        let p2 = ClipboardPayload {
            plain_text: Some("增值税电子发票开票信息：星海智研".into()),
            captured_at_ms: 1_700_000_010_000, // +10s
            ..Default::default()
        };
        let i1 = engine.ingest(p1).unwrap().unwrap();
        let i2 = engine.ingest(p2).unwrap().unwrap();
        assert_eq!(i1.id, i2.id);
        assert_eq!(i2.use_count, 1);

        // Search 2-char Chinese "发票"
        let page = engine
            .list(&ListQuery {
                keyword: Some("发票".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0].id, i1.id);
    }

    #[test]
    fn tc_limits_preserve_favorites_and_enforce_category_caps() {
        let dir = tempdir().unwrap();
        let mut cfg = AppConfig::default();
        cfg.data_dir = Some(dir.path().to_path_buf());
        cfg.history.total_limit = 20;
        cfg.history.image_limit = 5;
        let mut engine = ClipIslandEngine::open(cfg, &PlainKeyProtector).unwrap();

        // Insert 1 favorite text first
        let fav = engine
            .ingest(ClipboardPayload {
                plain_text: Some("重要收藏文案".into()),
                captured_at_ms: 1_000,
                ..Default::default()
            })
            .unwrap()
            .unwrap();
        engine.set_favorite(&fav.id, true).unwrap();

        // Insert 8 distinct images -> image cap 5 should keep only 5
        for i in 0..8u8 {
            engine
                .ingest(ClipboardPayload {
                    image_bytes: Some(sample_png_bytes(16, 16, i)),
                    captured_at_ms: 2_000 + (i as i64) * 40_000,
                    ..Default::default()
                })
                .unwrap();
        }
        let img_page = engine
            .list(&ListQuery {
                item_type: Some(ItemType::Image),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(img_page.total, 5);

        // Insert 30 texts -> total cap 20, favorite must survive!
        for i in 0..30 {
            engine
                .ingest(ClipboardPayload {
                    plain_text: Some(format!("批量文本记录 #{i}")),
                    captured_at_ms: 500_000 + (i as i64) * 40_000,
                    ..Default::default()
                })
                .unwrap();
        }
        let all = engine.list(&ListQuery::default()).unwrap();
        assert_eq!(all.total, 20);
        assert!(engine.get_raw_item(&fav.id).is_ok());
    }

    #[test]
    fn tc06_excluded_password_manager_and_no_plaintext_in_logs() {
        let dir = tempdir().unwrap();
        let mut engine = test_engine(dir.path());

        let blocked = engine
            .ingest(ClipboardPayload {
                plain_text: Some("MySuperSecretPass123!".into()),
                context: CaptureContext {
                    source_app: Some("1Password.exe".into()),
                    ..Default::default()
                },
                captured_at_ms: 10_000,
                ..Default::default()
            })
            .unwrap();
        assert!(blocked.is_none());

        let log_content = std::fs::read_to_string(engine.log_path()).unwrap_or_default();
        assert!(!log_content.contains("MySuperSecretPass123!"));
    }

    #[test]
    fn tc10_corrupted_db_recovers_from_backup() {
        let dir = tempdir().unwrap();
        let mut engine = test_engine(dir.path());
        engine
            .ingest(ClipboardPayload {
                plain_text: Some("崩溃恢复测试数据".into()),
                captured_at_ms: 10_000,
                ..Default::default()
            })
            .unwrap();
        engine.create_backup().unwrap();
        drop(engine);

        // Corrupt db/clip.db on disk
        std::fs::write(dir.path().join("db/clip.db"), b"CORRUPTED_GARBAGE_BYTES").unwrap();

        // Reopen -> should recover from backup cleanly
        let mut recovered = test_engine(dir.path());
        let page = recovered.list(&ListQuery::default()).unwrap();
        assert_eq!(page.total, 1);
        assert!(page.items[0].preview.contains("崩溃恢复测试数据"));
    }

    #[test]
    fn recovery_preserves_original_if_snapshot_lost_its_blob() {
        let dir = tempdir().unwrap();
        let mut engine = test_engine(dir.path());
        let item = engine.ingest(ClipboardPayload {
            plain_text: Some("example".into()), ..Default::default()
        }).unwrap().unwrap();
        engine.create_backup().unwrap();
        engine.delete(&[item.id]).unwrap();
        drop(engine);
        let db = dir.path().join("db/clip.db");
        let original = b"DAMAGED_TEST_DATABASE";
        std::fs::write(&db, original).unwrap();
        assert!(SqliteStorage::open(StorageLayout::new(dir.path().to_owned())).is_err());
        assert_eq!(std::fs::read(db).unwrap(), original);
    }

    #[test]
    fn non_database_io_errors_do_not_trigger_recovery() {
        let dir = tempdir().unwrap();
        let layout = StorageLayout::new(dir.path().to_owned());
        layout.ensure_dirs().unwrap();
        std::fs::create_dir(&layout.db_path).unwrap();
        assert!(SqliteStorage::open(layout.clone()).is_err());
        assert!(layout.db_path.is_dir());
        assert_eq!(std::fs::read_dir(layout.backups_dir).unwrap().count(), 0);
    }

    #[test]
    fn tc09_rebuild_fts_index_keeps_chinese_and_english_searchable() {
        let dir = tempdir().unwrap();
        let mut engine = test_engine(dir.path());
        engine
            .ingest(ClipboardPayload {
                plain_text: Some("季度财务报销清单 Fluent2".into()),
                captured_at_ms: 10_000,
                ..Default::default()
            })
            .unwrap();
        let rebuilt = engine.rebuild_index().unwrap();
        assert_eq!(rebuilt, 1);

        let page = engine
            .list(&ListQuery {
                keyword: Some("报销".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(page.total, 1);
    }

    #[test]
    fn interrupted_migration_restores_last_saved_setting_on_open() {
        let dir = tempdir().unwrap();
        let mut engine = test_engine(dir.path());
        let item = engine.ingest(ClipboardPayload {
            plain_text: Some("migration example".into()), ..Default::default()
        }).unwrap().unwrap();
        let mut cfg = engine.config().clone();
        cfg.privacy.encrypt_db = true;
        engine.update_config(cfg, &PlainKeyProtector).unwrap();
        drop(engine);
        // Simulate a crash after converting a blob but before saving the new config.
        std::fs::write(dir.path().join("db/migration.pending"), b"1").unwrap();
        let reopened = test_engine(dir.path());
        assert_eq!(reopened.read_copy_text(&item.id).unwrap(), "migration example");
        assert!(!dir.path().join("db/migration.pending").exists());
        let path = dir.path().join("blobs").join(item.text_ref.unwrap());
        assert_eq!(std::fs::read(path).unwrap(), b"migration example");
    }

    #[test]
    fn tc11_encryption_toggle_migrates_existing_blobs_both_ways() {
        let dir = tempdir().unwrap();
        let mut engine = test_engine(dir.path());
        let item = engine
            .ingest(ClipboardPayload {
                plain_text: Some("机密项目预算方案 2026".into()),
                captured_at_ms: 20_000,
                ..Default::default()
            })
            .unwrap()
            .unwrap();

        // Enable encryption -> blob on disk must be encrypted (starts with CIE1), still readable via engine
        let mut cfg_enc = engine.config().clone();
        cfg_enc.privacy.encrypt_db = true;
        engine.update_config(cfg_enc, &PlainKeyProtector).unwrap();
        assert!(engine.runtime_state().encrypted);
        let blob_path = dir.path().join("blobs").join(item.text_ref.as_ref().unwrap());
        let raw_on_disk = std::fs::read(&blob_path).unwrap();
        assert!(raw_on_disk.starts_with(b"CIE1"));
        assert_eq!(engine.read_copy_text(&item.id).unwrap(), "机密项目预算方案 2026");

        // Disable encryption -> migrates back cleanly to plaintext
        let mut cfg_plain = engine.config().clone();
        cfg_plain.privacy.encrypt_db = false;
        engine.update_config(cfg_plain, &PlainKeyProtector).unwrap();
        assert!(!engine.runtime_state().encrypted);
        let raw_after = std::fs::read(&blob_path).unwrap();
        assert_eq!(raw_after, "机密项目预算方案 2026".as_bytes());
    }

    #[test]
    fn tc12_csv_image_bundle_export_batch_order_and_undo_delete() {
        let dir = tempdir().unwrap();
        let mut engine = test_engine(dir.path());

        let t1 = engine
            .ingest(ClipboardPayload {
                plain_text: Some("第一段文案".into()),
                captured_at_ms: 10_000,
                ..Default::default()
            })
            .unwrap()
            .unwrap();
        let t2 = engine
            .ingest(ClipboardPayload {
                plain_text: Some("第二段文案".into()),
                captured_at_ms: 60_000,
                ..Default::default()
            })
            .unwrap()
            .unwrap();
        let _img = engine
            .ingest(ClipboardPayload {
                image_bytes: Some(sample_png_bytes(24, 24, 9)),
                captured_at_ms: 110_000,
                ..Default::default()
            })
            .unwrap()
            .unwrap();

        // FR-007 batch copy order follows selection order [t2, t1]
        let joined = engine.batch_join_text(&[t2.id.clone(), t1.id.clone()]).unwrap();
        assert_eq!(joined, "第二段文案\n第一段文案");

        // CSV & image bundle export
        let csv_path = engine.export_csv(None).unwrap();
        let csv_text = std::fs::read_to_string(&csv_path).unwrap();
        assert!(csv_text.contains("第一段文案"));
        let (img_dir, img_count) = engine.export_images_bundle(None).unwrap();
        assert_eq!(img_count, 1);
        assert!(img_dir.exists());

        // Delete with undo -> disappears then restores cleanly including FTS search
        engine.delete_with_undo(&t1.id).unwrap();
        assert!(engine.get_raw_item(&t1.id).is_err());
        assert!(engine.can_undo_delete());
        let restored_id = engine.undo_last_delete().unwrap();
        assert_eq!(restored_id.as_deref(), Some(t1.id.as_str()));
        let found = engine
            .list(&ListQuery {
                keyword: Some("第一".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(found.total, 1);
    }

    #[test]
    fn search_1000_items_completes_well_under_300ms() {
        let dir = tempdir().unwrap();
        let mut cfg = AppConfig::default();
        cfg.data_dir = Some(dir.path().to_path_buf());
        cfg.history.total_limit = 1000;
        let mut engine = ClipIslandEngine::open(cfg, &PlainKeyProtector).unwrap();

        for i in 0..1000 {
            let text = if i == 777 {
                "特殊目标：2026 年度增值税发票归档编号 INV-777".to_string()
            } else {
                format!("常规剪贴板记录条目 #{i} 用于性能基准验证")
            };
            engine
                .ingest(ClipboardPayload {
                    plain_text: Some(text),
                    captured_at_ms: 1_000_000 + (i as i64) * 40_000,
                    ..Default::default()
                })
                .unwrap();
        }

        let page = engine
            .list(&ListQuery {
                keyword: Some("发票".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(page.total, 1);
        assert!(
            page.query_ms <= 300,
            "FTS5 search took {}ms (> 300ms budget)",
            page.query_ms
        );
    }

    #[test]
    fn image_ocr_text_is_indexed_and_survives_fts_rebuild() {
        let dir = tempdir().unwrap();
        let mut engine = test_engine(dir.path());
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(16, 16, image::Rgba([255, 255, 255, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let item = engine
            .ingest(ClipboardPayload {
                image_bytes: Some(png),
                ..Default::default()
            })
            .unwrap()
            .unwrap();

        assert!(engine
            .update_item_ocr_text(&item.id, "电子增值税发票 Figma 设计稿")
            .unwrap());

        let found = engine
            .list(&ListQuery {
                keyword: Some("发票".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(found.total, 1);
        assert_eq!(found.items[0].id, item.id);
        assert_eq!(
            crate::smart::extract_ocr_text(&found.items[0].metadata_json).as_deref(),
            Some("电子增值税发票 Figma 设计稿")
        );

        engine.rebuild_index().unwrap();
        let found_after_rebuild = engine
            .list(&ListQuery {
                keyword: Some("Figma".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(found_after_rebuild.total, 1);
    }

    #[test]
    fn clear_by_filter_combines_time_type_source_and_preserves_protected() {
        use crate::model::{
            CaptureContext, ClearFilter, ClearSourceFilter, ClearTimePreset, ClearTypeFilter,
        };

        let dir = tempdir().unwrap();
        let mut engine = test_engine(dir.path());
        const DAY_MS: i64 = 86_400_000;
        let now = 1_760_000_000_000i64;
        let midnight = now - 4 * 3_600_000;

        // 1. Plain text from Chrome (10 days ago, unprotected)
        let old_chrome_text = engine
            .ingest(ClipboardPayload {
                plain_text: Some("old chrome plain text".into()),
                captured_at_ms: now - 10 * DAY_MS,
                context: CaptureContext {
                    source_app: Some("chrome.exe".into()),
                    process_path: Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe".into()),
                    ..Default::default()
                },
                ..Default::default()
            })
            .unwrap()
            .unwrap();
        assert_eq!(
            old_chrome_text.source_process_path.as_deref(),
            Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe")
        );

        // 2. Rich text from CHROME.EXE (uppercase, 12 days ago -> grouped with chrome.exe & matched by ClearTypeFilter::Text)
        let old_chrome_rich = engine
            .ingest(ClipboardPayload {
                plain_text: Some("old chrome rich text".into()),
                html: Some("<b>old chrome rich text</b>".into()),
                captured_at_ms: now - 12 * DAY_MS,
                context: CaptureContext {
                    source_app: Some("CHROME.EXE".into()),
                    ..Default::default()
                },
                ..Default::default()
            })
            .unwrap()
            .unwrap();
        assert_eq!(old_chrome_rich.item_type, ItemType::Rich);

        // 3. Link from Chrome (15 days ago, pinned -> must be skipped by default)
        let pinned_link = engine
            .ingest(ClipboardPayload {
                plain_text: Some("https://icons.kubai.design/".into()),
                captured_at_ms: now - 15 * DAY_MS,
                context: CaptureContext {
                    source_app: Some("chrome.exe".into()),
                    ..Default::default()
                },
                ..Default::default()
            })
            .unwrap()
            .unwrap();
        engine.set_pinned(&pinned_link.id, true).unwrap();

        // 4. Recent item from WeChat (10 min ago, latest item)
        let recent_wechat = engine
            .ingest(ClipboardPayload {
                plain_text: Some("recent wechat message".into()),
                captured_at_ms: now - 600_000,
                context: CaptureContext {
                    source_app: Some("WeChat.exe".into()),
                    process_path: Some(r"C:\Program Files\Tencent\WeChat\WeChat.exe".into()),
                    ..Default::default()
                },
                ..Default::default()
            })
            .unwrap()
            .unwrap();

        // 5. Unknown source item (2 days ago)
        let _unknown_item = engine
            .ingest(ClipboardPayload {
                plain_text: Some("unknown source snippet".into()),
                captured_at_ms: now - 2 * DAY_MS,
                ..Default::default()
            })
            .unwrap()
            .unwrap();

        // Check source stats under `OlderThan7Days + Text`:
        // Chrome has 2 matched (plain + rich) and inherits stored process_path; WeChat & Unknown have 0 matched.
        let (from_7d, to_7d) = ClearTimePreset::OlderThan7Days.to_bounds(now, midnight);
        let text_7d_filter = ClearFilter {
            from_ts_ms: from_7d,
            to_ts_ms: to_7d,
            type_filter: ClearTypeFilter::Text,
            source_filter: ClearSourceFilter::All,
            keyword: None,
            include_protected: false,
        };
        let stats = engine.list_source_app_stats(&text_7d_filter).unwrap();
        assert_eq!(stats.len(), 3); // chrome.exe (merged case-insensitively), wechat.exe, ""
        assert_eq!(stats[0].key, "chrome.exe");
        assert_eq!(stats[0].matched_count, 2);
        assert_eq!(stats[0].total_count, 3);
        assert_eq!(
            stats[0].process_path.as_deref(),
            Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe")
        );

        // Preview OlderThan7Days + All + Chrome: 2 unprotected matched, 1 pinned skipped, latest NOT included
        let chrome_7d_all = ClearFilter {
            from_ts_ms: from_7d,
            to_ts_ms: to_7d,
            type_filter: ClearTypeFilter::All,
            source_filter: ClearSourceFilter::App("chrome.exe".into()),
            keyword: None,
            include_protected: false,
        };
        let preview = engine.preview_clear(&chrome_7d_all).unwrap();
        assert_eq!(preview.match_count, 2);
        assert_eq!(preview.protected_skipped, 1);
        assert!(!preview.includes_latest);

        // Execute and verify pinned_link + recent_wechat + unknown_item remain
        let res = engine.clear_by_filter(&chrome_7d_all).unwrap();
        assert_eq!(res.report.deleted_ids.len(), 2);
        assert_eq!(res.protected_skipped, 1);
        assert!(!res.cleared_latest);
        assert!(engine.get_raw_item(&pinned_link.id).is_ok());
        assert!(engine.get_raw_item(&recent_wechat.id).is_ok());

        // LastHour targets recent_wechat and sets includes_latest = true
        let (from_1h, to_1h) = ClearTimePreset::LastHour.to_bounds(now, midnight);
        let last_hour_filter = ClearFilter {
            from_ts_ms: from_1h,
            to_ts_ms: to_1h,
            ..Default::default()
        };
        let p_latest = engine.preview_clear(&last_hour_filter).unwrap();
        assert_eq!(p_latest.match_count, 1);
        assert!(p_latest.includes_latest);
        let r_latest = engine.clear_by_filter(&last_hour_filter).unwrap();
        assert!(r_latest.cleared_latest);

        // Unknown source filter clears only the unknown item
        let unknown_filter = ClearFilter {
            source_filter: ClearSourceFilter::Unknown,
            ..Default::default()
        };
        let r_unknown = engine.clear_by_filter(&unknown_filter).unwrap();
        assert_eq!(r_unknown.report.deleted_ids.len(), 1);
        assert_eq!(engine.list(&ListQuery::default()).unwrap().total, 1); // only pinned_link left
    }

    #[test]
    fn phase1_format_manifest_cross_app_merge_diagnostics_and_broken_files() {
        use crate::smart::{extract_format_manifest, extract_merged_sources};

        let dir = tempdir().unwrap();
        let mut engine = test_engine(dir.path());
        let base_ts = 1_760_000_000_000i64;

        // 1. Copy HTML+Text in Chrome -> format_manifest & initial source recorded
        let item1 = engine
            .ingest(ClipboardPayload {
                plain_text: Some("hello phase1".into()),
                html: Some("<b>hello phase1</b>".into()),
                context: CaptureContext {
                    source_app: Some("chrome.exe".into()),
                    ..Default::default()
                },
                captured_at_ms: base_ts,
                ..Default::default()
            })
            .unwrap()
            .unwrap();
        let fmts = extract_format_manifest(&item1.metadata_json);
        assert!(fmts.iter().any(|f| f.name == "HTML Format"));
        assert!(fmts.iter().any(|f| f.name == "CF_UNICODETEXT"));

        // 2. Copy identical text 2 minutes later from Code.exe -> cross-app session merges sources!
        let item2 = engine
            .ingest(ClipboardPayload {
                plain_text: Some("hello phase1".into()),
                context: CaptureContext {
                    source_app: Some("Code.exe".into()),
                    ..Default::default()
                },
                captured_at_ms: base_ts + 120_000,
                ..Default::default()
            })
            .unwrap()
            .unwrap();
        assert_eq!(item2.id, item1.id);
        let merged_sources =
            extract_merged_sources(&item2.metadata_json, item2.source_app.as_deref());
        assert_eq!(merged_sources, vec!["chrome.exe", "Code.exe"]);

        // 3. Excluded password manager increments privacy_excluded in capture_reliability_summary
        let excluded = engine
            .ingest(ClipboardPayload {
                plain_text: Some("top-secret".into()),
                context: CaptureContext {
                    source_app: Some("1Password.exe".into()),
                    ..Default::default()
                },
                captured_at_ms: base_ts + 121_000,
                ..Default::default()
            })
            .unwrap();
        assert!(excluded.is_none());
        let summary = engine.capture_reliability_summary();
        assert_eq!(summary.total_events, 3);
        assert_eq!(summary.recorded, 1);
        assert_eq!(summary.dedup_merged, 1);
        assert_eq!(summary.privacy_excluded, 1);

        // 4. Live file liveness & broken file cleanup (preserving pinned items)
        let f_temp = dir.path().join("ephemeral.txt");
        let f_pinned = dir.path().join("pinned_gone.txt");
        std::fs::write(&f_temp, b"abc").unwrap();
        std::fs::write(&f_pinned, b"xyz").unwrap();

        let fi_temp = engine
            .ingest(ClipboardPayload {
                files: Some(vec![f_temp.to_string_lossy().to_string()]),
                captured_at_ms: base_ts + 130_000,
                ..Default::default()
            })
            .unwrap()
            .unwrap();
        let fi_pin = engine
            .ingest(ClipboardPayload {
                files: Some(vec![f_pinned.to_string_lossy().to_string()]),
                captured_at_ms: base_ts + 131_000,
                ..Default::default()
            })
            .unwrap()
            .unwrap();
        engine.set_pinned(&fi_pin.id, true).unwrap();
        assert_eq!(engine.count_broken_file_items(), 0);

        // Delete both files on disk -> live list immediately marks exists = false, and cleanup
        // removes only the unpinned broken file item!
        std::fs::remove_file(&f_temp).unwrap();
        std::fs::remove_file(&f_pinned).unwrap();
        let reloaded = engine.get_raw_item(&fi_temp.id).unwrap();
        assert!(!reloaded.files[0].exists);
        assert_eq!(engine.count_broken_file_items(), 1);

        let cleaned = engine.clean_broken_file_items().unwrap();
        assert_eq!(cleaned.deleted_ids, vec![fi_temp.id]);
        assert!(engine.get_raw_item(&fi_pin.id).is_ok());
    }

    #[test]
    fn phase2_calendar_timeline_day_tags_and_nightly_digest() {
        use crate::calendar::{format_day_key, local_hour_bounds_ms};

        let dir = tempdir().unwrap();
        let mut engine = test_engine(dir.path());
        let (y, m, d) = (2026, 12, 30);
        let key = format_day_key(y, m, d);
        let (h10, _) = local_hour_bounds_ms(y, m, d, 10);
        let (h15, _) = local_hour_bounds_ms(y, m, d, 15);

        let a = engine
            .ingest(ClipboardPayload {
                plain_text: Some("上午客户需求纪要：支持日历时间轴".into()),
                captured_at_ms: h10 + 120_000,
                ..Default::default()
            })
            .unwrap()
            .unwrap();
        engine.set_favorite(&a.id, true).unwrap();

        let _b = engine
            .ingest(ClipboardPayload {
                plain_text: Some("https://github.com/xiaomaolu/clipisland".into()),
                captured_at_ms: h15 + 60_000,
                ..Default::default()
            })
            .unwrap()
            .unwrap();

        assert!(engine.toggle_day_tag(&key, "项目A").unwrap());
        assert!(engine.toggle_day_tag(&key, "客户X").unwrap());
        assert_eq!(engine.list_day_tags(&key).unwrap(), vec!["项目A", "客户X"]);

        let month_map = engine.calendar_month_summaries(y, m).unwrap();
        let day_sum = month_map.get(&key).expect("day summary present");
        assert_eq!(day_sum.total_count, 2);
        assert_eq!(day_sum.text_count, 1);
        assert_eq!(day_sum.link_count, 1);
        assert_eq!(day_sum.tags, vec!["项目A", "客户X"]);

        let digest = engine.calendar_day_digest(y, m, d).unwrap();
        assert_eq!(digest.total_count, 2);
        assert_eq!(digest.hours[10].count, 1);
        assert_eq!(digest.hours[15].count, 1);
        assert!(digest.narrative.contains("上午"));
        assert!(digest.narrative.contains("下午"));

        let nightly = engine.build_nightly_digest_for_day(y, m, d).unwrap();
        assert!(nightly.has_content);
        assert!(nightly.title.contains("#项目A"));
        assert!(nightly.body.contains("上午客户需求纪要"));

        // Toggle off a tag
        assert!(!engine.toggle_day_tag(&key, "项目A").unwrap());
        assert_eq!(engine.list_day_tags(&key).unwrap(), vec!["客户X"]);
    }

    #[test]
    fn note_capacity_is_atomic_and_counts_normalized_characters() {
        use crate::notes::NOTE_MAX_BODY_CHARS as limit;
        let dir = tempdir().unwrap();
        let mut cfg = AppConfig::default();
        cfg.data_dir = Some(dir.path().to_path_buf());
        let mut engine = ClipIslandEngine::open(cfg, &PlainKeyProtector).unwrap();
        let too_long = "字".repeat(limit + 1);
        assert!(engine.create_note("", &too_long, None).is_err());
        for len in [limit - 2, limit - 1, limit] {
            let n = engine.create_note("", &"字".repeat(len), None).unwrap();
            assert!(engine.append_to_note(&n.id, "XYZ").is_err());
            assert!(engine.save_note_content_live(&n.id, None, &too_long).is_err());
            let after = engine.get_note(&n.id).unwrap().unwrap();
            assert_eq!(after.body, n.body);
            assert_eq!(after.updated_at, n.updated_at);
        }
        let n = engine.create_note("", &"😀\r\n".repeat(limit / 2), None).unwrap();
        assert_eq!(n.body, "😀\n".repeat(limit / 2));
        let n = engine.create_note("", &"字".repeat(limit - 2), None).unwrap();
        let full = engine.append_to_note(&n.id, "😀").unwrap();
        assert!(full.body.ends_with("\n😀"));
        assert_eq!(full.body.chars().count(), limit);
    }

    #[test]
    fn trash_detaches_only_linked_cards_and_survives_restart() {
        use crate::widgets::{DesktopWidgetConfig, WidgetKind};
        let dir = tempdir().unwrap();
        let mut cfg = AppConfig::default();
        cfg.data_dir = Some(dir.path().to_path_buf());
        cfg.desktop_widgets.widgets.push(DesktopWidgetConfig::for_kind(WidgetKind::Text, 0));
        let mut engine = ClipIslandEngine::open(cfg, &PlainKeyProtector).unwrap();
        let note = engine.create_note("", "- [ ] 任务", Some("clip")).unwrap();
        let mut next = engine.config().clone();
        note.show_on_desktop(&mut next.desktop_widgets, true).unwrap();
        engine.update_config(next, &PlainKeyProtector).unwrap();
        // A failed unlink must leave the original note and card intact.
        let path = engine.config_path.clone();
        engine.config_path = path.join("invalid.json");
        assert!(engine.trash_note_and_detach(&note.id, &PlainKeyProtector).is_err());
        assert_eq!(engine.config().desktop_widgets.widgets.len(), 2);
        assert!(engine.get_note(&note.id).unwrap().unwrap().deleted_at.is_none());
        engine.config_path = path;
        assert!(engine.trash_note_and_detach(&note.id, &PlainKeyProtector).unwrap());
        drop(engine);
        let saved = AppConfig::load_or_default(&dir.path().join("config.json"));
        assert_eq!(saved.desktop_widgets.widgets.len(), 1);
        assert_eq!(saved.desktop_widgets.widgets[0].kind, WidgetKind::Text);
        let engine = ClipIslandEngine::open(saved, &PlainKeyProtector).unwrap();
        assert_eq!(engine.note_counts().unwrap().trash, 1);
    }

    #[test]
    fn sticky_cards_migrate_into_notes_with_config_backup() {
        use crate::notes::NoteFilter;
        use crate::widgets::{DesktopWidgetConfig, WidgetKind};
        let dir = tempdir().unwrap();
        let mut cfg = AppConfig::default();
        cfg.data_dir = Some(dir.path().to_path_buf());
        let mut card = DesktopWidgetConfig::for_kind(WidgetKind::StickyNote, 0);
        card.body = "- [ ] 旧便签".into();
        cfg.desktop_widgets.widgets.push(card);
        let config_path = dir.path().join("config.json");
        cfg.save(&config_path).unwrap();

        let mut engine = ClipIslandEngine::open(cfg.clone(), &PlainKeyProtector).unwrap();
        assert!(dir.path().join("config.pre-notes.json").is_file());
        let note_id = engine.config().desktop_widgets.widgets[0].note_id.clone();
        assert!(!note_id.is_empty());
        let saved = AppConfig::load_or_default(&config_path);
        assert_eq!(saved.desktop_widgets.widgets[0].note_id, note_id);
        assert_eq!(engine.list_notes(NoteFilter::OpenTodos, "旧").unwrap().len(), 1);

        // Desktop edit (config update) flows into the note.
        let mut next = engine.config().clone();
        next.desktop_widgets.widgets[0].body = "- [x] 旧便签".into();
        engine.update_config(next, &PlainKeyProtector).unwrap();
        assert_eq!(engine.get_note(&note_id).unwrap().unwrap().body, "- [x] 旧便签");
        assert!(engine.list_notes(NoteFilter::OpenTodos, "").unwrap().is_empty());

        // Notes created from clipboard + append + trash/restore.
        let n = engine.create_note("", "第一行", Some("clip-x")).unwrap();
        assert_eq!(engine.latest_note_id().unwrap().as_deref(), Some(n.id.as_str()));
        assert_eq!(engine.append_to_note(&n.id, "第二行").unwrap().body, "第一行\n第二行");
        assert!(engine.trash_note(&n.id).unwrap());
        let counts = engine.note_counts().unwrap();
        assert_eq!((counts.all, counts.trash), (1, 1));
        assert!(engine.restore_note(&n.id).unwrap());
        assert_eq!(engine.note_counts().unwrap().all, 2);

        // Re-opening is idempotent (no duplicate notes).
        drop(engine);
        let engine = ClipIslandEngine::open(AppConfig::load_or_default(&config_path), &PlainKeyProtector).unwrap();
        assert_eq!(engine.note_counts().unwrap().all, 2);
    }
}
