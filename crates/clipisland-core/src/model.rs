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
