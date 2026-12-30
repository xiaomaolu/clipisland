use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Core domain error types. Never embeds raw clipboard plaintext in error messages.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("storage error: {0}")]
    Storage(String),
    #[error("database integrity check failed")]
    CorruptDatabase,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("crypto error: {0}")]
    Crypto(String),
    #[error("image error: {0}")]
    Image(String),
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("item not found: {0}")]
    NotFound(String),
    #[error("favorite limit reached ({0})")]
    FavoriteLimitReached(usize),
}

pub type Result<T> = std::result::Result<T, CoreError>;

/// Supported clipboard item categories matching PRD Section 8.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemType {
    Text,
    Rich,
    Image,
    Link,
    File,
}

impl ItemType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Rich => "rich",
            Self::Image => "image",
            Self::Link => "link",
            Self::File => "file",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "rich" => Self::Rich,
            "image" => Self::Image,
            "link" => Self::Link,
            "file" => Self::File,
            _ => Self::Text,
        }
    }
}

/// A file entry referenced by a `CF_HDROP` clipboard capture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub mtime: i64,
    pub exists: bool,
}

/// Raw capture context passed from the OS clipboard listener (`IClipboardSource`).
#[derive(Debug, Clone, Default)]
pub struct CaptureContext {
    pub source_app: Option<String>,
    pub process_path: Option<String>,
    pub window_title: Option<String>,
    pub is_secure_desktop: bool,
    pub is_elevated_window: bool,
}

/// Raw OS clipboard payload before normalization.
#[derive(Debug, Clone, Default)]
pub struct ClipboardPayload {
    pub files: Option<Vec<String>>,
    pub image_bytes: Option<Vec<u8>>,
    pub html: Option<String>,
    pub rtf: Option<String>,
    pub plain_text: Option<String>,
    pub context: CaptureContext,
    pub captured_at_ms: i64,
}

/// Normalized clipboard item ready for storage/deduplication (`INormalizer` output).
#[derive(Debug, Clone)]
pub struct NormalizedItem {
    pub item_type: ItemType,
    pub hash: String,
    pub preview: String,
    pub full_text: Option<String>,
    pub rich_content: Option<(String, String)>, // (ext: "html"|"rtf", content)
    pub image_png: Option<Vec<u8>>,
    pub image_thumb_png: Option<Vec<u8>>,
    pub image_dims: Option<(u32, u32)>,
    pub link_url: Option<String>,
    pub link_title: Option<String>,
    pub files: Vec<FileEntry>,
    pub source_app: Option<String>,
    pub source_process_path: Option<String>,
    pub window_title: Option<String>,
    pub created_at: i64,
    pub sensitive: bool,
    pub size_bytes: usize,
    pub metadata_json: String,
    pub searchable_text: String,
}

/// Stored clipboard record returned to UI and callers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardItem {
    pub id: String,
    pub item_type: ItemType,
    pub hash: String,
    pub preview: String,
    pub text_ref: Option<String>,
    pub image_ref: Option<String>,
    pub rich_ref: Option<String>,
    pub thumb_ref: Option<String>,
    pub link_url: Option<String>,
    pub link_title: Option<String>,
    pub source_app: Option<String>,
    #[serde(default)]
    pub source_process_path: Option<String>,
    pub window_title: Option<String>,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub use_count: u64,
    pub pinned: bool,
    pub favorite: bool,
    pub sensitive: bool,
    pub size_bytes: usize,
    pub metadata_json: String,
    pub files: Vec<FileEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    Newest,
    Oldest,
    MostUsed,
    FavoriteFirst,
}

impl Default for SortOrder {
    fn default() -> Self {
        Self::Newest
    }
}

/// Query parameters for FR-004 search/filter/sort.
#[derive(Debug, Clone, Default)]
pub struct ListQuery {
    pub keyword: Option<String>,
    pub item_type: Option<ItemType>,
    pub favorite_only: bool,
    pub sensitive_only: bool,
    pub has_files_only: bool,
    pub source_app: Option<String>,
    pub from_ts_ms: Option<i64>,
    pub to_ts_ms: Option<i64>,
    pub sort: SortOrder,
    pub offset: usize,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: usize,
    pub query_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PruneReport {
    pub deleted_ids: Vec<String>,
    pub removed_blobs: usize,
    pub removed_thumbs: usize,
}

/// Unambiguous time-range presets for clipboard clearing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClearTimePreset {
    All,
    LastHour,
    Today,
    OlderThan7Days,
    OlderThan30Days,
    OlderThan90Days,
}

impl Default for ClearTimePreset {
    fn default() -> Self {
        Self::OlderThan30Days
    }
}

impl ClearTimePreset {
    pub const ALL: [ClearTimePreset; 6] = [
        ClearTimePreset::All,
        ClearTimePreset::LastHour,
        ClearTimePreset::Today,
        ClearTimePreset::OlderThan7Days,
        ClearTimePreset::OlderThan30Days,
        ClearTimePreset::OlderThan90Days,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::LastHour => "1 小时内",
            Self::Today => "今天",
            Self::OlderThan7Days => "超过 7 天",
            Self::OlderThan30Days => "超过 30 天",
            Self::OlderThan90Days => "超过 90 天",
        }
    }

    /// Converts the preset into `(from_ts_ms, to_ts_ms)` bounds (inclusive on `from`, exclusive on `to` when older).
    pub fn to_bounds(&self, now_ms: i64, local_midnight_ms: i64) -> (Option<i64>, Option<i64>) {
        const HOUR_MS: i64 = 3_600_000;
        const DAY_MS: i64 = 86_400_000;
        match self {
            Self::All => (None, None),
            Self::LastHour => (Some(now_ms.saturating_sub(HOUR_MS)), None),
            Self::Today => (Some(local_midnight_ms), None),
            Self::OlderThan7Days => (None, Some(now_ms.saturating_sub(7 * DAY_MS))),
            Self::OlderThan30Days => (None, Some(now_ms.saturating_sub(30 * DAY_MS))),
            Self::OlderThan90Days => (None, Some(now_ms.saturating_sub(90 * DAY_MS))),
        }
    }
}

/// Content-category filter for clipboard clearing (`Text` unifies plain text & rich text).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClearTypeFilter {
    All,
    Text,
    Image,
    Link,
    File,
    Sensitive,
}

impl Default for ClearTypeFilter {
    fn default() -> Self {
        Self::All
    }
}

impl ClearTypeFilter {
    pub const ALL: [ClearTypeFilter; 6] = [
        ClearTypeFilter::All,
        ClearTypeFilter::Text,
        ClearTypeFilter::Image,
        ClearTypeFilter::Link,
        ClearTypeFilter::File,
        ClearTypeFilter::Sensitive,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Text => "文本",
            Self::Image => "图片",
            Self::Link => "链接",
            Self::File => "文件",
            Self::Sensitive => "敏感",
        }
    }
}

/// Source-application filter for clipboard clearing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClearSourceFilter {
    All,
    /// Case-insensitive match against `source_app` (stored lowercase key).
    App(String),
    /// Items without a recorded source application.
    Unknown,
}

impl Default for ClearSourceFilter {
    fn default() -> Self {
        Self::All
    }
}

/// Composable multi-dimensional filter for previewing and executing clipboard history clearing.
#[derive(Debug, Clone, Default)]
pub struct ClearFilter {
    /// Inclusive lower timestamp bound (`created_at >= from_ts_ms`).
    pub from_ts_ms: Option<i64>,
    /// Exclusive upper timestamp bound (`created_at < to_ts_ms`).
    pub to_ts_ms: Option<i64>,
    pub type_filter: ClearTypeFilter,
    pub source_filter: ClearSourceFilter,
    pub keyword: Option<String>,
    /// When false (default), pinned and favorite items are strictly preserved.
    pub include_protected: bool,
}

impl ClearFilter {
    /// Returns true if no time/type/source/keyword constraints are active (full history wipe).
    pub fn is_unscoped_all(&self) -> bool {
        self.from_ts_ms.is_none()
            && self.to_ts_ms.is_none()
            && self.type_filter == ClearTypeFilter::All
            && self.source_filter == ClearSourceFilter::All
            && self
                .keyword
                .as_deref()
                .map(|s| s.trim().is_empty())
                .unwrap_or(true)
    }
}

/// Dry-run preview summary returned before executing a clear operation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClearPreview {
    pub match_count: usize,
    pub estimated_bytes: u64,
    pub protected_skipped: usize,
    /// True when the single most-recent clipboard record will be removed.
    pub includes_latest: bool,
}

/// Result returned after executing `clear_by_filter`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ClearResult {
    pub report: PruneReport,
    pub estimated_bytes: u64,
    pub protected_skipped: usize,
    pub cleared_latest: bool,
    pub backup_created: bool,
}

/// Aggregated per-source-app statistics for the source selector dropdown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceAppStat {
    /// Canonical lowercase key (`""` represents Unknown source).
    pub key: String,
    /// Raw process name from DB (e.g. `"chrome.exe"`), `None` for Unknown source.
    pub source_app: Option<String>,
    /// Most recent full `.exe` path recorded for native OS icon extraction.
    pub process_path: Option<String>,
    /// Number of items matching the current `(time × type × protection)` filter.
    pub matched_count: usize,
    /// Estimated bytes of items matching the current filter.
    pub matched_bytes: u64,
    /// Total items recorded for this source across all history.
    pub total_count: usize,
}

/// Required runtime status fields from PRD Appendix B.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuntimeState {
    pub paused: bool,
    pub recording_excluded: bool,
    pub fullscreen_detected: bool,
    pub index_rebuilding: bool,
    pub low_power: bool,
    pub encrypted: bool,
    pub db_size: u64,
    pub item_count: usize,
    pub last_error_code: Option<String>,
}

/// Performance snapshot (`IPerformance::snapshot`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PerfSnapshot {
    pub working_set_bytes: u64,
    pub handle_count: u32,
    pub db_size_bytes: u64,
    pub blob_size_bytes: u64,
    pub thumb_cache_bytes: u64,
    pub item_count: usize,
    pub last_search_ms: u64,
    pub last_trigger_ms: u64,
}

/// Single OS clipboard format observed during a capture event (`format_manifest`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardFormatEntry {
    pub name: String,
    pub bytes: usize,
    pub replayable: bool,
}

/// Zero-plaintext outcome classification for the last 100 clipboard capture events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureDiagOutcome {
    Recorded,
    DedupMerged,
    SkippedPaused,
    SkippedPrivacyExcluded,
    SkippedEmpty,
    SkippedOversize,
    ClipboardBusy,
    DecodeFailed,
}

impl CaptureDiagOutcome {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Recorded => "已入库",
            Self::DedupMerged => "会话合并",
            Self::SkippedPaused => "暂停跳过",
            Self::SkippedPrivacyExcluded => "隐私排除",
            Self::SkippedEmpty => "空内容跳过",
            Self::SkippedOversize => "超限跳过",
            Self::ClipboardBusy => "剪贴板占用",
            Self::DecodeFailed => "解码失败",
        }
    }

    pub fn is_failure(&self) -> bool {
        matches!(self, Self::ClipboardBusy | Self::DecodeFailed)
    }
}

/// Single ring-buffer entry for capture reliability diagnostics (never stores clipboard plaintext).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureDiagEntry {
    pub ts_ms: i64,
    pub outcome: CaptureDiagOutcome,
    pub item_type: Option<ItemType>,
    pub source_app: Option<String>,
    pub format_count: usize,
    pub bytes: usize,
}

/// Aggregated statistics over the in-memory 100-event capture diagnostic ring.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureReliabilitySummary {
    pub total_events: usize,
    pub recorded: usize,
    pub dedup_merged: usize,
    pub privacy_excluded: usize,
    pub skipped_other: usize,
    pub failures: usize,
}

impl CaptureReliabilitySummary {
    pub fn summary_line(&self) -> String {
        if self.total_events == 0 {
            return "监听就绪 · 暂无捕获记录".to_string();
        }
        format!(
            "近 {} 次 · 入库 {} · 合并 {} · 隐私拦截 {} · 失败 {}",
            self.total_events,
            self.recorded,
            self.dedup_merged,
            self.privacy_excluded,
            self.failures
        )
    }
}

