//! Desktop cards ("桌面卡") configuration model.
//!
//! Two families share the desktop card window layer:
//! - the built-in singleton [`DesktopWidgetsConfig::network_card`] (fixed, default visible,
//!   never deletable; combines live speed, curve and upload/download traffic statistics), and
//! - user-added cards in [`DesktopWidgetsConfig::widgets`] (custom text cards with colourful
//!   vector sticker elements).

use serde::{Deserialize, Serialize};

pub const MAX_DESKTOP_WIDGETS: usize = 20;
/// Fixed ID of the singleton network card.
pub const NETWORK_CARD_ID: &str = "builtin-network-card";

pub const WIDGET_MIN_WIDTH: i32 = 120;
pub const WIDGET_MAX_WIDTH: i32 = 1600;
pub const WIDGET_MIN_HEIGHT: i32 = 60;
pub const WIDGET_MAX_HEIGHT: i32 = 1200;
pub const WIDGET_MIN_CORNER: i32 = 0;
pub const WIDGET_MAX_CORNER: i32 = 400;
pub const WIDGET_MIN_TITLE_SIZE: f32 = 10.0;
pub const WIDGET_MAX_TITLE_SIZE: f32 = 48.0;
pub const WIDGET_MIN_BODY_SIZE: f32 = 12.0;
pub const WIDGET_MAX_BODY_SIZE: f32 = 160.0;
pub const WIDGET_MIN_OPACITY: f32 = 0.15;
pub const WIDGET_MIN_REFRESH_MS: u32 = 500;
pub const WIDGET_MAX_REFRESH_MS: u32 = 60_000;

pub const WIDGET_MAX_TITLE_CHARS: usize = 80;
pub const WIDGET_MAX_BODY_CHARS: usize = 4000;
pub const MAX_WIDGET_ELEMENTS: usize = 24;

pub const WIDGET_DEFAULT_BG: &str = "#FFFFFF";
pub const WIDGET_DEFAULT_TITLE_COLOR: &str = "#6D7482";
pub const WIDGET_DEFAULT_TEXT_COLOR: &str = "#111318";
pub const WIDGET_DEFAULT_ACCENT_COLOR: &str = "#2563EB";
pub const WIDGET_DEFAULT_DARK_BG: &str = "#141518";
pub const WIDGET_DEFAULT_DARK_TITLE_COLOR: &str = "#8B919E";
pub const WIDGET_DEFAULT_DARK_TEXT_COLOR: &str = "#F4F5F7";
pub const WIDGET_DEFAULT_DARK_ACCENT_COLOR: &str = "#5B9BF8";
pub const WIDGET_DEFAULT_OPACITY: f32 = 1.0;
pub const WIDGET_DEFAULT_TITLE_SIZE: f32 = 13.0;
pub const WIDGET_DEFAULT_BODY_SIZE: f32 = 28.0;
pub const WIDGET_DEFAULT_WIDTH: i32 = 360;
pub const WIDGET_DEFAULT_HEIGHT: i32 = 160;
pub const WIDGET_DEFAULT_CORNER: i32 = 16;
pub const WIDGET_DEFAULT_TITLE: &str = "自定义文本";
pub const WIDGET_DEFAULT_BODY: &str = "在这里输入你想放在桌面上的文字";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WidgetKind {
    #[default]
    Text,
    /// Unified network card (speed + curve + traffic elements); fixed singleton on desktop.
    #[serde(alias = "network_speed", alias = "traffic_stats")]
    Network,
    /// Live local/city weather card.
    Weather,
    /// Interactive desktop sticky note with checklist support.
    StickyNote,
    /// Live CPU, memory, disk, and uptime monitor card.
    SystemMonitor,
    /// Local clipboard timeline calendar card with day activity & context tags.
    Calendar,
}

impl WidgetKind {
    pub fn label(&self) -> &'static str {
        match self {
            WidgetKind::Text => "文字卡",
            WidgetKind::Network => "网络卡",
            WidgetKind::Weather => "天气卡",
            WidgetKind::StickyNote => "便签卡",
            WidgetKind::SystemMonitor => "监测卡",
            WidgetKind::Calendar => "日历卡",
        }
    }

    pub fn short_badge(&self) -> &'static str {
        match self {
            WidgetKind::Text => "文字",
            WidgetKind::Network => "网络",
            WidgetKind::Weather => "天气",
            WidgetKind::StickyNote => "便签",
            WidgetKind::SystemMonitor => "监测",
            WidgetKind::Calendar => "日历",
        }
    }

    pub fn default_title(&self) -> &'static str {
        match self {
            WidgetKind::Text => WIDGET_DEFAULT_TITLE,
            WidgetKind::Network => "网络状态",
            WidgetKind::Weather => "实时天气",
            WidgetKind::StickyNote => "桌面便签",
            WidgetKind::SystemMonitor => "系统监测",
            WidgetKind::Calendar => "剪贴板日历",
        }
    }

    pub fn is_network(&self) -> bool {
        matches!(self, WidgetKind::Network)
    }

    pub fn is_weather(&self) -> bool {
        matches!(self, WidgetKind::Weather)
    }

    pub fn is_sticky_note(&self) -> bool {
        matches!(self, WidgetKind::StickyNote)
    }

    pub fn is_system_monitor(&self) -> bool {
        matches!(self, WidgetKind::SystemMonitor)
    }

    pub fn is_calendar(&self) -> bool {
        matches!(self, WidgetKind::Calendar)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SpeedUnit {
    /// Bytes per second (B/s, KB/s, MB/s, GB/s).
    #[default]
    Auto,
    /// Bits per second (Kbps, Mbps, Gbps).
    Bits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TrafficMode {
    /// Automatic periodic reset by cycle length (in local time), or manual subtotal reset.
    #[default]
    Cycle,
    /// Cumulative forever until user clicks "重新小计".
    Continuous,
}

/// How latency history is presented on the network card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LatencyDisplay {
    /// Show only the current latency reading.
    Realtime,
    /// Show recent latency history as a curve chart.
    #[default]
    Curve,
}

/// How packet-loss history is presented on the network card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LossDisplay {
    /// Show only the current packet-loss percentage.
    Realtime,
    /// Show recent probe success/failure as coloured status blocks.
    #[default]
    Blocks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WidgetLayer {
    #[default]
    TopMost,
    Desktop,
}

/// Vector sticker element kind (drawn as multi-colour Direct2D vector art, never font glyphs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ElementArt {
    Heart,
    Star,
    Flame,
    Lightning,
    Rainbow,
    Flower,
    Sun,
    Coffee,
    Smile,
    Rocket,
    Music,
    Clover,
}

impl ElementArt {
    pub const ALL: [ElementArt; 12] = [
        ElementArt::Heart, ElementArt::Star, ElementArt::Flame, ElementArt::Lightning,
        ElementArt::Rainbow, ElementArt::Flower, ElementArt::Sun, ElementArt::Coffee,
        ElementArt::Smile, ElementArt::Rocket, ElementArt::Music, ElementArt::Clover,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            ElementArt::Heart => "爱心",
            ElementArt::Star => "星星",
            ElementArt::Flame => "火焰",
            ElementArt::Lightning => "闪电",
            ElementArt::Rainbow => "彩虹",
            ElementArt::Flower => "小花",
            ElementArt::Sun => "太阳",
            ElementArt::Coffee => "咖啡",
            ElementArt::Smile => "笑脸",
            ElementArt::Rocket => "火箭",
            ElementArt::Music => "音符",
            ElementArt::Clover => "四叶草",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WidgetElement {
    pub art: ElementArt,
    /// Centre position relative to card width (0..=1).
    pub x_ratio: f32,
    /// Centre position relative to card height (0..=1).
    pub y_ratio: f32,
    /// Sticker diameter in logical DIPs.
    pub size: f32,
}

impl Default for ElementArt {
    fn default() -> Self {
        ElementArt::Heart
    }
}

impl Default for WidgetElement {
    fn default() -> Self {
        Self { art: ElementArt::default(), x_ratio: 0.3, y_ratio: 0.4, size: 44.0 }
    }
}

impl WidgetElement {
    pub fn normalize(&mut self) {
        if !self.x_ratio.is_finite() {
            self.x_ratio = 0.3;
        }
        if !self.y_ratio.is_finite() {
            self.y_ratio = 0.4;
        }
        if !self.size.is_finite() {
            self.size = 44.0;
        }
        self.x_ratio = self.x_ratio.clamp(0.04, 0.96);
        self.y_ratio = self.y_ratio.clamp(0.05, 0.95);
        self.size = self.size.clamp(20.0, 160.0);
    }

    pub fn center_in_card(&self, width: f32, height: f32) -> (f32, f32) {
        (self.x_ratio * width, self.y_ratio * height)
    }
}

/// Pure hit test for a sticker at card-local coordinates `(lx, ly)` (topmost added first).
pub fn element_hit_index(cfg: &DesktopWidgetConfig, lx: f32, ly: f32) -> Option<usize> {
    for (i, el) in cfg.elements.iter().enumerate().rev() {
        let (cx, cy) = el.center_in_card(cfg.width as f32, cfg.height as f32);
        let r = (el.size * 0.5).max(10.0);
        let dx = lx - cx;
        let dy = ly - cy;
        if dx * dx + dy * dy <= r * r {
            return Some(i);
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopWidgetConfig {
    pub id: String,
    pub kind: WidgetKind,
    pub visible: bool,
    pub title: String,
    pub body: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub corner_radius: i32,
    pub bg_color: String,
    pub title_color: String,
    pub text_color: String,
    pub accent_color: String,
    pub opacity: f32,
    pub title_size: f32,
    pub body_size: f32,
    pub click_through: bool,
    pub layer: WidgetLayer,
    /// Decorative sticker elements on text cards.
    pub elements: Vec<WidgetElement>,
    /// Sticky Note cards are views of a note in the SQLite `notes` table (v0.6.0+).
    /// `title`/`body` stay as the render cache; empty = not yet migrated / non-sticky card.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note_id: String,

    // Network card general options
    pub net_if_index: i32,
    pub speed_unit: SpeedUnit,
    pub refresh_interval_ms: u32,
    // Display element switches on the network card
    pub show_down_speed: bool,
    pub show_up_speed: bool,
    pub show_chart: bool,
    pub show_traffic: bool,
    pub show_local_ip: bool,
    pub show_mac_address: bool,
    pub show_gateway: bool,
    pub show_latency: bool,
    pub show_packet_loss: bool,
    /// Latency presentation (realtime number or curve chart).
    pub latency_display: LatencyDisplay,
    /// Packet-loss presentation (realtime percentage or status blocks).
    pub loss_display: LossDisplay,
    /// Round-3 single presentation field; read only for a one-time size migration, never written.
    #[serde(default, rename = "probe_display", skip_serializing)]
    pub legacy_probe_display: Option<String>,
    /// Sparkline time-window span in seconds (default 300 = 5 minutes).
    pub chart_window_secs: u32,
    // Traffic statistics options (upload/download tracked separately in ledger)
    pub traffic_mode: TrafficMode,
    pub cycle_hours: i64,
    /// Timestamp (unix secs) of the last manual "重新小计" (0 = none).
    pub traffic_reset_at: i64,

    // Weather card options
    /// City name (empty = automatic IP geolocation).
    #[serde(default)]
    pub weather_city: String,
    #[serde(default)]
    pub weather_fahrenheit: bool,
    #[serde(default = "default_true_widget")]
    pub show_weather_forecast: bool,
    #[serde(default = "default_true_widget")]
    pub show_weather_details: bool,

    // System Monitor card options
    #[serde(default = "default_true_widget")]
    pub show_cpu: bool,
    #[serde(default = "default_true_widget")]
    pub show_mem: bool,
    #[serde(default = "default_true_widget")]
    pub show_disk: bool,
    #[serde(default = "default_true_widget")]
    pub show_sys_chart: bool,
    #[serde(default = "default_true_widget")]
    pub show_uptime: bool,
}

fn default_true_widget() -> bool {
    true
}

/// Curated pure flat matte paper presets for Sticky Note desktop cards: `(label, bg, title, text, accent)`.
pub const STICKY_NOTE_PRESETS: [(&str, &str, &str, &str, &str); 6] = [
    ("纯白瓷", "#FFFFFF", "#6D7482", "#111318", "#2563EB"),
    ("米黄", "#FDF8E1", "#82661E", "#262012", "#C77D10"),
    ("淡青", "#EEF9F2", "#236847", "#14291F", "#178F5B"),
    ("雾蓝", "#EFF5FD", "#2C518C", "#162338", "#2F6BC9"),
    ("薰衣草", "#F4F1FC", "#5B3B96", "#221936", "#7C5CE0"),
    ("碳墨", "#141518", "#8B919E", "#F4F5F7", "#5B9BF8"),
];

/// Curated pure flat architectural palettes for standard desktop cards (Text / Weather / SystemMonitor / Network / Calendar):
/// `(label, bg, title, text, accent)`.
pub const CARD_THEME_PRESETS: [(&str, &str, &str, &str, &str); 8] = [
    ("纯白瓷", "#FFFFFF", "#6D7482", "#111318", "#2563EB"),
    ("曜石黑", "#141518", "#8B919E", "#F4F5F7", "#5B9BF8"),
    ("深海靛", "#121A2B", "#8FA0BC", "#F4F7FB", "#E7B474"),
    ("松柏绿", "#131E1A", "#84A096", "#EEF5F1", "#52C79A"),
    ("亚麻纸", "#F8F5EF", "#7D7265", "#1F1C18", "#C25630"),
    ("深焙咖", "#1B1714", "#9E9082", "#F5EFE8", "#DCA05D"),
    ("冷岩灰", "#F3F5F8", "#697182", "#141821", "#4F46E5"),
    ("墨紫灰", "#1B151F", "#A394AC", "#F7F3F9", "#E78C59"),
];

impl Default for DesktopWidgetConfig {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            kind: WidgetKind::Text,
            visible: true,
            title: WIDGET_DEFAULT_TITLE.into(),
            body: WIDGET_DEFAULT_BODY.into(),
            x: 180,
            y: 140,
            width: 360,
            height: 160,
            corner_radius: WIDGET_DEFAULT_CORNER,
            bg_color: WIDGET_DEFAULT_BG.into(),
            title_color: WIDGET_DEFAULT_TITLE_COLOR.into(),
            text_color: WIDGET_DEFAULT_TEXT_COLOR.into(),
            accent_color: WIDGET_DEFAULT_ACCENT_COLOR.into(),
            opacity: WIDGET_DEFAULT_OPACITY,
            title_size: WIDGET_DEFAULT_TITLE_SIZE,
            body_size: WIDGET_DEFAULT_BODY_SIZE,
            click_through: false,
            layer: WidgetLayer::default(),
            elements: Vec::new(),
            note_id: String::new(),
            net_if_index: 0,
            speed_unit: SpeedUnit::Auto,
            refresh_interval_ms: 1_000,
            show_down_speed: true,
            show_up_speed: true,
            show_chart: true,
            show_traffic: false,
            show_local_ip: false,
            show_mac_address: false,
            show_gateway: false,
            show_latency: false,
            show_packet_loss: false,
            latency_display: LatencyDisplay::Curve,
            loss_display: LossDisplay::Blocks,
            legacy_probe_display: None,
            chart_window_secs: 300,
            traffic_mode: TrafficMode::Cycle,
            cycle_hours: 24,
            traffic_reset_at: 0,
            weather_city: String::new(),
            weather_fahrenheit: false,
            show_weather_forecast: true,
            show_weather_details: true,
            show_cpu: true,
            show_mem: true,
            show_disk: true,
            show_sys_chart: true,
            show_uptime: true,
        }
    }
}

impl DesktopWidgetConfig {
    /// Creates a new desktop card with a unified, consistent default visual style across all kinds.
    pub fn for_kind(kind: WidgetKind, index: usize) -> Self {
        Self::for_kind_with_theme(kind, index, false)
    }

    /// Creates a new desktop card using the unified Light (`dark_mode = false`) or Dark (`dark_mode = true`)
    /// card style so newly added cards always match each other and the active app theme.
    pub fn for_kind_with_theme(kind: WidgetKind, index: usize, dark_mode: bool) -> Self {
        let mut cfg = Self {
            kind,
            title: kind.default_title().to_string(),
            body: match kind {
                WidgetKind::Text => WIDGET_DEFAULT_BODY.into(),
                WidgetKind::StickyNote => {
                    "- [ ] 整理今日重要事项\n- [ ] 检查未读消息通知\n点击卡面直接编辑，或用下方按钮新建待办".into()
                }
                _ => String::new(),
            },
            ..Default::default()
        };
        if dark_mode {
            cfg.bg_color = WIDGET_DEFAULT_DARK_BG.into();
            cfg.title_color = WIDGET_DEFAULT_DARK_TITLE_COLOR.into();
            cfg.text_color = WIDGET_DEFAULT_DARK_TEXT_COLOR.into();
            cfg.accent_color = WIDGET_DEFAULT_DARK_ACCENT_COLOR.into();
        }
        cfg.x = 180 + (index % 8) as i32 * 32;
        cfg.y = 140 + (index % 8) as i32 * 32;
        match kind {
            WidgetKind::Network => {
                cfg.x = 320;
                cfg.y = 96;
                let (w, h) = recommended_network_size(&cfg);
                cfg.width = w;
                cfg.height = h;
            }
            WidgetKind::Weather => {
                cfg.width = 296;
                cfg.height = 224;
                cfg.body_size = 38.0;
            }
            WidgetKind::StickyNote => {
                cfg.width = 272;
                cfg.height = 240;
                cfg.body_size = 13.5;
            }
            WidgetKind::SystemMonitor => {
                cfg.width = 328;
                cfg.height = 236;
                cfg.body_size = 24.0;
            }
            WidgetKind::Calendar => {
                cfg.width = 304;
                cfg.height = 384;
                cfg.body_size = 13.0;
            }
            WidgetKind::Text => {}
        }
        cfg.normalize();
        cfg
    }

    /// Default singleton fixed network card (visible, classic speed + curve layout).
    pub fn builtin_network() -> Self {
        let mut cfg = Self::for_kind(WidgetKind::Network, 0);
        cfg.id = NETWORK_CARD_ID.to_string();
        cfg.visible = true;
        cfg
    }

    pub fn normalize(&mut self) {
        let old_size = (self.width, self.height);
        let legacy_mode = self.legacy_probe_display.take();
        if self.kind == WidgetKind::Network {
            self.id = NETWORK_CARD_ID.to_string();
        } else if self.id.trim().is_empty() || self.id == NETWORK_CARD_ID {
            self.id = uuid::Uuid::new_v4().to_string();
        }
        self.title = self.title.trim_end().chars().take(WIDGET_MAX_TITLE_CHARS).collect();
        if self.kind.is_sticky_note() {
            self.body = Self::normalize_body_newlines(&self.body)
                .chars()
                .take(WIDGET_MAX_BODY_CHARS)
                .collect();
            self.note_id = self.note_id.trim().chars().take(64).collect();
        } else {
            self.body = self.body.chars().take(WIDGET_MAX_BODY_CHARS).collect();
            self.note_id.clear();
        }
        self.weather_city = self.weather_city.trim().chars().take(48).collect();
        self.width = self.width.clamp(WIDGET_MIN_WIDTH, WIDGET_MAX_WIDTH);
        self.height = self.height.clamp(WIDGET_MIN_HEIGHT, WIDGET_MAX_HEIGHT);
        let max_radius = (self.width.min(self.height) / 2).min(WIDGET_MAX_CORNER).max(WIDGET_MIN_CORNER);
        self.corner_radius = self.corner_radius.clamp(WIDGET_MIN_CORNER, max_radius);
        self.bg_color = normalize_hex_color(&self.bg_color, WIDGET_DEFAULT_BG);
        self.title_color = normalize_hex_color(&self.title_color, WIDGET_DEFAULT_TITLE_COLOR);
        self.text_color = normalize_hex_color(&self.text_color, WIDGET_DEFAULT_TEXT_COLOR);
        self.accent_color = normalize_hex_color(&self.accent_color, WIDGET_DEFAULT_ACCENT_COLOR);
        if !self.opacity.is_finite() {
            self.opacity = WIDGET_DEFAULT_OPACITY;
        }
        self.opacity = self.opacity.clamp(WIDGET_MIN_OPACITY, 1.0);
        if !self.title_size.is_finite() {
            self.title_size = WIDGET_DEFAULT_TITLE_SIZE;
        }
        self.title_size = self.title_size.clamp(WIDGET_MIN_TITLE_SIZE, WIDGET_MAX_TITLE_SIZE);
        if !self.body_size.is_finite() {
            self.body_size = WIDGET_DEFAULT_BODY_SIZE;
        }
        self.body_size = self.body_size.clamp(WIDGET_MIN_BODY_SIZE, WIDGET_MAX_BODY_SIZE);
        self.x = self.x.clamp(-100_000, 100_000);
        self.y = self.y.clamp(-100_000, 100_000);
        self.net_if_index = self.net_if_index.max(0);
        self.refresh_interval_ms = self.refresh_interval_ms.clamp(WIDGET_MIN_REFRESH_MS, WIDGET_MAX_REFRESH_MS);
        self.chart_window_secs = self.chart_window_secs.clamp(15, 7_200);

        // Stickers belong on text cards only.
        if self.kind == WidgetKind::Text {
            self.elements.truncate(MAX_WIDGET_ELEMENTS);
            for el in &mut self.elements {
                el.normalize();
            }
        } else {
            self.elements.clear();
            if self.kind.is_network() && !self.any_display_enabled() {
                self.show_down_speed = true;
            }
            if self.kind.is_system_monitor() && !self.any_sys_display_enabled() {
                self.show_cpu = true;
            }
        }
        self.cycle_hours = self.cycle_hours.clamp(1, 168);
        self.traffic_reset_at = self.traffic_reset_at.max(0);
        // One-time migration from the round-3 layout (single probe presentation mode).
        // If the card was still at that round's recommended size, grow it to the new
        // recommended size where latency curve and packet-loss blocks are separate sections.
        if self.kind == WidgetKind::Network {
            if let Some(mode) = legacy_mode {
                if old_size == (self.width, self.height)
                    && old_size == legacy_round3_recommended_size(self, &mode)
                {
                    let (w, h) = recommended_network_size(self);
                    self.width = w;
                    self.height = h;
                }
            }
        }
    }

    pub fn effective_title(&self) -> String {
        let t = self.title.trim();
        if t.is_empty() { self.kind.default_title().to_string() } else { t.to_string() }
    }

    /// Toggles a markdown checklist line (`- [ ] ` <-> `- [x] `) on a Sticky Note by 0-based line index.
    pub fn toggle_checklist_line(&mut self, line_idx: usize) -> bool {
        let mut lines: Vec<String> = self.body.lines().map(String::from).collect();
        let Some(line) = lines.get_mut(line_idx) else {
            return false;
        };
        let trimmed = line.trim_start();
        let indent_len = line.len() - trimmed.len();
        let prefix = &line[..indent_len];
        if let Some(rest) = trimmed.strip_prefix("- [ ] ") {
            *line = format!("{prefix}- [x] {rest}");
        } else if let Some(rest) = trimmed.strip_prefix("- [x] ").or_else(|| trimmed.strip_prefix("- [X] ")) {
            *line = format!("{prefix}- [ ] {rest}");
        } else {
            return false;
        }
        self.body = lines.join("\n");
        true
    }

    /// Normalizes line endings of edited Sticky Note text to LF.
    pub fn normalize_body_newlines(body: &str) -> String {
        body.replace("\r\n", "\n").replace('\r', "\n")
    }

    /// Appends a fresh unchecked todo line to a Sticky Note body and returns the new body.
    ///
    /// The new todo is always placed on its own line, keeping any existing trailing text intact.
    pub fn append_todo_line(body: &str) -> String {
        let mut next = Self::normalize_body_newlines(body);
        if !next.is_empty() && !next.ends_with('\n') {
            next.push('\n');
        }
        next.push_str("- [ ] ");
        next
    }

    /// Cleans editor output before it is persisted: normalizes newlines, removes trailing blank
    /// lines and trailing empty checklist lines (e.g. a "＋ 待办" that was never filled in).
    pub fn clean_edited_body(body: &str) -> String {
        let normalized = Self::normalize_body_newlines(body);
        let mut lines: Vec<&str> = normalized.lines().collect();
        while let Some(last) = lines.last() {
            let trimmed = last.trim();
            if trimmed.is_empty() || matches!(trimmed, "- [ ]" | "- [x]" | "- [X]") {
                lines.pop();
            } else {
                break;
            }
        }
        lines.join("\n")
    }

    /// Returns the checklist prefix to continue when Enter is pressed on `line` in the inline
    /// editor, or an empty string for ordinary text lines.
    pub fn checklist_continuation(line: &str) -> &'static str {
        let trimmed = line.trim_start();
        if trimmed.starts_with("- [ ] ") || trimmed.starts_with("- [x] ") || trimmed.starts_with("- [X] ") {
            "- [ ] "
        } else {
            ""
        }
    }

    /// Computes how pressing Enter at `(sel_start, sel_end)` in a UTF-16 EDIT buffer should
    /// continue a checklist item (including on middle lines) or exit an empty `- [ ] ` prefix.
    pub fn checklist_enter_op(
        utf16: &[u16],
        sel_start: usize,
        sel_end: usize,
    ) -> Option<ChecklistEnterOp> {
        if utf16.is_empty() || sel_start != sel_end || sel_end > utf16.len() {
            return None;
        }
        let at_line_end = sel_end == utf16.len() || matches!(utf16[sel_end], 13 | 10);
        if !at_line_end {
            return None;
        }
        let upto = &utf16[..sel_end];
        let line_start = upto
            .iter()
            .rposition(|&c| c == b'\n' as u16)
            .map(|i| i + 1)
            .unwrap_or(0);
        let text_end = if sel_end > line_start && utf16[sel_end - 1] == b'\r' as u16 {
            sel_end - 1
        } else {
            sel_end
        };
        let line = String::from_utf16_lossy(&utf16[line_start..text_end]);
        let trimmed = line.trim_start();
        let indent = &line[..line.len() - trimmed.len()];
        let rest = trimmed
            .strip_prefix("- [ ] ")
            .or_else(|| trimmed.strip_prefix("- [x] "))
            .or_else(|| trimmed.strip_prefix("- [X] "))
            .or_else(|| {
                if matches!(trimmed, "- [ ]" | "- [x]" | "- [X]") {
                    Some("")
                } else {
                    None
                }
            })?;
        if rest.trim().is_empty() {
            Some(ChecklistEnterOp::ClearEmptyPrefix {
                line_start,
                line_end: sel_end,
            })
        } else {
            Some(ChecklistEnterOp::InsertContinuation(format!(
                "\r\n{indent}- [ ] "
            )))
        }
    }

    /// Whether any element on the system monitor card is currently enabled.
    pub fn any_sys_display_enabled(&self) -> bool {
        self.show_cpu || self.show_mem || self.show_disk || self.show_sys_chart || self.show_uptime
    }

    /// Whether any element on the network card is currently enabled.
    pub fn has_speed_metrics(&self) -> bool {
        self.show_down_speed || self.show_up_speed
    }

    /// Whether the adapter-info block (local IP / MAC / gateway) has any enabled row.
    pub fn show_info(&self) -> bool {
        self.show_local_ip || self.show_mac_address || self.show_gateway
    }

    /// Whether the latency / packet-loss block is enabled.
    pub fn show_probe(&self) -> bool {
        self.show_latency || self.show_packet_loss
    }

    /// Number of info rows enabled in the adapter-info block.
    pub fn info_row_count(&self) -> usize {
        [self.show_local_ip, self.show_mac_address, self.show_gateway]
            .iter()
            .filter(|enabled| **enabled)
            .count()
    }

    /// Whether at least one network display element is enabled (used to reject all-off).
    pub fn any_display_enabled(&self) -> bool {
        self.has_speed_metrics() || self.show_chart || self.show_traffic || self.show_info() || self.show_probe()
    }
}

/// How pressing Enter in a Sticky Note inline editor should transform the UTF-16 buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChecklistEnterOp {
    /// Caret sits at the end of a non-empty checklist item: insert `"\r\n{indent}- [ ] "`.
    InsertContinuation(String),
    /// Caret sits on an empty checklist prefix (`"- [ ]"` / `"- [ ] "`): clear `(line_start..line_end)`
    /// to exit checklist mode back to a plain blank line.
    ClearEmptyPrefix { line_start: usize, line_end: usize },
}

/// Section identifiers shared by the layout engine and renderer.
pub const NET_SECTION_SPEED: u8 = 0;
pub const NET_SECTION_CHART: u8 = 1;
pub const NET_SECTION_TRAFFIC: u8 = 2;
pub const NET_SECTION_INFO: u8 = 3;
pub const NET_SECTION_LATENCY: u8 = 4;
pub const NET_SECTION_LOSS: u8 = 5;

/// Vertical gap between consecutive network card sections at scale 1.0.
pub const NETWORK_SECTION_GAP: f32 = 10.0;
/// Bottom breathing room below the last network card section.
pub const NETWORK_BOTTOM_MARGIN: f32 = 14.0;

/// Card-local Y where the first network section starts. The header band (title + badge) is
/// reserved separately so section labels (e.g. "↓ 下载") can never collide with the title.
pub fn network_content_top(cfg: &DesktopWidgetConfig) -> f32 {
    if cfg.title.trim().is_empty() {
        14.0
    } else {
        // 24 = accent bar/title top, 1.8x line box, 14 breathing room + separator.
        24.0 + cfg.title_size * 1.8 + 14.0
    }
}

/// Enabled network sections with their ideal (scale 1.0) heights, in display order.
/// Keep in sync with `widget_card_view::compute_layout` (which reads this function).
pub fn network_section_weights(cfg: &DesktopWidgetConfig) -> Vec<(u8, f32)> {
    let mut out = Vec::new();
    if cfg.has_speed_metrics() {
        out.push((NET_SECTION_SPEED, 50.0));
    }
    if cfg.show_chart {
        out.push((NET_SECTION_CHART, 100.0));
    }
    if cfg.show_traffic {
        out.push((NET_SECTION_TRAFFIC, 68.0));
    }
    if cfg.show_info() {
        out.push((NET_SECTION_INFO, 10.0 + cfg.info_row_count() as f32 * 24.0));
    }
    if cfg.show_latency {
        let weight = match cfg.latency_display {
            LatencyDisplay::Realtime => 44.0,
            LatencyDisplay::Curve => 96.0,
        };
        out.push((NET_SECTION_LATENCY, weight));
    }
    if cfg.show_packet_loss {
        let weight = match cfg.loss_display {
            LossDisplay::Realtime => 44.0,
            LossDisplay::Blocks => 78.0,
        };
        out.push((NET_SECTION_LOSS, weight));
    }
    out
}

/// Recommended golden card size for each enabled-element combination on the network card.
/// Mirrors the section ideal heights in `widget_card_view::compute_layout` so rendering at
/// this size runs at ~1.0 scale with no clipping or excess whitespace.
pub fn recommended_network_size(cfg: &DesktopWidgetConfig) -> (i32, i32) {
    let weights = network_section_weights(cfg);
    let sum_w: f32 = weights.iter().map(|(_, w)| *w).sum();
    let gaps = weights.len().saturating_sub(1) as f32 * NETWORK_SECTION_GAP;
    let h = (network_content_top(cfg) + sum_w + gaps + NETWORK_BOTTOM_MARGIN).ceil() as i32;
    let h = h.clamp(96, 1_100);
    (344, h)
}

/// Golden size produced by the previous (4-element) layout. Used only to recognise an
/// untouched legacy-sized card so the first new-element toggle can still auto-follow the
/// new recommended size.
pub fn legacy_recommended_network_size(cfg: &DesktopWidgetConfig) -> (i32, i32) {
    let header_h = if cfg.title.trim().is_empty() { 14 } else { 44 };
    let mut weights: Vec<i32> = Vec::new();
    if cfg.has_speed_metrics() {
        weights.push(50);
    }
    if cfg.show_chart {
        weights.push(82);
    }
    if cfg.show_traffic {
        weights.push(68);
    }
    let sum_w: i32 = weights.iter().sum();
    let gaps = weights.len().saturating_sub(1) as i32 * 8;
    let h = (header_h + sum_w + gaps + 14).clamp(96, 420);
    (344, h)
}

/// Recommended size produced by the round-3 layout (one shared probe presentation mode).
/// Used for a one-time migration to the split latency-curve / loss-blocks layout.
pub fn legacy_round3_recommended_size(cfg: &DesktopWidgetConfig, legacy_mode: &str) -> (i32, i32) {
    let mut weights: Vec<f32> = Vec::new();
    if cfg.has_speed_metrics() {
        weights.push(50.0);
    }
    if cfg.show_chart {
        weights.push(100.0);
    }
    if cfg.show_traffic {
        weights.push(68.0);
    }
    if cfg.show_info() {
        weights.push(10.0 + cfg.info_row_count() as f32 * 24.0);
    }
    if cfg.show_probe() {
        weights.push(match legacy_mode.to_ascii_lowercase().as_str() {
            "curve" => 100.0,
            "blocks" => 78.0,
            _ => 44.0,
        });
    }
    let sum_w: f32 = weights.iter().sum();
    let gaps = weights.len().saturating_sub(1) as f32 * NETWORK_SECTION_GAP;
    let h = (network_content_top(cfg) + sum_w + gaps + NETWORK_BOTTOM_MARGIN).ceil() as i32;
    (344, h.clamp(96, 1_100))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopWidgetsConfig {
    pub enabled: bool,
    /// Built-in fixed network card (default present and visible, cannot be deleted).
    pub network_card: DesktopWidgetConfig,
    /// User-added cards (text cards; future weather/news cards join here too).
    pub widgets: Vec<DesktopWidgetConfig>,
}

impl Default for DesktopWidgetsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            network_card: DesktopWidgetConfig::builtin_network(),
            widgets: Vec::new(),
        }
    }
}

impl DesktopWidgetsConfig {
    pub fn normalize(&mut self) {
        self.network_card.kind = WidgetKind::Network;
        // Migrate network cards created by earlier experimental builds (stored in `widgets`)
        // into the singleton `network_card` so the user never loses settings or gets duplicates.
        if let Some(pos) = self.widgets.iter().position(|w| w.kind.is_network()) {
            let mut migrated = self.widgets.remove(pos);
            migrated.kind = WidgetKind::Network;
            migrated.elements.clear();
            if !migrated.any_display_enabled() {
                migrated.show_down_speed = true;
            }
            self.network_card = migrated;
        }
        self.widgets.retain(|w| !w.kind.is_network());
        self.widgets.truncate(MAX_DESKTOP_WIDGETS);

        self.network_card.normalize();
        let mut seen: Vec<String> = vec![NETWORK_CARD_ID.to_string()];
        for w in &mut self.widgets {
            w.normalize();
            if seen.iter().any(|id| id == &w.id) {
                w.id = uuid::Uuid::new_v4().to_string();
            }
            seen.push(w.id.clone());
        }
    }

    pub fn hidden_count(&self) -> usize {
        let fixed = if self.network_card.visible { 0 } else { 1 };
        fixed + self.widgets.iter().filter(|w| !w.visible).count()
    }

    /// All configured cards (fixed network card first, then user cards) for window syncing.
    pub fn all_cards(&self) -> impl Iterator<Item = &DesktopWidgetConfig> {
        std::iter::once(&self.network_card).chain(self.widgets.iter())
    }

    pub fn any_visible_system_monitor(&self) -> bool {
        self.enabled && self.widgets.iter().any(|w| w.visible && w.kind.is_system_monitor())
    }

    pub fn visible_weather_cities(&self) -> Vec<String> {
        if !self.enabled {
            return Vec::new();
        }
        let mut out = Vec::new();
        for w in &self.widgets {
            if w.visible && w.kind.is_weather() {
                let city = w.weather_city.trim().to_string();
                if !out.contains(&city) {
                    out.push(city);
                }
            }
        }
        out
    }

    pub fn show_all(&mut self) {
        self.enabled = true;
        self.network_card.visible = true;
        for w in &mut self.widgets {
            w.visible = true;
        }
    }
}

pub fn format_speed_rate(bytes_per_sec: f64, unit: SpeedUnit) -> String {
    let bps = if bytes_per_sec.is_finite() && bytes_per_sec > 0.0 { bytes_per_sec } else { 0.0 };
    match unit {
        SpeedUnit::Bits => {
            let bits = bps * 8.0;
            if bits >= 1_000_000_000.0 {
                format!("{:.2} Gbps", bits / 1_000_000_000.0)
            } else if bits >= 1_000_000.0 {
                format!("{:.2} Mbps", bits / 1_000_000.0)
            } else if bits >= 1_000.0 {
                format!("{:.0} Kbps", bits / 1_000.0)
            } else {
                format!("{:.0} bps", bits)
            }
        }
        SpeedUnit::Auto => {
            if bps >= 1024.0 * 1024.0 * 1024.0 {
                format!("{:.2} GB/s", bps / (1024.0 * 1024.0 * 1024.0))
            } else if bps >= 1024.0 * 1024.0 {
                format!("{:.2} MB/s", bps / (1024.0 * 1024.0))
            } else if bps >= 1024.0 {
                format!("{:.1} KB/s", bps / 1024.0)
            } else {
                format!("{:.0} B/s", bps)
            }
        }
    }
}

pub fn format_data_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1024.0 * 1024.0 * 1024.0 * 1024.0 {
        format!("{:.2} TB", b / (1024.0 * 1024.0 * 1024.0 * 1024.0))
    } else if b >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.2} GB", b / (1024.0 * 1024.0 * 1024.0))
    } else if b >= 1024.0 * 1024.0 {
        format!("{:.1} MB", b / (1024.0 * 1024.0))
    } else if b >= 1024.0 {
        format!("{:.0} KB", b / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

pub fn compute_rate_per_sec(prev_rx: u64, prev_tx: u64, prev_ms: u64, cur_rx: u64, cur_tx: u64, cur_ms: u64) -> Option<(f64, f64)> {
    if cur_ms <= prev_ms || cur_rx < prev_rx || cur_tx < prev_tx {
        return None;
    }
    let dt = (cur_ms - prev_ms) as f64 / 1000.0;
    Some(((cur_rx - prev_rx) as f64 / dt, (cur_tx - prev_tx) as f64 / dt))
}

pub fn normalize_hex_color(input: &str, fallback: &str) -> String {
    let raw = input.trim().trim_start_matches('#');
    if raw.len() == 6 && raw.chars().all(|c| c.is_ascii_hexdigit()) {
        format!("#{}", raw.to_ascii_uppercase())
    } else if raw.len() == 3 && raw.chars().all(|c| c.is_ascii_hexdigit()) {
        let mut out = String::with_capacity(7);
        out.push('#');
        for ch in raw.chars() {
            out.push(ch.to_ascii_uppercase());
            out.push(ch.to_ascii_uppercase());
        }
        out
    } else if fallback.is_empty() {
        String::new()
    } else {
        normalize_hex_color(fallback, "")
    }
}

pub fn parse_hex_color(input: &str) -> Option<[f32; 3]> {
    let normalized = normalize_hex_color(input, "");
    if normalized.len() != 7 {
        return None;
    }
    let r = u8::from_str_radix(&normalized[1..3], 16).ok()?;
    let g = u8::from_str_radix(&normalized[3..5], 16).ok()?;
    let b = u8::from_str_radix(&normalized[5..7], 16).ok()?;
    Some([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0])
}

pub fn hex_to_rgba(input: &str, fallback: [f32; 3], opacity: f32) -> [f32; 4] {
    let rgb = parse_hex_color(input).unwrap_or(fallback);
    [rgb[0], rgb[1], rgb[2], opacity.clamp(0.0, 1.0)]
}

pub fn default_new_widget_position(index: usize) -> (i32, i32) {
    let step = (index % 8) as i32;
    (180 + step * 32, 140 + step * 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_network_card_is_singleton_visible_and_not_in_addable_list() {
        let mut dw = DesktopWidgetsConfig::default();
        assert!(dw.enabled);
        assert!(dw.network_card.visible);
        assert_eq!(dw.network_card.kind, WidgetKind::Network);
        assert_eq!(dw.network_card.id, NETWORK_CARD_ID);
        assert!(dw.widgets.is_empty());
        assert_eq!(dw.all_cards().count(), 1);
        assert_eq!(dw.hidden_count(), 0);
        dw.network_card.visible = false;
        dw.widgets.push(DesktopWidgetConfig::for_kind(WidgetKind::Text, 0));
        assert_eq!(dw.hidden_count(), 1);
        dw.show_all();
        assert_eq!(dw.hidden_count(), 0);
    }

    #[test]
    fn normalize_migrates_earlier_network_widgets_and_strips_duplicates() {
        let mut dw = DesktopWidgetsConfig::default();
        let mut legacy_speed = DesktopWidgetConfig::for_kind(WidgetKind::Network, 0);
        legacy_speed.id = "old-speed".into();
        legacy_speed.show_traffic = true;
        legacy_speed.width = 420;
        dw.widgets.push(legacy_speed);
        let mut another = DesktopWidgetConfig::for_kind(WidgetKind::Network, 1);
        another.id = "dup".into();
        dw.widgets.push(another);
        let mut text = DesktopWidgetConfig::for_kind(WidgetKind::Text, 2);
        text.id = NETWORK_CARD_ID.into();
        dw.widgets.push(text);
        dw.normalize();

        assert_eq!(dw.widgets.len(), 1, "all network cards removed from addable list");
        assert_eq!(dw.widgets[0].kind, WidgetKind::Text);
        assert_ne!(dw.widgets[0].id, NETWORK_CARD_ID);
        assert_eq!(dw.network_card.id, NETWORK_CARD_ID);
        assert_eq!(dw.network_card.width, 420);
        assert!(dw.network_card.show_traffic);
        assert_eq!(dw.all_cards().count(), 2, "one fixed network card + one text card");
    }

    #[test]
    fn legacy_kind_aliases_deserialize_into_network() {
        for s in ["\"network_speed\"", "\"traffic_stats\"", "\"network\""] {
            let k: WidgetKind = serde_json::from_str(s).unwrap();
            assert_eq!(k, WidgetKind::Network);
        }
    }

    #[test]
    fn all_off_element_switches_fall_back_to_download_speed() {
        let mut cfg = DesktopWidgetConfig::for_kind(WidgetKind::Network, 0);
        cfg.show_down_speed = false;
        cfg.show_up_speed = false;
        cfg.show_chart = false;
        cfg.show_traffic = false;
        cfg.normalize();
        assert!(cfg.show_down_speed);
    }

    #[test]
    fn info_or_probe_only_configuration_is_valid_without_speed_fallback() {
        let mut cfg = DesktopWidgetConfig::for_kind(WidgetKind::Network, 0);
        cfg.show_down_speed = false;
        cfg.show_up_speed = false;
        cfg.show_chart = false;
        cfg.show_traffic = false;
        cfg.show_local_ip = true;
        cfg.show_mac_address = true;
        cfg.show_gateway = true;
        cfg.show_latency = true;
        cfg.show_packet_loss = true;
        cfg.normalize();
        assert!(!cfg.show_down_speed, "new display settings alone keep the card valid");
        assert!(cfg.show_info());
        assert!(cfg.show_probe());
        assert_eq!(cfg.info_row_count(), 3);
        let weights = network_section_weights(&cfg);
        assert_eq!(
            weights.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            vec![NET_SECTION_INFO, NET_SECTION_LATENCY, NET_SECTION_LOSS]
        );
        let (_, h) = recommended_network_size(&cfg);
        assert!(h > 200, "info+probe card reserves vertical room: {h}");

        // All nine switches off still restores download speed.
        cfg.show_local_ip = false;
        cfg.show_mac_address = false;
        cfg.show_gateway = false;
        cfg.show_latency = false;
        cfg.show_packet_loss = false;
        cfg.normalize();
        assert!(cfg.show_down_speed);
    }

    #[test]
    fn latency_and_loss_displays_are_independent_sections() {
        let base = DesktopWidgetConfig::for_kind(WidgetKind::Network, 0);
        assert_eq!(base.latency_display, LatencyDisplay::Curve);
        assert_eq!(base.loss_display, LossDisplay::Blocks);
        let weight_of = |id_wanted: u8, cfg: &DesktopWidgetConfig| {
            network_section_weights(cfg)
                .into_iter()
                .find(|(id, _)| *id == id_wanted)
                .map(|(_, w)| w)
                .unwrap()
        };
        let mut latency = base.clone();
        latency.show_latency = true;
        assert_eq!(weight_of(NET_SECTION_LATENCY, &latency), 96.0);
        latency.latency_display = LatencyDisplay::Realtime;
        assert_eq!(weight_of(NET_SECTION_LATENCY, &latency), 44.0);

        let mut loss = base.clone();
        loss.show_latency = false;
        loss.show_packet_loss = true;
        assert!(network_section_weights(&loss).iter().all(|(id, _)| *id != NET_SECTION_LATENCY));
        assert_eq!(weight_of(NET_SECTION_LOSS, &loss), 78.0);
        loss.loss_display = LossDisplay::Realtime;
        assert_eq!(weight_of(NET_SECTION_LOSS, &loss), 44.0);

        let mut both = base.clone();
        both.show_latency = true;
        both.show_packet_loss = true;
        let ids: Vec<u8> = network_section_weights(&both).into_iter().map(|(id, _)| id).collect();
        assert!(ids.contains(&NET_SECTION_LATENCY) && ids.contains(&NET_SECTION_LOSS), "both panels are separate sections");
    }

    #[test]
    fn round3_config_migrates_size_to_split_probe_layout() {
        let old = r#"{
            "id":"builtin-network-card","kind":"network","visible":true,"title":"网速监测",
            "width":344,"height":368,"show_down_speed":true,"show_up_speed":true,
            "show_chart":true,"show_traffic":true,"show_latency":true,"show_packet_loss":true,
            "probe_display":"realtime"
        }"#;
        let mut cfg: DesktopWidgetConfig = serde_json::from_str(old).unwrap();
        assert_eq!(cfg.legacy_probe_display.as_deref(), Some("realtime"));
        cfg.normalize();
        assert_eq!(cfg.legacy_probe_display, None);
        assert_eq!(cfg.latency_display, LatencyDisplay::Curve);
        assert_eq!(cfg.loss_display, LossDisplay::Blocks);
        let expected = recommended_network_size(&cfg);
        assert_eq!(expected, (344, 508));
        assert_eq!((cfg.width, cfg.height), expected, "untouched round-3 size grows to the new recommended size");
        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(!saved.contains("probe_display"), "legacy field is never written back");
        assert!(saved.contains("\"latency_display\":\"curve\""));
        assert!(saved.contains("\"loss_display\":\"blocks\""));

        // A manually customised size is never overwritten by the migration.
        let mut custom: DesktopWidgetConfig = serde_json::from_str(old).unwrap();
        custom.height = 390;
        custom.normalize();
        assert_eq!(custom.height, 390);
    }

    #[test]
    fn recommended_sizes_cover_all_element_combinations() {
        let base = DesktopWidgetConfig::for_kind(WidgetKind::Network, 0);
        for mask in 1u8..16 {
            let mut cfg = base.clone();
            cfg.show_down_speed = (mask & 1) != 0;
            cfg.show_up_speed = (mask & 2) != 0;
            cfg.show_chart = (mask & 4) != 0;
            cfg.show_traffic = (mask & 8) != 0;
            let (w, h) = recommended_network_size(&cfg);
            assert!(w >= 300 && h >= 96 && h <= 1_100, "bad size ({w},{h}) for mask {mask}");
            let with_traffic = recommended_network_size(&DesktopWidgetConfig { show_traffic: true, ..cfg.clone() }).1;
            if cfg.show_traffic { assert!(with_traffic >= h); }
        }
        // Classic speed + curve default
        assert_eq!(recommended_network_size(&base), (344, 236));
        // Full combined card is taller than traffic-only card
        let full = DesktopWidgetConfig { show_traffic: true, ..base.clone() };
        assert!(recommended_network_size(&full).1 > recommended_network_size(&DesktopWidgetConfig { show_down_speed: false, show_up_speed: false, show_chart: false, show_traffic: true, ..base }).1);
    }

    #[test]
    fn sticker_geometry_hit_and_normalize() {
        let mut cfg = DesktopWidgetConfig::for_kind(WidgetKind::Text, 0);
        cfg.width = 300;
        cfg.height = 200;
        cfg.elements.push(WidgetElement { art: ElementArt::Heart, x_ratio: 0.5, y_ratio: 0.5, size: 40.0 });
        cfg.normalize();
        assert_eq!(element_hit_index(&cfg, 150.0, 100.0), Some(0));
        assert_eq!(element_hit_index(&cfg, 150.0 + 19.0, 100.0), Some(0));
        assert_eq!(element_hit_index(&cfg, 150.0 + 30.0, 100.0), None);
        // Elements are cleared on non-text cards
        cfg.kind = WidgetKind::Network;
        cfg.normalize();
        assert!(cfg.elements.is_empty());
    }

    #[test]
    fn old_text_config_without_new_fields_loads_with_safe_defaults() {
        let old = r#"{"id":"t1","kind":"text","title":"旧文字卡","body":"正文"}"#;
        let cfg: DesktopWidgetConfig = serde_json::from_str(old).unwrap();
        assert_eq!(cfg.kind, WidgetKind::Text);
        assert!(cfg.visible);
        assert!(cfg.elements.is_empty());
        assert_eq!(cfg.cycle_hours, 24);
    }

    #[test]
    fn speed_and_size_formatting() {
        assert_eq!(format_speed_rate(0.0, SpeedUnit::Auto), "0 B/s");
        assert_eq!(format_speed_rate(512.0 * 1024.0, SpeedUnit::Auto), "512.0 KB/s");
        assert_eq!(format_speed_rate(1_000_000.0 / 8.0, SpeedUnit::Bits), "1.00 Mbps");
        assert_eq!(format_data_size(3 * 1024 * 1024 * 1024), "3.00 GB");
    }

    #[test]
    fn weather_sticky_and_system_monitor_cards_roundtrip_and_normalize() {
        let mut dw = DesktopWidgetsConfig::default();
        let weather = DesktopWidgetConfig::for_kind(WidgetKind::Weather, 0);
        let mut note = DesktopWidgetConfig::for_kind(WidgetKind::StickyNote, 1);
        let mut mon = DesktopWidgetConfig::for_kind(WidgetKind::SystemMonitor, 2);

        assert!(note.toggle_checklist_line(1));
        assert!(note.body.contains("- [x] "));
        assert!(note.toggle_checklist_line(1));
        assert!(note.body.contains("- [ ] "));

        // Turning off all monitor switches falls back to CPU
        mon.show_cpu = false;
        mon.show_mem = false;
        mon.show_disk = false;
        mon.show_sys_chart = false;
        mon.show_uptime = false;

        dw.widgets.push(weather);
        dw.widgets.push(note);
        dw.widgets.push(mon);
        dw.normalize();

        assert_eq!(dw.widgets.len(), 3);
        assert_eq!(dw.widgets[0].kind, WidgetKind::Weather);
        assert_eq!(dw.widgets[1].kind, WidgetKind::StickyNote);
        assert_eq!(dw.widgets[2].kind, WidgetKind::SystemMonitor);
        assert!(dw.widgets[2].show_cpu);
        assert!(dw.any_visible_system_monitor());
        assert_eq!(dw.visible_weather_cities().len(), 1);
        let base_light = DesktopWidgetConfig::for_kind(WidgetKind::Text, 0);
        let base_dark = DesktopWidgetConfig::for_kind_with_theme(WidgetKind::Text, 0, true);
        for (i, kind) in [
            WidgetKind::Text,
            WidgetKind::Network,
            WidgetKind::Weather,
            WidgetKind::StickyNote,
            WidgetKind::SystemMonitor,
            WidgetKind::Calendar,
        ]
        .into_iter()
        .enumerate()
        {
            let c_light = DesktopWidgetConfig::for_kind(kind, i);
            assert_eq!(c_light.opacity, 1.0);
            assert_eq!(c_light.bg_color, base_light.bg_color);
            assert_eq!(c_light.title_color, base_light.title_color);
            assert_eq!(c_light.text_color, base_light.text_color);
            assert_eq!(c_light.accent_color, base_light.accent_color);
            assert_eq!(c_light.corner_radius, base_light.corner_radius);

            let c_dark = DesktopWidgetConfig::for_kind_with_theme(kind, i, true);
            assert_eq!(c_dark.opacity, 1.0);
            assert_eq!(c_dark.bg_color, base_dark.bg_color);
            assert_eq!(c_dark.title_color, base_dark.title_color);
            assert_eq!(c_dark.text_color, base_dark.text_color);
            assert_eq!(c_dark.accent_color, base_dark.accent_color);
            assert_eq!(c_dark.corner_radius, base_dark.corner_radius);
        }
    }

    #[test]
    fn sticky_inline_helpers_append_and_clean_todos() {
        let base = "- [ ] 第一项\n普通说明";
        let appended = DesktopWidgetConfig::append_todo_line(base);
        assert_eq!(appended, "- [ ] 第一项\n普通说明\n- [ ] ");
        // An empty note gets a todo line without a leading blank line.
        assert_eq!(DesktopWidgetConfig::append_todo_line(""), "- [ ] ");
        // Existing trailing newline is respected rather than doubled.
        assert_eq!(DesktopWidgetConfig::append_todo_line("abc\n"), "abc\n- [ ] ");

        // Editor returns CRLF text (Windows EDIT control): normalize and clean trailing empties.
        assert_eq!(
            DesktopWidgetConfig::clean_edited_body("第一行\r\n- [x] 已完成\r\n- [ ] \r\n\r\n"),
            "第一行\n- [x] 已完成"
        );
        // Content after an empty todo is preserved; only trailing empty todos are removed.
        assert_eq!(
            DesktopWidgetConfig::clean_edited_body("- [ ] 保留\n- [ ] \n- [ ] 后续"),
            "- [ ] 保留\n- [ ] \n- [ ] 后续"
        );
        assert_eq!(DesktopWidgetConfig::clean_edited_body("  \r\n- [ ] "), "");
    }

    #[test]
    fn sticky_checklist_continuation_only_for_checklist_lines() {
        assert_eq!(DesktopWidgetConfig::checklist_continuation("- [ ] 买牛奶"), "- [ ] ");
        assert_eq!(DesktopWidgetConfig::checklist_continuation("  - [x] 完成"), "- [ ] ");
        assert_eq!(DesktopWidgetConfig::checklist_continuation("- [X] 大写"), "- [ ] ");
        assert_eq!(DesktopWidgetConfig::checklist_continuation("普通文字"), "");
        assert_eq!(DesktopWidgetConfig::checklist_continuation("- 普通列表"), "");
    }

    #[test]
    fn sticky_checklist_enter_op_supports_middle_lines_and_empty_exit() {
        let buf = "- [ ] 第一项\r\n  - [x] 第二项\r\n- [ ] \r\n普通说明";
        let utf16: Vec<u16> = buf.encode_utf16().collect();

        // Caret at end of line 0 ("- [ ] 第一项"), right before '\r': continues checklist!
        let l0_end = "- [ ] 第一项".encode_utf16().count();
        assert_eq!(
            DesktopWidgetConfig::checklist_enter_op(&utf16, l0_end, l0_end),
            Some(ChecklistEnterOp::InsertContinuation("\r\n- [ ] ".to_string()))
        );

        // Caret inside line 0 (middle of text): lets native EDIT split line normally.
        assert_eq!(DesktopWidgetConfig::checklist_enter_op(&utf16, 6, 6), None);

        // Caret at end of indented line 1 ("  - [x] 第二项"): preserves indentation.
        let l1_end = "- [ ] 第一项\r\n  - [x] 第二项".encode_utf16().count();
        assert_eq!(
            DesktopWidgetConfig::checklist_enter_op(&utf16, l1_end, l1_end),
            Some(ChecklistEnterOp::InsertContinuation("\r\n  - [ ] ".to_string()))
        );

        // Caret at end of empty todo line 2 ("- [ ] "): clears prefix to exit todo mode!
        let l2_start = "- [ ] 第一项\r\n  - [x] 第二项\r\n".encode_utf16().count();
        let l2_end = "- [ ] 第一项\r\n  - [x] 第二项\r\n- [ ] ".encode_utf16().count();
        assert_eq!(
            DesktopWidgetConfig::checklist_enter_op(&utf16, l2_end, l2_end),
            Some(ChecklistEnterOp::ClearEmptyPrefix {
                line_start: l2_start,
                line_end: l2_end,
            })
        );

        // Caret at end of plain text line 3: returns None.
        assert_eq!(
            DesktopWidgetConfig::checklist_enter_op(&utf16, utf16.len(), utf16.len()),
            None
        );
    }
}
