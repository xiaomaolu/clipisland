//! Desktop widgets ("desktop tabs"): free-floating cards drawn on the desktop.
//!
//! The common style/geometry lives in [`DesktopWidgetConfig`]; [`WidgetKind`] selects the
//! data module. Only custom text ships today — weather and network-speed modules can be
//! added later without changing persistence, the window layer or the settings page.

use serde::{Deserialize, Serialize};

pub const MAX_DESKTOP_WIDGETS: usize = 20;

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
pub const WIDGET_MAX_TITLE_CHARS: usize = 80;
pub const WIDGET_MAX_BODY_CHARS: usize = 4000;

pub const WIDGET_DEFAULT_BG: &str = "#2B2D31";
pub const WIDGET_DEFAULT_TITLE_COLOR: &str = "#C3C8D0";
pub const WIDGET_DEFAULT_TEXT_COLOR: &str = "#F5F6F7";
pub const WIDGET_DEFAULT_ACCENT_COLOR: &str = "#5FE3A1";
pub const WIDGET_DEFAULT_OPACITY: f32 = 0.92;
pub const WIDGET_DEFAULT_TITLE_SIZE: f32 = 13.0;
pub const WIDGET_DEFAULT_BODY_SIZE: f32 = 30.0;
pub const WIDGET_DEFAULT_WIDTH: i32 = 360;
pub const WIDGET_DEFAULT_HEIGHT: i32 = 160;
pub const WIDGET_DEFAULT_CORNER: i32 = 20;
pub const WIDGET_DEFAULT_TITLE: &str = "自定义文本";
pub const WIDGET_DEFAULT_BODY: &str = "在这里输入你想放在桌面上的文字";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WidgetKind {
    #[default]
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WidgetLayer {
    /// Floating above ordinary windows.
    #[default]
    TopMost,
    /// Sitting on the desktop layer: covered by ordinary windows, visible when at the desktop.
    Desktop,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopWidgetConfig {
    /// Stable identifier used to match runtime windows across config updates.
    pub id: String,
    /// Data module shown in the card.
    pub kind: WidgetKind,
    /// Small heading (optional, empty hides the heading + accent bar).
    pub title: String,
    /// Main text body (multi-line).
    pub body: String,
    /// Physical screen coordinates (px) of the card's top-left corner (excluding shadow margin).
    pub x: i32,
    pub y: i32,
    /// Logical dimensions in DIPs (scaled by the monitor DPI when drawn).
    pub width: i32,
    pub height: i32,
    pub corner_radius: i32,
    /// `#RRGGBB` colours.
    pub bg_color: String,
    pub title_color: String,
    pub text_color: String,
    pub accent_color: String,
    /// Overall card opacity (background, text and shadow multiplier), 0.15..=1.0.
    pub opacity: f32,
    pub title_size: f32,
    pub body_size: f32,
    /// When true the card is transparent to mouse input (click-through).
    pub click_through: bool,
    pub layer: WidgetLayer,
}

impl Default for DesktopWidgetConfig {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            kind: WidgetKind::Text,
            title: WIDGET_DEFAULT_TITLE.into(),
            body: WIDGET_DEFAULT_BODY.into(),
            x: 180,
            y: 140,
            width: WIDGET_DEFAULT_WIDTH,
            height: WIDGET_DEFAULT_HEIGHT,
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
        }
    }
}

impl DesktopWidgetConfig {
    /// Clamps all configurable values into safe ranges and canonicalises displayed fields.
    pub fn normalize(&mut self) {
        if self.id.trim().is_empty() {
            self.id = uuid::Uuid::new_v4().to_string();
        }
        self.title = self.title.trim_end().chars().take(WIDGET_MAX_TITLE_CHARS).collect();
        self.body = self.body.chars().take(WIDGET_MAX_BODY_CHARS).collect();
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
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopWidgetsConfig {
    /// Global switch for all desktop widgets.
    pub enabled: bool,
    pub widgets: Vec<DesktopWidgetConfig>,
}

impl Default for DesktopWidgetsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            widgets: Vec::new(),
        }
    }
}

impl DesktopWidgetsConfig {
    pub fn normalize(&mut self) {
        self.widgets.truncate(MAX_DESKTOP_WIDGETS);
        let mut seen: Vec<String> = Vec::with_capacity(self.widgets.len());
        for widget in &mut self.widgets {
            widget.normalize();
            if seen.iter().any(|id| id == &widget.id) {
                widget.id = uuid::Uuid::new_v4().to_string();
            }
            seen.push(widget.id.clone());
        }
    }
}

/// Canonicalises `#RGB` / `#RRGGBB` (leading `#` optional) to upper-case `#RRGGBB`.
/// Invalid input returns `fallback`.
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

/// Parses `#RRGGBB` (or `#RGB`) into linear-free sRGB components in `0.0..=1.0`.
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

/// Converts a colour string into `[r, g, b, a]` with `a = opacity` (0..=1).
pub fn hex_to_rgba(input: &str, fallback: [f32; 3], opacity: f32) -> [f32; 4] {
    let rgb = parse_hex_color(input).unwrap_or(fallback);
    [rgb[0], rgb[1], rgb[2], opacity.clamp(0.0, 1.0)]
}

/// Default cascade position for a newly added widget (physical px).
pub fn default_new_widget_position(index: usize) -> (i32, i32) {
    let step = (index % 8) as i32;
    (180 + step * 32, 140 + step * 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_widget_roundtrips_through_json_with_defaults() {
        let mut cfg = DesktopWidgetConfig::default();
        cfg.title = "保持情绪干净".into();
        cfg.body = "第一行\n第二行".into();
        cfg.x = 300;
        cfg.y = 220;
        cfg.width = 512;
        cfg.height = 172;
        cfg.opacity = 0.8;
        cfg.click_through = true;
        cfg.layer = WidgetLayer::Desktop;
        let json = serde_json::to_string(&cfg).unwrap();
        let back: DesktopWidgetConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, cfg);

        // Missing fields fall back to usable defaults (forward compatible with older configs).
        let minimal: DesktopWidgetConfig = serde_json::from_str(r#"{"id":"w1","title":"只写标题"}"#).unwrap();
        assert_eq!(minimal.id, "w1");
        assert_eq!(minimal.title, "只写标题");
        assert_eq!(minimal.width, WIDGET_DEFAULT_WIDTH);
        assert_eq!(minimal.layer, WidgetLayer::TopMost);
        assert!(!minimal.click_through);
        assert!(minimal.body.contains("文字"));
    }

    #[test]
    fn normalize_clamps_ranges_and_repairs_invalid_values() {
        let mut w = DesktopWidgetConfig {
            id: "  ".into(),
            title: "x".repeat(WIDGET_MAX_TITLE_CHARS + 20),
            body: "y".repeat(WIDGET_MAX_BODY_CHARS + 50),
            width: 10,
            height: 999_999,
            corner_radius: 500,
            bg_color: "not-a-color".into(),
            title_color: "#abc".into(),
            text_color: " #a1B2c3 ".into(),
            accent_color: "#12".into(),
            opacity: 5.0,
            title_size: 1.0,
            body_size: 9999.0,
            ..Default::default()
        };
        w.normalize();
        assert!(!w.id.trim().is_empty());
        assert_eq!(w.title.chars().count(), WIDGET_MAX_TITLE_CHARS);
        assert_eq!(w.body.chars().count(), WIDGET_MAX_BODY_CHARS);
        assert_eq!(w.width, WIDGET_MIN_WIDTH);
        assert_eq!(w.height, WIDGET_MAX_HEIGHT);
        // Radius clamped to half of the smaller side (width 120 -> 60).
        assert_eq!(w.corner_radius, 60);
        assert_eq!(w.bg_color, WIDGET_DEFAULT_BG);
        assert_eq!(w.title_color, "#AABBCC");
        assert_eq!(w.text_color, "#A1B2C3");
        assert_eq!(w.accent_color, WIDGET_DEFAULT_ACCENT_COLOR);
        assert!((w.opacity - 1.0).abs() < f32::EPSILON);
        assert!((w.title_size - WIDGET_MIN_TITLE_SIZE).abs() < f32::EPSILON);
        assert!((w.body_size - WIDGET_MAX_BODY_SIZE).abs() < f32::EPSILON);
    }

    #[test]
    fn normalize_rejects_nan_opacity_and_deduplicates_ids() {
        let mut list = DesktopWidgetsConfig {
            enabled: true,
            widgets: vec![
                DesktopWidgetConfig { id: "same".into(), opacity: f32::NAN, title_size: f32::INFINITY, ..Default::default() },
                DesktopWidgetConfig { id: "same".into(), ..Default::default() },
            ],
        };
        list.normalize();
        assert!((list.widgets[0].opacity - WIDGET_DEFAULT_OPACITY).abs() < f32::EPSILON);
        assert!((list.widgets[0].title_size - WIDGET_DEFAULT_TITLE_SIZE).abs() < f32::EPSILON);
        assert_ne!(list.widgets[0].id, list.widgets[1].id);
    }

    #[test]
    fn widget_list_is_capped() {
        let mut list = DesktopWidgetsConfig {
            enabled: true,
            widgets: (0..(MAX_DESKTOP_WIDGETS + 5)).map(|_| DesktopWidgetConfig::default()).collect(),
        };
        list.normalize();
        assert_eq!(list.widgets.len(), MAX_DESKTOP_WIDGETS);
    }

    #[test]
    fn hex_colour_helpers() {
        assert_eq!(normalize_hex_color("ff8800", ""), "#FF8800");
        assert_eq!(normalize_hex_color("#f80", ""), "#FF8800");
        assert_eq!(normalize_hex_color("nope", "#112233"), "#112233");
        assert_eq!(normalize_hex_color("nope", ""), "");
        let rgb = parse_hex_color("#FF8000").unwrap();
        assert!((rgb[0] - 1.0).abs() < 1e-6);
        assert!((rgb[1] - 128.0 / 255.0).abs() < 1e-6);
        assert!(rgb[2].abs() < 1e-6);
        assert!(parse_hex_color("xyz").is_none());
        let rgba = hex_to_rgba("#000000", [0.5, 0.5, 0.5], 0.35);
        assert!((rgba[3] - 0.35).abs() < f32::EPSILON);
    }

    #[test]
    fn app_config_without_widgets_field_keeps_feature_available_with_no_cards() {
        let raw = r#"{"autostart":true,"appearance":{"theme":"light"}}"#;
        let cfg: crate::config::AppConfig = serde_json::from_str(raw).unwrap();
        assert!(cfg.desktop_widgets.enabled);
        assert!(cfg.desktop_widgets.widgets.is_empty());
        assert!(cfg.autostart);
    }
}
