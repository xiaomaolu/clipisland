//! Top File Drop Shelf (temporary file staging tray) core state and helpers.
//!
//! Stores lightweight path references rather than duplicating files on disk so even
//! multi-gigabyte archives or folders can be parked at the top edge with zero I/O lag.

use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_SHELF_ITEMS: usize = 64;

/// A single local file or folder temporarily parked in the top Drop Shelf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfItem {
    pub path: PathBuf,
    pub name: String,
    pub ext_lower: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub added_at_ms: i64,
    pub exists: bool,
}

impl ShelfItem {
    pub fn from_path(path: PathBuf, added_at_ms: i64) -> Option<Self> {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                let raw = path.to_string_lossy().trim().to_string();
                if raw.is_empty() { None } else { Some(raw) }
            })?;
        let meta = fs::metadata(&path).ok();
        let exists = meta.is_some();
        let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        let size_bytes = if is_dir {
            0
        } else {
            meta.as_ref().map(|m| m.len()).unwrap_or(0)
        };
        let ext_lower = if is_dir {
            String::new()
        } else {
            path.extension()
                .and_then(|s| s.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default()
        };
        Some(Self {
            path,
            name,
            ext_lower,
            is_dir,
            size_bytes,
            added_at_ms,
            exists,
        })
    }

    pub fn kind_label(&self) -> &'static str {
        if !self.exists {
            return "已失效";
        }
        if self.is_dir {
            return "文件夹";
        }
        match self.ext_lower.as_str() {
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg" | "ico" => "图片",
            "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "md" | "txt" | "csv" => {
                "文档"
            }
            "zip" | "7z" | "rar" | "tar" | "gz" => "压缩包",
            "mp4" | "mov" | "mkv" | "avi" | "mp3" | "wav" => "媒体",
            "exe" | "msi" | "lnk" => "应用",
            _ => "文件",
        }
    }
}

/// In-memory temporary file shelf with deduplication and search filtering.
#[derive(Debug, Default, Clone)]
pub struct FileShelf {
    items: Vec<ShelfItem>,
}

impl FileShelf {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn items(&self) -> &[ShelfItem] {
        &self.items
    }

    /// Adds one or more local file/folder paths to the front of the shelf,
    /// deduplicating case-insensitively on Windows paths and capping at `MAX_SHELF_ITEMS`.
    pub fn add_paths(&mut self, paths: impl IntoIterator<Item = PathBuf>, now_ms: i64) -> usize {
        let mut added = 0usize;
        for path in paths {
            let Some(item) = ShelfItem::from_path(path, now_ms) else {
                continue;
            };
            let key = path_key(&item.path);
            if let Some(pos) = self.items.iter().position(|it| path_key(&it.path) == key) {
                self.items.remove(pos);
            }
            self.items.insert(0, item);
            added += 1;
        }
        if self.items.len() > MAX_SHELF_ITEMS {
            self.items.truncate(MAX_SHELF_ITEMS);
        }
        added
    }

    pub fn remove_by_path(&mut self, path: &Path) -> bool {
        let key = path_key(path);
        let before = self.items.len();
        self.items.retain(|it| path_key(&it.path) != key);
        self.items.len() != before
    }

    pub fn remove_paths(&mut self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        let keys: Vec<String> = paths.iter().map(|p| path_key(p)).collect();
        self.items.retain(|it| {
            let k = path_key(&it.path);
            !keys.iter().any(|target| target == &k)
        });
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Refreshes `exists` and `size_bytes` metadata for parked items.
    pub fn refresh_existence(&mut self) {
        for item in &mut self.items {
            match fs::metadata(&item.path) {
                Ok(meta) => {
                    item.exists = true;
                    item.is_dir = meta.is_dir();
                    item.size_bytes = if item.is_dir { 0 } else { meta.len() };
                }
                Err(_) => {
                    item.exists = false;
                }
            }
        }
    }

    /// Returns all currently existing parked paths (suitable for batch drag-out / copy).
    pub fn existing_paths(&self) -> Vec<PathBuf> {
        self.items
            .iter()
            .filter(|it| it.exists || it.path.exists())
            .map(|it| it.path.clone())
            .collect()
    }

    /// Returns items matching an optional search keyword across filename or parent path.
    pub fn filtered(&self, keyword: &str) -> Vec<ShelfItem> {
        let q = keyword.trim().to_ascii_lowercase();
        if q.is_empty() {
            return self.items.clone();
        }
        self.items
            .iter()
            .filter(|it| {
                it.name.to_ascii_lowercase().contains(&q)
                    || it.path.to_string_lossy().to_ascii_lowercase().contains(&q)
            })
            .cloned()
            .collect()
    }
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn shelf_dedups_filters_and_tracks_existence() {
        let dir = tempdir().unwrap();
        let f1 = dir.path().join("report.pdf");
        let f2 = dir.path().join("banner.png");
        fs::write(&f1, b"hello pdf").unwrap();
        fs::write(&f2, b"png bytes").unwrap();

        let mut shelf = FileShelf::new();
        assert_eq!(shelf.add_paths([f1.clone(), f2.clone()], 1000), 2);
        assert_eq!(shelf.len(), 2);
        // Latest inserted comes first
        assert_eq!(shelf.items()[0].name, "banner.png");
        assert_eq!(shelf.items()[0].kind_label(), "图片");
        assert_eq!(shelf.items()[1].kind_label(), "文档");

        // Re-adding f1 moves it to the top without duplicating
        shelf.add_paths([f1.clone()], 2000);
        assert_eq!(shelf.len(), 2);
        assert_eq!(shelf.items()[0].name, "report.pdf");

        // Search filtering
        let only_pdf = shelf.filtered("PDF");
        assert_eq!(only_pdf.len(), 1);
        assert_eq!(only_pdf[0].name, "report.pdf");

        // Existence refresh detects external deletion
        fs::remove_file(&f1).unwrap();
        shelf.refresh_existence();
        assert!(!shelf.items()[0].exists);
        assert_eq!(shelf.existing_paths(), vec![f2.clone()]);

        assert!(shelf.remove_by_path(&f1));
        assert_eq!(shelf.len(), 1);
    }
}
