use crate::config::HistoryConfig;
use crate::model::{
    ClipboardFormatEntry, ClipboardPayload, CoreError, FileEntry, ItemType, NormalizedItem, Result,
};
use image::GenericImageView;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::UNIX_EPOCH;

/// Trait matching PRD Section 10 `INormalizer`.
pub trait Normalizer {
    fn to_item(&self, payload: ClipboardPayload, sensitive: bool) -> Result<Option<NormalizedItem>>;
}

pub struct DefaultNormalizer {
    config: HistoryConfig,
}

impl DefaultNormalizer {
    pub fn new(config: HistoryConfig) -> Self {
        Self { config }
    }

    pub fn update_config(&mut self, config: HistoryConfig) {
        self.config = config;
    }

    pub fn to_item_with_manifest(
        &self,
        payload: ClipboardPayload,
        sensitive: bool,
        mut manifest: Vec<ClipboardFormatEntry>,
    ) -> Result<Option<NormalizedItem>> {
        if manifest.is_empty() {
            manifest = synthesize_format_manifest(&payload, self.config.save_rich_text);
        }
        let Some(mut item) = self.normalize_inner(payload, sensitive)? else {
            return Ok(None);
        };
        attach_manifest_and_source(&mut item, &manifest);
        Ok(Some(item))
    }

    /// FR-001 normalization priority:
    /// 1. CF_HDROP (files) -> File
    /// 2. Bitmap / PNG / JPEG -> Image (normalized PNG + 160px thumbnail)
    /// 3. HTML / RTF (when enabled) -> Rich
    /// 4. Unicode text -> Link (if URL detected) or Text
    fn normalize_inner(&self, payload: ClipboardPayload, sensitive: bool) -> Result<Option<NormalizedItem>> {
        // 1. Files (CF_HDROP)
        if let Some(paths) = payload.files {
            let cleaned: Vec<String> = paths
                .into_iter()
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty())
                .collect();
            if !cleaned.is_empty() {
                let entries: Vec<FileEntry> = cleaned.iter().map(|p| inspect_file_entry(p)).collect();
                let joined = cleaned.join("\n");
                let hash = sha256_hex(b"file:", joined.as_bytes());
                let preview = if entries.len() == 1 {
                    entries[0].name.clone()
                } else {
                    format!("{} 等 {} 个文件", entries[0].name, entries.len())
                };
                let total_size: usize = entries
                    .iter()
                    .map(|f| f.size as usize)
                    .fold(0usize, |acc, v| acc.saturating_add(v));
                let searchable = entries
                    .iter()
                    .map(|f| format!("{} {}", f.name, f.path))
                    .collect::<Vec<_>>()
                    .join(" ");
                let meta = json!({
                    "file_count": entries.len(),
                })
                .to_string();

                return Ok(Some(NormalizedItem {
                    item_type: ItemType::File,
                    hash,
                    preview,
                    full_text: None,
                    rich_content: None,
                    image_png: None,
                    image_thumb_png: None,
                    image_dims: None,
                    link_url: None,
                    link_title: None,
                    files: entries,
                    source_app: payload.context.source_app,
                    source_process_path: payload.context.process_path,
                    window_title: payload.context.window_title,
                    created_at: payload.captured_at_ms,
                    sensitive,
                    size_bytes: total_size,
                    metadata_json: meta,
                    searchable_text: searchable,
                }));
            }
        }

        // 2. Image
        if let Some(raw_img) = payload.image_bytes {
            if !raw_img.is_empty() {
                if raw_img.len() > self.config.max_image_bytes {
                    return Err(CoreError::InvalidArgument(format!(
                        "image exceeds max_image_bytes ({})",
                        self.config.max_image_bytes
                    )));
                }
                let decoded = image::load_from_memory(&raw_img)
                    .map_err(|e| CoreError::Image(e.to_string()))?;
                let (w, h) = decoded.dimensions();

                // Reuse already-encoded PNG bytes directly (avoids ~1s redundant zlib level-6
                // re-compression on 3K/4K screenshots); encode non-PNG inputs with Fast PNG.
                const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
                let png_bytes = if raw_img.starts_with(&PNG_MAGIC) {
                    raw_img
                } else {
                    let mut encoded = Vec::new();
                    let encoder = image::codecs::png::PngEncoder::new_with_quality(
                        &mut encoded,
                        image::codecs::png::CompressionType::Fast,
                        image::codecs::png::FilterType::Sub,
                    );
                    decoded
                        .write_with_encoder(encoder)
                        .map_err(|e| CoreError::Image(e.to_string()))?;
                    encoded
                };

                // Triangle filter is ~5x faster than Lanczos3 thumbnail() on 3K/4K images.
                let thumb = decoded.resize(160, 160, image::imageops::FilterType::Triangle);
                let mut thumb_bytes = Vec::new();
                let thumb_enc = image::codecs::png::PngEncoder::new_with_quality(
                    &mut thumb_bytes,
                    image::codecs::png::CompressionType::Fast,
                    image::codecs::png::FilterType::Sub,
                );
                thumb
                    .write_with_encoder(thumb_enc)
                    .map_err(|e| CoreError::Image(e.to_string()))?;

                let hash = sha256_hex(b"img:", &png_bytes);
                let size_bytes = png_bytes.len();
                let preview = format!("图片 {}×{} PNG", w, h);
                let meta = json!({
                    "width": w,
                    "height": h,
                    "format": "PNG",
                })
                .to_string();
                let searchable = format!(
                    "{} png image {}x{}",
                    payload.context.source_app.as_deref().unwrap_or(""),
                    w,
                    h
                );

                return Ok(Some(NormalizedItem {
                    item_type: ItemType::Image,
                    hash,
                    preview,
                    full_text: None,
                    rich_content: None,
                    image_png: Some(png_bytes),
                    image_thumb_png: Some(thumb_bytes),
                    image_dims: Some((w, h)),
                    link_url: None,
                    link_title: None,
                    files: Vec::new(),
                    source_app: payload.context.source_app,
                    source_process_path: payload.context.process_path,
                    window_title: payload.context.window_title,
                    created_at: payload.captured_at_ms,
                    sensitive,
                    size_bytes,
                    metadata_json: meta,
                    searchable_text: searchable,
                }));
            }
        }

        // 3. Rich text (HTML / RTF) when enabled and meaningful
        let plain = payload.plain_text.unwrap_or_default();
        if self.config.save_rich_text {
            let rich = payload
                .html
                .filter(|s| !s.trim().is_empty())
                .map(|s| ("html".to_string(), s))
                .or_else(|| {
                    payload
                        .rtf
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| ("rtf".to_string(), s))
                });

            if let Some((ext, rich_body)) = rich {
                if !plain.trim().is_empty() && plain.len() <= self.config.max_text_bytes {
                    let hash = sha256_hex(b"rich:", plain.as_bytes());
                    let preview = make_text_preview(&plain, sensitive);
                    let meta = json!({ "rich_format": ext }).to_string();
                    let size_bytes = plain.len() + rich_body.len();
                    let searchable = if sensitive {
                        String::new()
                    } else {
                        plain.clone()
                    };

                    return Ok(Some(NormalizedItem {
                        item_type: ItemType::Rich,
                        hash,
                        preview,
                        full_text: Some(plain),
                        rich_content: Some((ext, rich_body)),
                        image_png: None,
                        image_thumb_png: None,
                        image_dims: None,
                        link_url: None,
                        link_title: None,
                        files: Vec::new(),
                        source_app: payload.context.source_app,
                        source_process_path: payload.context.process_path,
                        window_title: payload.context.window_title,
                        created_at: payload.captured_at_ms,
                        sensitive,
                        size_bytes,
                        metadata_json: meta,
                        searchable_text: searchable,
                    }));
                }
            }
        }

        // 4. Plain text or URL Link
        let trimmed = plain.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        if plain.len() > self.config.max_text_bytes {
            return Err(CoreError::InvalidArgument(format!(
                "text exceeds max_text_bytes ({})",
                self.config.max_text_bytes
            )));
        }

        let urls = extract_urls(trimmed);
        let is_link_item = !sensitive
            && !urls.is_empty()
            && (urls.len() == 1 && trimmed == urls[0]
                || urls.iter().map(|u| u.len()).sum::<usize>() * 2 >= trimmed.len());

        let (item_type, link_url, link_title, meta) = if is_link_item {
            let primary = urls[0].clone();
            let domain = extract_domain(&primary);
            let meta = json!({
                "urls": urls,
                "domain": domain,
            })
            .to_string();
            (ItemType::Link, Some(primary), domain, meta)
        } else {
            let meta = if urls.is_empty() {
                "{}".to_string()
            } else {
                json!({ "urls": urls }).to_string()
            };
            (ItemType::Text, None, None, meta)
        };

        let hash = sha256_hex(
            if item_type == ItemType::Link {
                b"link:"
            } else {
                b"text:"
            },
            plain.as_bytes(),
        );
        let preview = if item_type == ItemType::Link {
            link_url.clone().unwrap_or_default()
        } else {
            make_text_preview(&plain, sensitive)
        };
        let size_bytes = plain.len();
        let searchable = if sensitive {
            String::new()
        } else {
            format!("{} {}", plain, link_title.as_deref().unwrap_or(""))
        };

        Ok(Some(NormalizedItem {
            item_type,
            hash,
            preview,
            full_text: Some(plain),
            rich_content: None,
            image_png: None,
            image_thumb_png: None,
            image_dims: None,
            link_url,
            link_title,
            files: Vec::new(),
            source_app: payload.context.source_app,
            source_process_path: payload.context.process_path,
            window_title: payload.context.window_title,
            created_at: payload.captured_at_ms,
            sensitive,
            size_bytes,
            metadata_json: meta,
            searchable_text: searchable,
        }))
    }
}

impl Normalizer for DefaultNormalizer {
    fn to_item(&self, payload: ClipboardPayload, sensitive: bool) -> Result<Option<NormalizedItem>> {
        self.to_item_with_manifest(payload, sensitive, Vec::new())
    }
}

fn synthesize_format_manifest(
    payload: &ClipboardPayload,
    save_rich_text: bool,
) -> Vec<ClipboardFormatEntry> {
    let mut out = Vec::new();
    if let Some(ref files) = payload.files {
        let non_empty: usize = files.iter().filter(|s| !s.trim().is_empty()).count();
        if non_empty > 0 {
            let bytes: usize = files.iter().map(|s| s.len() + 2).sum();
            out.push(ClipboardFormatEntry {
                name: "CF_HDROP".to_string(),
                bytes,
                replayable: true,
            });
        }
    }
    if let Some(ref img) = payload.image_bytes {
        if !img.is_empty() {
            out.push(ClipboardFormatEntry {
                name: "PNG/CF_DIB".to_string(),
                bytes: img.len(),
                replayable: true,
            });
        }
    }
    if let Some(ref html) = payload.html {
        if !html.trim().is_empty() {
            out.push(ClipboardFormatEntry {
                name: "HTML Format".to_string(),
                bytes: html.len(),
                replayable: save_rich_text,
            });
        }
    }
    if let Some(ref rtf) = payload.rtf {
        if !rtf.trim().is_empty() {
            out.push(ClipboardFormatEntry {
                name: "Rich Text Format".to_string(),
                bytes: rtf.len(),
                replayable: save_rich_text,
            });
        }
    }
    if let Some(ref plain) = payload.plain_text {
        if !plain.trim().is_empty() {
            out.push(ClipboardFormatEntry {
                name: "CF_UNICODETEXT".to_string(),
                bytes: plain.encode_utf16().count() * 2,
                replayable: true,
            });
        }
    }
    out
}

fn attach_manifest_and_source(item: &mut NormalizedItem, manifest: &[ClipboardFormatEntry]) {
    let mut val: serde_json::Value =
        serde_json::from_str(&item.metadata_json).unwrap_or_else(|_| json!({}));
    if !val.is_object() {
        val = json!({});
    }
    if let Some(obj) = val.as_object_mut() {
        if !manifest.is_empty() {
            if let Ok(mv) = serde_json::to_value(manifest) {
                obj.insert("formats".to_string(), mv);
            }
        }
        if let Some(ref src) = item.source_app {
            let trimmed = src.trim();
            if !trimmed.is_empty() {
                obj.insert("sources".to_string(), json!([trimmed]));
            }
        }
    }
    if let Ok(s) = serde_json::to_string(&val) {
        item.metadata_json = s;
    }
}

pub fn sha256_hex(prefix: &[u8], data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(prefix);
    hasher.update(data);
    hex::encode(hasher.finalize())
}

pub fn inspect_file_entry(path_str: &str) -> FileEntry {
    let path = Path::new(path_str);
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(path_str)
        .to_string();

    match std::fs::metadata(path) {
        Ok(meta) => {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            FileEntry {
                path: path_str.to_string(),
                name,
                size: meta.len(),
                mtime,
                exists: true,
            }
        }
        Err(_) => FileEntry {
            path: path_str.to_string(),
            name,
            size: 0,
            mtime: 0,
            exists: false,
        },
    }
}

/// Extracts URLs matching http/https/ftp/mailto as specified in FR-001.
pub fn extract_urls(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for token in text.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| {
            matches!(
                c,
                '<' | '>' | '(' | ')' | '[' | ']' | '"' | '\'' | ',' | ';' | '。' | '，'
            )
        });
        let lower = cleaned.to_ascii_lowercase();
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("ftp://")
            || lower.starts_with("mailto:")
        {
            out.push(cleaned.to_string());
        }
    }
    out
}

pub fn extract_domain(url: &str) -> Option<String> {
    let after_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let host = after_scheme
        .split(&['/', '?', '#'][..])
        .next()
        .unwrap_or("")
        .trim();
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

pub fn make_text_preview(text: &str, sensitive: bool) -> String {
    if sensitive {
        return "敏感内容（已脱敏）".to_string();
    }
    let compact: String = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(4)
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = compact.chars();
    let truncated: String = chars.by_ref().take(180).collect();
    if chars.next().is_some() {
        format!("{truncated}…")
    } else {
        truncated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_url_and_extracts_multiple_links() {
        let norm = DefaultNormalizer::new(HistoryConfig::default());
        let payload = ClipboardPayload {
            plain_text: Some("https://fluent2.microsoft.design/layout\nhttps://raycast.com".into()),
            captured_at_ms: 1_700_000_000_000,
            ..Default::default()
        };
        let item = norm.to_item(payload, false).unwrap().unwrap();
        assert_eq!(item.item_type, ItemType::Link);
        assert_eq!(
            item.link_url.as_deref(),
            Some("https://fluent2.microsoft.design/layout")
        );
        assert!(item.metadata_json.contains("https://raycast.com"));
    }

    #[test]
    fn enforces_file_priority_over_text() {
        let norm = DefaultNormalizer::new(HistoryConfig::default());
        let payload = ClipboardPayload {
            files: Some(vec!["C:\\Temp\\demo.txt".into()]),
            plain_text: Some("ignored plain text".into()),
            captured_at_ms: 1_700_000_000_000,
            ..Default::default()
        };
        let item = norm.to_item(payload, false).unwrap().unwrap();
        assert_eq!(item.item_type, ItemType::File);
        assert_eq!(item.files.len(), 1);
    }
}
