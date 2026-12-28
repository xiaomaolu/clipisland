use crate::model::{ClipboardItem, FileEntry, Result};
use crate::normalizer::inspect_file_entry;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextPreview {
    pub content: String,
    pub total_bytes: usize,
    pub truncated: bool,
    pub char_count: usize,
    pub line_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImagePreview {
    pub png_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub size_bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkPreview {
    pub url: String,
    pub title: Option<String>,
    pub markdown: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilePreview {
    pub files: Vec<FileEntry>,
}

/// Builds a bounded text preview honoring FR-006's default 5MB cap.
pub fn build_text_preview(raw: &str, max_bytes: usize) -> TextPreview {
    let total_bytes = raw.len();
    let truncated = total_bytes > max_bytes;
    let slice = if truncated {
        let mut end = max_bytes;
        while end > 0 && !raw.is_char_boundary(end) {
            end -= 1;
        }
        &raw[..end]
    } else {
        raw
    };
    let char_count = slice.chars().count();
    let line_count = slice.lines().count().max(1);

    TextPreview {
        content: slice.to_string(),
        total_bytes,
        truncated,
        char_count,
        line_count,
    }
}

pub fn build_link_preview(item: &ClipboardItem) -> Result<LinkPreview> {
    let url = item
        .link_url
        .clone()
        .unwrap_or_else(|| item.preview.clone());
    let title = item.link_title.clone();
    let label = title.clone().unwrap_or_else(|| url.clone());
    let markdown = format!("[{label}]({url})");
    Ok(LinkPreview {
        url,
        title,
        markdown,
    })
}

/// Re-checks file existence on disk without blocking the main list (FR-006).
pub fn build_file_preview(item: &ClipboardItem) -> FilePreview {
    let files = item
        .files
        .iter()
        .map(|f| inspect_file_entry(&f.path))
        .collect();
    FilePreview { files }
}
