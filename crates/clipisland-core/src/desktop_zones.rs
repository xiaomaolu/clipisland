//! Desktop Smart Organizer Zones ("桌面智能分区"):
//!
//! Zero-injection virtual organizer layer that monitors Windows Desktop folders
//! (`FOLDERID_Desktop` + `FOLDERID_PublicDesktop`), classifies existing and newly added
//! files/shortcuts into clean categorized zones without moving user files on disk,
//! supports roll-up folding ("卷帘折叠"), and remembers manual per-file zone overrides.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub const ZONE_MIN_WIDTH: i32 = 200;
pub const ZONE_MAX_WIDTH: i32 = 900;
pub const ZONE_MIN_HEIGHT: i32 = 140;
pub const ZONE_MAX_HEIGHT: i32 = 900;
pub const ZONE_HEADER_HEIGHT: f32 = 36.0;
pub const ZONE_DEFAULT_OPACITY: f32 = 0.92;
pub const MAX_DESKTOP_ZONES: usize = 12;

fn default_true() -> bool {
    true
}

fn default_zone_opacity() -> f32 {
    ZONE_DEFAULT_OPACITY
}

/// Built-in or custom classification rule for a desktop zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ZoneRule {
    /// Application shortcuts and executables (`.lnk`, `.url`, `.appref-ms`, `.exe`).
    Apps,
    /// Office, PDF, Markdown, plain text, and structured docs.
    Docs,
    /// Images, videos, audio, and design assets.
    Media,
    /// Catch-all for folders, archives, installers, and uncategorized items.
    Other,
    /// User-defined extension list and optional folder inclusion.
    Custom {
        #[serde(default)]
        extensions: Vec<String>,
        #[serde(default)]
        include_dirs: bool,
    },
}

impl ZoneRule {
    pub fn matches(&self, entry: &DesktopEntry) -> bool {
        match self {
            ZoneRule::Apps => {
                !entry.is_dir
                    && matches!(
                        entry.ext_lower.as_str(),
                        "lnk" | "url" | "appref-ms" | "exe" | "bat" | "cmd"
                    )
            }
            ZoneRule::Docs => {
                !entry.is_dir
                    && matches!(
                        entry.ext_lower.as_str(),
                        "pdf"
                            | "doc"
                            | "docx"
                            | "xls"
                            | "xlsx"
                            | "ppt"
                            | "pptx"
                            | "md"
                            | "markdown"
                            | "txt"
                            | "csv"
                            | "rtf"
                            | "epub"
                            | "wps"
                            | "et"
                            | "dps"
                            | "json"
                            | "yaml"
                            | "yml"
                            | "xml"
                            | "toml"
                            | "log"
                    )
            }
            ZoneRule::Media => {
                !entry.is_dir
                    && matches!(
                        entry.ext_lower.as_str(),
                        "png"
                            | "jpg"
                            | "jpeg"
                            | "webp"
                            | "gif"
                            | "bmp"
                            | "svg"
                            | "ico"
                            | "heic"
                            | "tif"
                            | "tiff"
                            | "mp4"
                            | "mov"
                            | "mkv"
                            | "avi"
                            | "webm"
                            | "mp3"
                            | "wav"
                            | "flac"
                            | "m4a"
                            | "psd"
                            | "ai"
                            | "fig"
                            | "sketch"
                    )
            }
            ZoneRule::Other => true,
            ZoneRule::Custom {
                extensions,
                include_dirs,
            } => {
                if entry.is_dir {
                    return *include_dirs;
                }
                extensions
                    .iter()
                    .any(|ext| ext.trim_start_matches('.').eq_ignore_ascii_case(&entry.ext_lower))
            }
        }
    }
}

/// Sort mode for entries inside a single desktop organizer zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoneSortOrder {
    #[default]
    Name,
    ModifiedDesc,
    SizeDesc,
}

impl ZoneSortOrder {
    pub fn label(self) -> &'static str {
        match self {
            ZoneSortOrder::Name => "按名称",
            ZoneSortOrder::ModifiedDesc => "按修改时间",
            ZoneSortOrder::SizeDesc => "按大小",
        }
    }

    pub fn sort_entries(self, entries: &mut [DesktopEntry]) {
        entries.sort_by(|a, b| {
            b.is_new.cmp(&a.is_new).then_with(|| match self {
                ZoneSortOrder::Name => b.is_dir.cmp(&a.is_dir).then_with(|| {
                    a.display_name
                        .to_ascii_lowercase()
                        .cmp(&b.display_name.to_ascii_lowercase())
                }),
                ZoneSortOrder::ModifiedDesc => b.modified_ms.cmp(&a.modified_ms).then_with(|| {
                    a.display_name
                        .to_ascii_lowercase()
                        .cmp(&b.display_name.to_ascii_lowercase())
                }),
                ZoneSortOrder::SizeDesc => b.size_bytes.cmp(&a.size_bytes).then_with(|| {
                    a.display_name
                        .to_ascii_lowercase()
                        .cmp(&b.display_name.to_ascii_lowercase())
                }),
            })
        });
    }
}

/// Persisted geometry, rule, and roll-up state for a single desktop organizer zone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopZoneConfig {
    pub id: String,
    pub title: String,
    pub rule: ZoneRule,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// Roll-up ("卷帘折叠"): collapses body to a sleek 36px header bar; hover temporarily peeks.
    pub rolled_up: bool,
    #[serde(default = "default_zone_opacity")]
    pub opacity: f32,
    #[serde(default)]
    pub sort_order: ZoneSortOrder,
    /// When true, blends into the wallpaper when idle and reveals background cleanly on hover.
    #[serde(default)]
    pub minimal_bg: bool,
}

impl Default for DesktopZoneConfig {
    fn default() -> Self {
        Self {
            id: "other".into(),
            title: "文件夹与其它".into(),
            rule: ZoneRule::Other,
            x: 28,
            y: 56,
            width: 268,
            height: 270,
            rolled_up: false,
            opacity: ZONE_DEFAULT_OPACITY,
            sort_order: ZoneSortOrder::Name,
            minimal_bg: false,
        }
    }
}

impl DesktopZoneConfig {
    pub fn normalize(&mut self) {
        if self.title.trim().is_empty() {
            self.title = "未命名分区".into();
        }
        self.width = self.width.clamp(ZONE_MIN_WIDTH, ZONE_MAX_WIDTH);
        self.height = self.height.clamp(ZONE_MIN_HEIGHT, ZONE_MAX_HEIGHT);
        if !self.opacity.is_finite() {
            self.opacity = ZONE_DEFAULT_OPACITY;
        }
        self.opacity = self.opacity.clamp(0.40, 1.0);
    }
}

/// Default 4-zone clean desktop grid:
/// 1. 常用应用 (Apps)
/// 2. 文档资料 (Docs)
/// 3. 图片素材 (Media)
/// 4. 文件夹与其它 (Other)
pub fn default_desktop_zones() -> Vec<DesktopZoneConfig> {
    vec![
        DesktopZoneConfig {
            id: "apps".into(),
            title: "常用应用".into(),
            rule: ZoneRule::Apps,
            x: 28,
            y: 56,
            width: 268,
            height: 276,
            rolled_up: false,
            opacity: ZONE_DEFAULT_OPACITY,
            sort_order: ZoneSortOrder::Name,
            minimal_bg: false,
        },
        DesktopZoneConfig {
            id: "docs".into(),
            title: "文档资料".into(),
            rule: ZoneRule::Docs,
            x: 312,
            y: 56,
            width: 268,
            height: 276,
            rolled_up: false,
            opacity: ZONE_DEFAULT_OPACITY,
            sort_order: ZoneSortOrder::Name,
            minimal_bg: false,
        },
        DesktopZoneConfig {
            id: "media".into(),
            title: "图片素材".into(),
            rule: ZoneRule::Media,
            x: 28,
            y: 348,
            width: 268,
            height: 256,
            rolled_up: false,
            opacity: ZONE_DEFAULT_OPACITY,
            sort_order: ZoneSortOrder::Name,
            minimal_bg: false,
        },
        DesktopZoneConfig {
            id: "other".into(),
            title: "文件夹与其它".into(),
            rule: ZoneRule::Other,
            x: 312,
            y: 348,
            width: 268,
            height: 256,
            rolled_up: false,
            opacity: ZONE_DEFAULT_OPACITY,
            sort_order: ZoneSortOrder::Name,
            minimal_bg: false,
        },
    ]
}

/// Top-level persisted configuration for Desktop Smart Organizer Zones.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopZonesConfig {
    /// Master switch for showing desktop organizer zone windows.
    pub enabled: bool,
    /// When true (and `enabled == true`), hides Windows' native desktop icons so zones
    /// take over cleanly; always automatically restored on disable or graceful app exit.
    #[serde(default = "default_true")]
    pub hide_native_icons: bool,
    /// Hovering a rolled-up ("卷帘折叠") zone header smoothly peeks its contents.
    #[serde(default = "default_true")]
    pub hover_peek_rolled_up: bool,
    /// Categorized zones rendered on the desktop layer.
    pub zones: Vec<DesktopZoneConfig>,
    /// Manual overrides: `lowercased_filename -> zone_id` when a user drags/moves an item
    /// into a specific zone.
    #[serde(default)]
    pub manual_overrides: HashMap<String, String>,
}

impl Default for DesktopZonesConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            hide_native_icons: true,
            hover_peek_rolled_up: true,
            zones: default_desktop_zones(),
            manual_overrides: HashMap::new(),
        }
    }
}

impl DesktopZonesConfig {
    pub fn normalize(&mut self) {
        if self.zones.is_empty() {
            self.zones = default_desktop_zones();
        }
        if self.zones.len() > MAX_DESKTOP_ZONES {
            self.zones.truncate(MAX_DESKTOP_ZONES);
        }
        let mut seen = HashSet::new();
        for (idx, z) in self.zones.iter_mut().enumerate() {
            if z.id.trim().is_empty() || !seen.insert(z.id.clone()) {
                z.id = format!("zone-{}", idx + 1);
                seen.insert(z.id.clone());
            }
            z.normalize();
        }
        self.manual_overrides
            .retain(|k, zid| !k.trim().is_empty() && seen.contains(zid));
    }

    pub fn reset_default_layout(&mut self) {
        let defaults = default_desktop_zones();
        for def in defaults {
            if let Some(existing) = self.zones.iter_mut().find(|z| z.id == def.id) {
                existing.x = def.x;
                existing.y = def.y;
                existing.width = def.width;
                existing.height = def.height;
                existing.rolled_up = false;
            } else {
                self.zones.push(def);
            }
        }
        self.normalize();
    }

    /// Arranges all zones in a clean non-overlapping grid fitted to the monitor work area.
    pub fn layout_for_work_area(&mut self, left: i32, top: i32, right: i32, bottom: i32) {
        if self.zones.is_empty() {
            self.zones = default_desktop_zones();
        }
        let work_w = (right - left).max(640);
        let work_h = (bottom - top).max(480);
        let margin_x = 24;
        let margin_top = 56;
        let margin_bot = 24;
        let gap = 14;
        let cols = if self.zones.len() <= 2 { 1 } else { 2 };
        let rows = self.zones.len().div_ceil(cols).max(1) as i32;
        let zone_w = ((work_w - margin_x * 2 - gap * (cols as i32 - 1)) / 4).clamp(248, 300);
        let avail_h = (work_h - margin_top - margin_bot - gap * (rows - 1)).max(rows * ZONE_MIN_HEIGHT);
        let zone_h = (avail_h / rows).clamp(210, 310);

        for (idx, z) in self.zones.iter_mut().enumerate() {
            let col = (idx % cols) as i32;
            let row = (idx / cols) as i32;
            z.x = left + margin_x + col * (zone_w + gap);
            z.y = top + margin_top + row * (zone_h + gap);
            z.width = zone_w;
            z.height = zone_h;
            z.rolled_up = false;
        }
        self.normalize();
    }

    /// Sets roll-up ("卷帘折叠") state on every configured zone at once.
    pub fn set_all_rolled_up(&mut self, rolled_up: bool) {
        for z in &mut self.zones {
            z.rolled_up = rolled_up;
        }
    }

    pub fn add_custom_zone(&mut self, title: String) -> Option<String> {
        if self.zones.len() >= MAX_DESKTOP_ZONES {
            return None;
        }
        let mut num = self.zones.len() + 1;
        let id = loop {
            let candidate = format!("custom-{num}");
            if !self.zones.iter().any(|z| z.id == candidate) {
                break candidate;
            }
            num += 1;
        };
        let offset = (self.zones.len() as i32 % 4) * 28;
        self.zones.push(DesktopZoneConfig {
            id: id.clone(),
            title: if title.trim().is_empty() {
                format!("自定义分区 {num}")
            } else {
                title.trim().to_string()
            },
            rule: ZoneRule::Custom {
                extensions: Vec::new(),
                include_dirs: false,
            },
            x: 596 + offset,
            y: 56 + offset,
            width: 268,
            height: 256,
            rolled_up: false,
            opacity: ZONE_DEFAULT_OPACITY,
            sort_order: ZoneSortOrder::Name,
            minimal_bg: false,
        });
        self.normalize();
        Some(id)
    }

    pub fn remove_zone(&mut self, zone_id: &str) -> bool {
        if self.zones.len() <= 1 {
            return false;
        }
        let before = self.zones.len();
        self.zones.retain(|z| z.id != zone_id);
        self.manual_overrides.retain(|_, zid| zid != zone_id);
        self.zones.len() != before
    }
}

/// One real file, folder, or shortcut discovered on the Windows Desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopEntry {
    pub path: PathBuf,
    pub file_name: String,
    pub display_name: String,
    pub ext_lower: String,
    pub is_dir: bool,
    pub is_public: bool,
    pub size_bytes: u64,
    pub modified_ms: i64,
    /// Highlighted briefly when newly created on the desktop after initial scan.
    pub is_new: bool,
}

impl DesktopEntry {
    pub fn override_key(&self) -> String {
        self.file_name.to_ascii_lowercase()
    }
}

/// Returns true for Windows system metadata / Office lock files that should never appear in zones.
pub fn is_ignored_desktop_file(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    lower == "desktop.ini"
        || lower == "thumbs.db"
        || lower == ".ds_store"
        || lower.starts_with("~$")
        || lower.ends_with(".tmp")
}

/// Strips `.lnk` / `.url` / `.appref-ms` suffixes for clean desktop icon labels.
pub fn clean_desktop_display_name(file_name: &str, is_dir: bool) -> String {
    if is_dir {
        return file_name.to_string();
    }
    let lower = file_name.to_ascii_lowercase();
    for suffix in [".lnk", ".url", ".appref-ms"] {
        if lower.ends_with(suffix) && file_name.len() > suffix.len() {
            return file_name[..file_name.len() - suffix.len()].to_string();
        }
    }
    file_name.to_string()
}

/// Scans user desktop and public desktop directories (compatible with OneDrive redirection),
/// ignoring hidden system files and deduplicating by filename (user desktop takes precedence).
pub fn scan_desktop_dirs(
    user_dir: Option<&Path>,
    public_dir: Option<&Path>,
    previously_seen: Option<&HashSet<String>>,
) -> Vec<DesktopEntry> {
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut out = Vec::new();

    for (dir_opt, is_public) in [(user_dir, false), (public_dir, true)] {
        let Some(dir) = dir_opt else {
            continue;
        };
        let Ok(read_dir) = fs::read_dir(dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let file_name = entry.file_name().to_string_lossy().to_string();
            if file_name.is_empty() || is_ignored_desktop_file(&file_name) {
                continue;
            }
            let key = file_name.to_ascii_lowercase();
            if !seen_names.insert(key.clone()) {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let is_dir = meta.is_dir();
            let size_bytes = if is_dir { 0 } else { meta.len() };
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            let ext_lower = if is_dir {
                String::new()
            } else {
                path.extension()
                    .and_then(|s| s.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default()
            };
            let display_name = clean_desktop_display_name(&file_name, is_dir);
            let is_new = previously_seen.is_some_and(|prev| !prev.contains(&key));
            out.push(DesktopEntry {
                path,
                file_name,
                display_name,
                ext_lower,
                is_dir,
                is_public,
                size_bytes,
                modified_ms,
                is_new,
            });
        }
    }

    // Show newly dropped desktop items first, then folders, then alphabetical by display name.
    out.sort_by(|a, b| {
        b.is_new
            .cmp(&a.is_new)
            .then_with(|| b.is_dir.cmp(&a.is_dir))
            .then_with(|| {
                a.display_name
                    .to_ascii_lowercase()
                    .cmp(&b.display_name.to_ascii_lowercase())
            })
    });
    out
}

/// Resolves which zone ID an entry belongs to, honoring manual user overrides first.
pub fn classify_entry(
    entry: &DesktopEntry,
    zones: &[DesktopZoneConfig],
    manual_overrides: &HashMap<String, String>,
) -> String {
    let key = entry.override_key();
    if let Some(override_zone) = manual_overrides.get(&key) {
        if zones.iter().any(|z| &z.id == override_zone) {
            return override_zone.clone();
        }
    }
    // Check specific rules before the catch-all `ZoneRule::Other`
    for z in zones {
        if z.rule != ZoneRule::Other && z.rule.matches(entry) {
            return z.id.clone();
        }
    }
    if let Some(other) = zones.iter().find(|z| z.rule == ZoneRule::Other) {
        return other.id.clone();
    }
    zones
        .last()
        .map(|z| z.id.clone())
        .unwrap_or_else(|| "other".to_string())
}

/// Groups desktop entries into their assigned zone IDs (initializing every configured zone).
pub fn group_entries_by_zone(
    entries: &[DesktopEntry],
    zones: &[DesktopZoneConfig],
    manual_overrides: &HashMap<String, String>,
) -> HashMap<String, Vec<DesktopEntry>> {
    let mut map: HashMap<String, Vec<DesktopEntry>> = zones
        .iter()
        .map(|z| (z.id.clone(), Vec::new()))
        .collect();
    for entry in entries {
        let zid = classify_entry(entry, zones, manual_overrides);
        map.entry(zid).or_default().push(entry.clone());
    }
    for z in zones {
        if let Some(list) = map.get_mut(&z.id) {
            z.sort_order.sort_entries(list);
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn classifies_default_four_zones_and_honors_manual_overrides() {
        let user_dir = tempdir().unwrap();
        let pub_dir = tempdir().unwrap();

        fs::write(user_dir.path().join("desktop.ini"), b"hidden").unwrap();
        fs::write(user_dir.path().join("~$draft.docx"), b"lock").unwrap();
        fs::write(pub_dir.path().join("WeChat.lnk"), b"lnk").unwrap();
        fs::write(user_dir.path().join("Q4-Report.pdf"), b"pdf").unwrap();
        fs::write(user_dir.path().join("HeroBanner.png"), b"png").unwrap();
        fs::create_dir(user_dir.path().join("ProjectAssets")).unwrap();

        let entries = scan_desktop_dirs(Some(user_dir.path()), Some(pub_dir.path()), None);
        assert_eq!(entries.len(), 4);
        let wechat = entries.iter().find(|e| e.file_name == "WeChat.lnk").unwrap();
        assert_eq!(wechat.display_name, "WeChat");

        let cfg = DesktopZonesConfig::default();
        let grouped = group_entries_by_zone(&entries, &cfg.zones, &cfg.manual_overrides);
        assert_eq!(grouped["apps"].len(), 1);
        assert_eq!(grouped["docs"].len(), 1);
        assert_eq!(grouped["media"].len(), 1);
        assert_eq!(grouped["other"].len(), 1);

        // Manual override moves Q4-Report.pdf into "apps"
        let mut overrides = HashMap::new();
        overrides.insert("q4-report.pdf".to_string(), "apps".to_string());
        let grouped2 = group_entries_by_zone(&entries, &cfg.zones, &overrides);
        assert_eq!(grouped2["apps"].len(), 2);
        assert_eq!(grouped2["docs"].len(), 0);
    }

    #[test]
    fn detects_newly_added_desktop_files_and_normalizes_config() {
        let user_dir = tempdir().unwrap();
        fs::write(user_dir.path().join("old.txt"), b"1").unwrap();
        let first = scan_desktop_dirs(Some(user_dir.path()), None, None);
        let known: HashSet<String> = first.iter().map(|e| e.override_key()).collect();

        fs::write(user_dir.path().join("fresh.png"), b"2").unwrap();
        let second = scan_desktop_dirs(Some(user_dir.path()), None, Some(&known));
        assert_eq!(second[0].file_name, "fresh.png");
        assert!(second[0].is_new);
        assert!(!second[1].is_new);

        let mut cfg = DesktopZonesConfig {
            zones: Vec::new(),
            manual_overrides: HashMap::from([("x.txt".into(), "nonexistent".into())]),
            ..Default::default()
        };
        cfg.normalize();
        assert_eq!(cfg.zones.len(), 4);
        assert!(cfg.manual_overrides.is_empty());
    }
}
