use crate::desktop_zones::DesktopZonesConfig;
use crate::file_search::FileSearchConfig;
use crate::model::Result;
use crate::popup_blocker::PopupBlockerConfig;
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

pub const EDGE_BAR_MIN_WIDTH: i32 = 24;
pub const EDGE_BAR_MAX_WIDTH: i32 = 480;
pub const EDGE_BAR_DEFAULT_WIDTH: i32 = 68;

pub const EDGE_BAR_MIN_HEIGHT: i32 = 2;
pub const EDGE_BAR_MAX_HEIGHT: i32 = 16;
pub const EDGE_BAR_DEFAULT_HEIGHT: i32 = 4;

pub const EDGE_BAR_DEFAULT_COLOR: &str = "#3D91FF";

fn default_edge_bar_width() -> i32 {
    EDGE_BAR_DEFAULT_WIDTH
}

fn default_edge_bar_height() -> i32 {
    EDGE_BAR_DEFAULT_HEIGHT
}

fn default_edge_bar_color() -> String {
    EDGE_BAR_DEFAULT_COLOR.to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TriggerConfig {
    /// Independent of edge activation. With both disabled only explicit commands open the island.
    pub show_icon: bool,
    /// When `show_icon` is false, keep a sleek translucent top-edge bar
    /// (click-through, with hover/dwell animation) so the user always knows where ClipIsland sits.
    #[serde(default = "default_true")]
    pub show_edge_bar: bool,
    /// Visual length of the hidden-mode top-edge indicator bar in logical DIPs (`24..=480`).
    #[serde(default = "default_edge_bar_width")]
    pub edge_bar_width_px: i32,
    /// Visual thickness/height of the hidden-mode top-edge indicator bar in logical DIPs (`2..=16`).
    #[serde(default = "default_edge_bar_height")]
    pub edge_bar_height_px: i32,
    /// Hex color (`#RRGGBB`) of the hidden-mode top-edge indicator bar.
    #[serde(default = "default_edge_bar_color")]
    pub edge_bar_color: String,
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

    /// Returns `(left_px, bar_w_px)` of the visual indicator bar centered on `anchor`.
    pub fn edge_bar_bounds(&self, width: i32) -> (i32, i32) {
        let w = width.max(1);
        let bar_w = self
            .edge_bar_width_px
            .clamp(EDGE_BAR_MIN_WIDTH, EDGE_BAR_MAX_WIDTH)
            .min(w);
        let left = (self.anchor(w) - bar_w / 2).clamp(0, w - bar_w);
        (left, bar_w)
    }

    /// Resolves `edge_bar_color` into `[r, g, b, alpha]` floats (`0.0..=1.0`).
    pub fn edge_bar_rgba(&self, alpha: f32) -> [f32; 4] {
        crate::widgets::hex_to_rgba(&self.edge_bar_color, [0.239, 0.569, 1.0], alpha)
    }

    pub fn edge_contains(&self, x: i32, y: i32, width: i32) -> bool {
        if self.show_icon && self.icon_only {
            return false;
        }
        let (left, span) = self.edge_bounds(width);
        let h = self.edge_height_px.clamp(1, 32);
        if (left..left + span).contains(&x) && (0..h).contains(&y) {
            return true;
        }
        // When the hidden-mode indicator bar is visible and configured wider/taller than the raw
        // hot-zone, hovering directly over the visible indicator bar itself also counts.
        if !self.show_icon && self.show_edge_bar {
            let (bar_left, bar_w) = self.edge_bar_bounds(width);
            let bar_hit_h = self
                .edge_bar_height_px
                .clamp(EDGE_BAR_MIN_HEIGHT, EDGE_BAR_MAX_HEIGHT)
                + 3;
            if (bar_left..bar_left + bar_w).contains(&x) && (0..bar_hit_h).contains(&y) {
                return true;
            }
        }
        false
    }

    /// True when the collapsed window has a visible presence (either the Dynamic Island pill
    /// or the hidden-mode top-edge indicator bar).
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
            edge_bar_width_px: EDGE_BAR_DEFAULT_WIDTH,
            edge_bar_height_px: EDGE_BAR_DEFAULT_HEIGHT,
            edge_bar_color: EDGE_BAR_DEFAULT_COLOR.to_string(),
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
    #[serde(default = "default_file_search_hotkey")]
    pub file_search: String,
    pub quick_note: String,
    #[serde(default = "default_true")]
    pub auto_paste: bool,
    pub remember_view: bool,
}

fn default_file_search_hotkey() -> String {
    "Ctrl+Alt+F".into()
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            open: "Alt+V".into(),
            pause: "Ctrl+Shift+Alt+V".into(),
            file_search: default_file_search_hotkey(),
            quick_note: "Off".into(),
            auto_paste: true,
            remember_view: false,
        }
    }
}

/// How per-app notification takeover filtering is evaluated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NotificationAppFilterMode {
    /// Take over notifications from every app except those explicitly disabled.
    #[default]
    AllExceptDisabled,
    /// Only take over notifications from apps explicitly enabled by the user.
    OnlyEnabled,
}

/// Curated common Windows apps surfaced in the per-app notification filter list alongside
/// dynamically discovered apps that have sent notifications.
pub const COMMON_NOTIFICATION_APPS: &[&str] = &[
    "微信",
    "企业微信",
    "QQ",
    "飞书",
    "钉钉",
    "Chrome",
    "Edge",
    "VS Code",
    "Telegram",
    "Discord",
    "Outlook",
    "Windows 系统",
];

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
    /// Per-app takeover mode: block-list (`AllExceptDisabled`) or allow-list (`OnlyEnabled`).
    #[serde(default)]
    pub app_filter_mode: NotificationAppFilterMode,
    /// Apps whose notifications are ignored when `app_filter_mode == AllExceptDisabled`.
    #[serde(default)]
    pub disabled_apps: Vec<String>,
    /// Apps whose notifications are accepted when `app_filter_mode == OnlyEnabled`.
    #[serde(default)]
    pub enabled_apps: Vec<String>,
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
            app_filter_mode: NotificationAppFilterMode::AllExceptDisabled,
            disabled_apps: Vec::new(),
            enabled_apps: vec![
                "微信".to_string(),
                "企业微信".to_string(),
                "QQ".to_string(),
                "飞书".to_string(),
                "钉钉".to_string(),
            ],
        }
    }
}

fn app_name_eq(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

fn dedup_app_list(list: &mut Vec<String>) {
    let mut out: Vec<String> = Vec::with_capacity(list.len());
    for raw in list.drain(..) {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if !out.iter().any(|existing| app_name_eq(existing, t)) {
            out.push(t.to_string());
        }
    }
    *list = out;
}

impl NotificationConfig {
    pub fn normalize(&mut self) {
        self.banner_duration_ms = self.banner_duration_ms.clamp(2000, 10000);
        self.max_items = self.max_items.clamp(20, 200);
        dedup_app_list(&mut self.disabled_apps);
        dedup_app_list(&mut self.enabled_apps);
    }

    /// Returns whether notifications from `app_name` should be taken over by ClipIsland.
    /// Internal ClipIsland notifications (such as nightly calendar digests) always pass through.
    pub fn is_app_allowed(&self, app_name: &str) -> bool {
        let t = app_name.trim();
        if t.is_empty() || t == "布吉岛" || t == "布吉岛 · 日历复盘" {
            return true;
        }
        match self.app_filter_mode {
            NotificationAppFilterMode::AllExceptDisabled => {
                !self.disabled_apps.iter().any(|d| app_name_eq(d, t))
            }
            NotificationAppFilterMode::OnlyEnabled => {
                self.enabled_apps.iter().any(|e| app_name_eq(e, t))
            }
        }
    }

    /// Explicitly enables or disables notification takeover for `app_name` under the current mode.
    pub fn set_app_allowed(&mut self, app_name: &str, allowed: bool) {
        let t = app_name.trim();
        if t.is_empty() || t == "布吉岛" || t == "布吉岛 · 日历复盘" {
            return;
        }
        match self.app_filter_mode {
            NotificationAppFilterMode::AllExceptDisabled => {
                if allowed {
                    self.disabled_apps.retain(|d| !app_name_eq(d, t));
                } else if !self.disabled_apps.iter().any(|d| app_name_eq(d, t)) {
                    self.disabled_apps.push(t.to_string());
                }
            }
            NotificationAppFilterMode::OnlyEnabled => {
                if allowed {
                    if !self.enabled_apps.iter().any(|e| app_name_eq(e, t)) {
                        self.enabled_apps.push(t.to_string());
                    }
                } else {
                    self.enabled_apps.retain(|e| !app_name_eq(e, t));
                }
            }
        }
    }

    /// Toggles takeover state for `app_name` and returns the new allowed state.
    pub fn toggle_app_allowed(&mut self, app_name: &str) -> bool {
        let next = !self.is_app_allowed(app_name);
        self.set_app_allowed(app_name, next);
        next
    }

    /// Merges dynamically discovered apps, user-configured apps, and common presets into a stable,
    /// deduplicated list for display in Settings.
    pub fn merged_known_apps(&self, seen_apps: &[String]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut push_unique = |name: &str| {
            let t = name.trim();
            if t.is_empty() || t == "布吉岛" || t == "布吉岛 · 日历复盘" {
                return;
            }
            if !out.iter().any(|existing| app_name_eq(existing, t)) {
                out.push(t.to_string());
            }
        };
        for s in seen_apps {
            push_unique(s);
        }
        for s in &self.disabled_apps {
            push_unique(s);
        }
        for s in &self.enabled_apps {
            push_unique(s);
        }
        for &s in COMMON_NOTIFICATION_APPS {
            push_unique(s);
        }
        out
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
    /// Native event-driven Windows popup ad blocker ("弹窗拦截").
    #[serde(default)]
    pub popup_blocker: PopupBlockerConfig,
    /// Built-in NTFS MFT/USN instant local file search service ("极速文件搜索").
    #[serde(default)]
    pub file_search: FileSearchConfig,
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
            popup_blocker: PopupBlockerConfig::default(),
            file_search: FileSearchConfig::default(),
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
        self.trigger.edge_bar_width_px = self
            .trigger
            .edge_bar_width_px
            .clamp(EDGE_BAR_MIN_WIDTH, EDGE_BAR_MAX_WIDTH);
        self.trigger.edge_bar_height_px = self
            .trigger
            .edge_bar_height_px
            .clamp(EDGE_BAR_MIN_HEIGHT, EDGE_BAR_MAX_HEIGHT);
        self.trigger.edge_bar_color = crate::widgets::normalize_hex_color(
            &self.trigger.edge_bar_color,
            EDGE_BAR_DEFAULT_COLOR,
        );
        self.trigger.dwell_ms = self.trigger.dwell_ms.clamp(0, 500);
        self.trigger.auto_hide_ms = self.trigger.auto_hide_ms.clamp(100, 1500);

        self.appearance.bg_opacity_percent = self.appearance.bg_opacity_percent.clamp(40, 100);
        self.appearance.expanded_height_px = self.appearance.expanded_height_px.clamp(380, 760);
        self.notifications.normalize();
        self.desktop_widgets.normalize();
        self.desktop_zones.normalize();
        self.popup_blocker.normalize();
        self.file_search.normalize();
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
    fn legacy_hotkeys_keep_user_bindings_and_do_not_claim_quick_note() {
        let cfg: HotkeyConfig = serde_json::from_str(r#"{"open":"Alt+Q","file_search":"Off"}"#).unwrap();
        assert_eq!(cfg.open, "Alt+Q");
        assert_eq!(cfg.file_search, "Off");
        assert_eq!(cfg.quick_note, "Off");
        assert!(!cfg.remember_view);
    }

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

    #[test]
    fn edge_bar_size_and_color_default_clamp_and_parse_cleanly() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.trigger.edge_bar_width_px, EDGE_BAR_DEFAULT_WIDTH);
        assert_eq!(cfg.trigger.edge_bar_height_px, EDGE_BAR_DEFAULT_HEIGHT);
        assert_eq!(cfg.trigger.edge_bar_color, EDGE_BAR_DEFAULT_COLOR);

        // Legacy JSON missing edge_bar_* fields deserializes to crisp defaults
        let legacy: TriggerConfig =
            serde_json::from_str(r#"{"show_icon":false,"show_edge_bar":true}"#)
                .expect("parse legacy trigger");
        assert_eq!(legacy.edge_bar_width_px, EDGE_BAR_DEFAULT_WIDTH);
        assert_eq!(legacy.edge_bar_height_px, EDGE_BAR_DEFAULT_HEIGHT);
        assert_eq!(legacy.edge_bar_color, EDGE_BAR_DEFAULT_COLOR);

        cfg.trigger.edge_bar_width_px = 9999;
        cfg.trigger.edge_bar_height_px = 0;
        cfg.trigger.edge_bar_color = "not-a-color".to_string();
        cfg.normalize();
        assert_eq!(cfg.trigger.edge_bar_width_px, EDGE_BAR_MAX_WIDTH);
        assert_eq!(cfg.trigger.edge_bar_height_px, EDGE_BAR_MIN_HEIGHT);
        assert_eq!(cfg.trigger.edge_bar_color, EDGE_BAR_DEFAULT_COLOR);

        cfg.trigger.edge_bar_color = "#10b981".to_string();
        cfg.normalize();
        assert_eq!(cfg.trigger.edge_bar_color, "#10B981");
        let rgba = cfg.trigger.edge_bar_rgba(0.8);
        assert!((rgba[0] - 16.0 / 255.0).abs() < 0.01);
        assert!((rgba[1] - 185.0 / 255.0).abs() < 0.01);
        assert!((rgba[2] - 129.0 / 255.0).abs() < 0.01);
        assert!((rgba[3] - 0.8).abs() < 0.001);
    }

    #[test]
    fn notification_app_filter_supports_blocklist_and_allowlist_modes() {
        let mut cfg = NotificationConfig::default();
        assert_eq!(cfg.app_filter_mode, NotificationAppFilterMode::AllExceptDisabled);
        assert!(cfg.is_app_allowed("微信"));
        assert!(cfg.is_app_allowed("Chrome"));
        assert!(cfg.is_app_allowed("布吉岛"));
        assert!(cfg.is_app_allowed("布吉岛 · 日历复盘"));

        // Blocklist mode: disable Chrome (case-insensitive)
        assert!(!cfg.toggle_app_allowed("Chrome"));
        assert!(!cfg.is_app_allowed("chrome"));
        assert!(!cfg.is_app_allowed("  CHROME "));
        assert!(cfg.is_app_allowed("微信"));
        assert!(cfg.toggle_app_allowed("chrome"));
        assert!(cfg.is_app_allowed("Chrome"));

        // Internal ClipIsland notifications cannot be muted
        cfg.set_app_allowed("布吉岛", false);
        assert!(cfg.is_app_allowed("布吉岛"));

        // Allowlist mode: only explicitly enabled apps pass
        cfg.app_filter_mode = NotificationAppFilterMode::OnlyEnabled;
        assert!(cfg.is_app_allowed("微信"));
        assert!(!cfg.is_app_allowed("Chrome"));
        cfg.set_app_allowed("Chrome", true);
        assert!(cfg.is_app_allowed("chrome"));
        cfg.set_app_allowed("微信", false);
        assert!(!cfg.is_app_allowed("微信"));

        // Normalize deduplicates case-insensitively and removes empty entries
        cfg.disabled_apps = vec!["Edge".into(), "edge".into(), "  ".into()];
        cfg.normalize();
        assert_eq!(cfg.disabled_apps, vec!["Edge".to_string()]);

        // merged_known_apps prioritizes seen apps, excludes internal names, and includes common apps
        let seen = vec![
            "CustomIM".to_string(),
            "布吉岛".to_string(),
            "chrome".to_string(),
        ];
        let merged = cfg.merged_known_apps(&seen);
        assert_eq!(merged[0], "CustomIM");
        assert!(!merged.iter().any(|n| n == "布吉岛"));
        assert!(merged.iter().any(|n| n == "微信"));
        assert_eq!(
            merged.iter().filter(|n| n.eq_ignore_ascii_case("chrome")).count(),
            1
        );
    }
}
