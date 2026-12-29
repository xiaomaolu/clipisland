use crate::desktop_zones::DesktopZonesConfig;
use crate::model::Result;
use crate::widgets::DesktopWidgetsConfig;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

impl Default for ThemeMode {
    fn default() -> Self {
        Self::System
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryConfig {
    pub total_limit: usize,
    pub image_limit: usize,
    pub rich_limit: usize,
    pub file_limit: usize,
    pub favorite_limit: usize,
    pub dedup_window_secs: u64,
    pub max_text_bytes: usize,
    pub max_image_bytes: usize,
    pub save_rich_text: bool,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            total_limit: 100,
            image_limit: 50,
            rich_limit: 50,
            file_limit: 200,
            favorite_limit: 100,
            dedup_window_secs: 30,
            max_text_bytes: 1024 * 1024,      // 1 MB
            max_image_bytes: 32 * 1024 * 1024, // 32 MB
            save_rich_text: true,
        }
    }
}

/// What live dynamic data is displayed on the collapsed Dynamic Island pill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum IslandPillMode {
    /// Compact brand icon capsule only.
    Icon,
    /// Live network speed (`↓ / ↑`).
    NetSpeed,
    /// Live CPU & RAM telemetry (`CPU · 内存`).
    #[default]
    SysMonitor,
    /// Live local weather (`多云 24°`).
    Weather,
    /// Smart auto-rotation across NetSpeed, SysMonitor, and Weather.
    Cycle,
}

impl IslandPillMode {
    pub const ALL: [IslandPillMode; 5] = [
        IslandPillMode::Icon,
        IslandPillMode::SysMonitor,
        IslandPillMode::NetSpeed,
        IslandPillMode::Weather,
        IslandPillMode::Cycle,
    ];

    pub fn label(self) -> &'static str {
        match self {
            IslandPillMode::Icon => "仅图标",
            IslandPillMode::SysMonitor => "系统监测",
            IslandPillMode::NetSpeed => "实时网速",
            IslandPillMode::Weather => "实时天气",
            IslandPillMode::Cycle => "智能轮播",
        }
    }

    pub fn needs_net(self) -> bool {
        matches!(self, IslandPillMode::NetSpeed | IslandPillMode::Cycle)
    }

    pub fn needs_sys(self) -> bool {
        matches!(self, IslandPillMode::SysMonitor | IslandPillMode::Cycle)
    }

    pub fn needs_weather(self) -> bool {
        matches!(self, IslandPillMode::Weather | IslandPillMode::Cycle)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TriggerConfig {
    /// Independent of edge activation. With both disabled only explicit commands open the island.
    pub show_icon: bool,
    /// When `show_icon` is false, keep a sleek translucent electric-blue top-edge bar
    /// (click-through, with hover/dwell animation) so the user always knows where ClipIsland sits.
    #[serde(default = "default_true")]
    pub show_edge_bar: bool,
    pub icon_only: bool,
    /// Live telemetry / dynamic data shown on the collapsed island pill.
    #[serde(default)]
    pub pill_mode: IslandPillMode,
    pub anchor_percent: i32,
    /// Width in screen pixels. Zero preserves the original full-width edge.
    pub edge_width_px: i32,
    pub enabled: bool,
    pub edge_height_px: i32,
    pub dwell_ms: u64,
    pub flick_enabled: bool,
    pub flick_velocity_px_per_sec: f32,
    pub auto_hide_ms: u64,
    pub disable_in_fullscreen: bool,
    pub disable_in_rdp: bool,
    pub follow_cursor_x: bool,
}

impl TriggerConfig {
    /// All coordinates are relative to this monitor, including on secondary displays.
    pub fn anchor(&self, width: i32) -> i32 {
        width * self.anchor_percent.clamp(0, 100) / 100
    }

    /// Returns `(left_px, span_px)` of the top-edge trigger zone in monitor-local screen pixels.
    pub fn edge_bounds(&self, width: i32) -> (i32, i32) {
        let w = width.max(1);
        let span = if self.edge_width_px <= 0 {
            w
        } else {
            self.edge_width_px.clamp(40, w)
        };
        let left = (self.anchor(w) - span / 2).clamp(0, w - span);
        (left, span)
    }

    pub fn edge_contains(&self, x: i32, y: i32, width: i32) -> bool {
        if self.show_icon && self.icon_only {
            return false;
        }
        let (left, span) = self.edge_bounds(width);
        let h = self.edge_height_px.clamp(1, 32);
        (left..left + span).contains(&x) && (0..h).contains(&y)
    }

    /// True when the collapsed window has a visible presence (either the Dynamic Island pill
    /// or the hidden-mode blue top-edge indicator bar).
    pub fn has_visible_collapsed_surface(&self) -> bool {
        self.show_icon || self.show_edge_bar
    }
}

impl Default for TriggerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            show_icon: true,
            show_edge_bar: true,
            icon_only: false,
            pill_mode: IslandPillMode::SysMonitor,
            anchor_percent: 50,
            edge_width_px: 0,
            edge_height_px: 6,
            dwell_ms: 160,
            flick_enabled: true,
            flick_velocity_px_per_sec: 1100.0,
            auto_hide_ms: 350,
            disable_in_fullscreen: true,
            disable_in_rdp: true,
            follow_cursor_x: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyConfig {
    pub mask_by_default: bool,
    pub encrypt_db: bool,
    pub excluded_processes: Vec<String>,
    pub excluded_title_keywords: Vec<String>,
    pub excluded_path_prefixes: Vec<String>,
    pub secure_delete_temp: bool,
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            mask_by_default: true,
            encrypt_db: false,
            excluded_processes: vec![
                "1password.exe".into(),
                "keepass.exe".into(),
                "keepassxc.exe".into(),
                "bitwarden.exe".into(),
                "lastpass.exe".into(),
                "dashlane.exe".into(),
                "enpass.exe".into(),
                "consent.exe".into(),
            ],
            excluded_title_keywords: vec![
                "1password".into(),
                "bitwarden".into(),
                "keepass".into(),
                "网银".into(),
                "网上银行".into(),
                "密码管理".into(),
                "private browsing".into(),
                "inprivate".into(),
            ],
            excluded_path_prefixes: Vec::new(),
            secure_delete_temp: false,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PerformanceConfig {
    pub low_power: bool,
    pub animations_enabled: bool,
    pub thumb_cache_max_bytes: u64,
    pub preview_text_max_bytes: usize,
    #[serde(default = "default_true")]
    pub ocr_enabled: bool,
}

impl Default for PerformanceConfig {
    fn default() -> Self {
        Self {
            low_power: false,
            animations_enabled: true,
            thumb_cache_max_bytes: 128 * 1024 * 1024, // 128 MB
            preview_text_max_bytes: 5 * 1024 * 1024,  // 5 MB
            ocr_enabled: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayoutMode {
    Vertical,
    Horizontal,
}

impl Default for LayoutMode {
    fn default() -> Self {
        Self::Vertical
    }
}

fn default_bg_opacity_percent() -> u8 {
    100
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub theme: ThemeMode,
    #[serde(default)]
    pub layout_mode: LayoutMode,
    pub accent_color: String,
    pub reduce_transparency: bool,
    /// Panel background opacity percentage (`40..=100`, default `100` = fully opaque).
    #[serde(default = "default_bg_opacity_percent")]
    pub bg_opacity_percent: u8,
    pub expanded_height_px: i32,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Light,
            layout_mode: LayoutMode::Vertical,
            accent_color: "#4C9AFF".into(),
            reduce_transparency: false,
            bg_opacity_percent: 100,
            expanded_height_px: 540,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    pub open: String,
    pub pause: String,
    #[serde(default = "default_true")]
    pub auto_paste: bool,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            open: "Alt+V".into(),
            pause: "Ctrl+Shift+Alt+V".into(),
            auto_paste: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub island_banner: bool,
    pub banner_duration_ms: u64,
    #[serde(default = "default_true")]
    pub mute_in_fullscreen: bool,
    pub do_not_disturb: bool,
    /// Automatically stack / collapse repetitive notifications from the same app + topic.
    #[serde(default = "default_true")]
    pub group_duplicates: bool,
    pub max_items: usize,
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            island_banner: true,
            banner_duration_ms: 4500,
            mute_in_fullscreen: true,
            do_not_disturb: false,
            group_duplicates: true,
            max_items: 60,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ShelfConfig {
    /// Enable dragging files to the top edge to park them in the temporary Drop Shelf.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Automatically remove items from the shelf right after dragging them out.
    pub auto_clear_after_drag: bool,
}

impl Default for ShelfConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_clear_after_drag: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub autostart: bool,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    /// Whether the one-time desktop shortcut prompt has already been shown (portable build).
    #[serde(default)]
    pub desktop_shortcut_prompted: bool,
    pub portable_mode: bool,
    pub data_dir: Option<PathBuf>,
    pub history: HistoryConfig,
    pub trigger: TriggerConfig,
    pub privacy: PrivacyConfig,
    pub performance: PerformanceConfig,
    pub appearance: AppearanceConfig,
    pub hotkey: HotkeyConfig,
    /// Windows notification center integration & Dynamic Island live banners.
    #[serde(default)]
    pub notifications: NotificationConfig,
    /// Top temporary file staging tray (Drop Shelf).
    #[serde(default)]
    pub shelf: ShelfConfig,
    /// Desktop tabs (free-floating text / data cards) placed on the desktop.
    pub desktop_widgets: DesktopWidgetsConfig,
    /// Smart categorized desktop organizer zones with roll-up folding.
    #[serde(default)]
    pub desktop_zones: DesktopZonesConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            autostart: false,
            auto_check_updates: true,
            desktop_shortcut_prompted: false,
            portable_mode: false,
            data_dir: None,
            history: HistoryConfig::default(),
            trigger: TriggerConfig::default(),
            privacy: PrivacyConfig::default(),
            performance: PerformanceConfig::default(),
            appearance: AppearanceConfig::default(),
            hotkey: HotkeyConfig::default(),
            notifications: NotificationConfig::default(),
            shelf: ShelfConfig::default(),
            desktop_widgets: DesktopWidgetsConfig::default(),
            desktop_zones: DesktopZonesConfig::default(),
        }
    }
}

impl AppConfig {
    /// Clamps configurable values to PRD-mandated safe ranges.
    pub fn normalize(&mut self) {
        self.history.total_limit = self.history.total_limit.clamp(20, 1000);
        self.history.image_limit = self.history.image_limit.clamp(5, self.history.total_limit);
        self.history.rich_limit = self.history.rich_limit.clamp(5, self.history.total_limit);
        self.history.file_limit = self.history.file_limit.clamp(10, 1000);
        self.history.favorite_limit = self.history.favorite_limit.clamp(10, 1000);

        self.trigger.anchor_percent = self.trigger.anchor_percent.clamp(0, 100);
        self.trigger.edge_width_px = self.trigger.edge_width_px.clamp(0, 16384);
        self.trigger.edge_height_px = self.trigger.edge_height_px.clamp(2, 16);
        self.trigger.dwell_ms = self.trigger.dwell_ms.clamp(0, 500);
        self.trigger.auto_hide_ms = self.trigger.auto_hide_ms.clamp(100, 1500);

        self.appearance.bg_opacity_percent = self.appearance.bg_opacity_percent.clamp(40, 100);
        self.appearance.expanded_height_px = self.appearance.expanded_height_px.clamp(380, 760);
        self.notifications.banner_duration_ms =
            self.notifications.banner_duration_ms.clamp(2000, 10000);
        self.notifications.max_items = self.notifications.max_items.clamp(20, 200);
        self.desktop_widgets.normalize();
        self.desktop_zones.normalize();
    }

    pub fn load_or_default(path: &Path) -> Self {
        if let Ok(raw) = fs::read_to_string(path) {
            if let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&raw) {
                cfg.normalize();
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut normalized = self.clone();
        normalized.normalize();
        let json = serde_json::to_string_pretty(&normalized)?;
        let staged = path.with_extension("json.tmp");
        fs::write(&staged, json)?;
        fs::rename(staged, path)?;
        Ok(())
    }

    /// Resolves `%LOCALAPPDATA%/ClipIsland` (or portable/custom directory).
    pub fn resolve_data_dir(&self) -> PathBuf {
        if let Some(custom) = &self.data_dir {
            return custom.clone();
        }
        if self.portable_mode {
            if let Ok(exe) = std::env::current_exe() {
                if let Some(dir) = exe.parent() {
                    return dir.join("ClipIslandData");
                }
            }
        }
        if let Some(proj) = directories::ProjectDirs::from("", "", "ClipIsland") {
            return proj.data_local_dir().to_path_buf();
        }
        PathBuf::from("ClipIslandData")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appearance_defaults_to_opaque_light_and_clamps_opacity() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.appearance.theme, ThemeMode::Light);
        assert_eq!(cfg.appearance.bg_opacity_percent, 100);

        cfg.appearance.bg_opacity_percent = 10;
        cfg.normalize();
        assert_eq!(cfg.appearance.bg_opacity_percent, 40);

        cfg.appearance.bg_opacity_percent = 180;
        cfg.normalize();
        assert_eq!(cfg.appearance.bg_opacity_percent, 100);

        // Legacy JSON missing bg_opacity_percent should default to 100
        let legacy: AppearanceConfig =
            serde_json::from_str(r#"{"theme":"light"}"#).expect("parse legacy appearance");
        assert_eq!(legacy.bg_opacity_percent, 100);
    }
}
