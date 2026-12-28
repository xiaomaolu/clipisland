use serde_json::Value;

/// Parsed CSS/design color value detected from a clipboard text item.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmartColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl SmartColor {
    pub fn rgba_f32(&self) -> [f32; 4] {
        [
            self.r as f32 / 255.0,
            self.g as f32 / 255.0,
            self.b as f32 / 255.0,
            self.a as f32 / 255.0,
        ]
    }

    pub fn to_hex(&self) -> String {
        if self.a == 255 {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }

    pub fn to_rgb_string(&self) -> String {
        if self.a == 255 {
            format!("rgb({}, {}, {})", self.r, self.g, self.b)
        } else {
            format!(
                "rgba({}, {}, {}, {:.2})",
                self.r,
                self.g,
                self.b,
                self.a as f32 / 255.0
            )
        }
    }

    pub fn to_hsl_string(&self) -> String {
        let rf = self.r as f32 / 255.0;
        let gf = self.g as f32 / 255.0;
        let bf = self.b as f32 / 255.0;
        let max = rf.max(gf).max(bf);
        let min = rf.min(gf).min(bf);
        let l = (max + min) * 0.5;
        let d = max - min;
        let (h, s) = if d.abs() < 1e-6 {
            (0.0, 0.0)
        } else {
            let s = d / (1.0 - (2.0 * l - 1.0).abs());
            let mut h = if (max - rf).abs() < 1e-6 {
                ((gf - bf) / d) % 6.0
            } else if (max - gf).abs() < 1e-6 {
                (bf - rf) / d + 2.0
            } else {
                (rf - gf) / d + 4.0
            };
            h *= 60.0;
            if h < 0.0 {
                h += 360.0;
            }
            (h, s)
        };
        format!(
            "hsl({}deg, {}%, {}%)",
            h.round() as i32,
            (s * 100.0).round() as i32,
            (l * 100.0).round() as i32
        )
    }

    /// Converts HEX -> RGB or RGB -> HEX for `Shift+Enter` quick conversion.
    pub fn alternate_format(&self, original: &str) -> String {
        if original.trim().starts_with('#') {
            self.to_rgb_string()
        } else {
            self.to_hex()
        }
    }
}

/// Parses `#RGB`, `#RRGGBB`, `#RRGGBBAA`, `rgb(r,g,b)`, or `rgba(r,g,b,a)`.
pub fn parse_color(input: &str) -> Option<SmartColor> {
    let s = input.trim();
    if s.len() > 40 || s.contains('\n') {
        return None;
    }

    if let Some(hex) = s.strip_prefix('#') {
        let bytes = hex.as_bytes();
        return match bytes.len() {
            3 => {
                let r = hex_nibble(bytes[0])? * 17;
                let g = hex_nibble(bytes[1])? * 17;
                let b = hex_nibble(bytes[2])? * 17;
                Some(SmartColor { r, g, b, a: 255 })
            }
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some(SmartColor { r, g, b, a: 255 })
            }
            8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
                Some(SmartColor { r, g, b, a })
            }
            _ => None,
        };
    }

    if !s.as_bytes().first().is_some_and(|b| matches!(b, b'r' | b'R')) {
        return None;
    }

    let lower = s.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("rgb(")
        .or_else(|| lower.strip_prefix("rgba("))
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split(',').map(|p| p.trim()).collect();
        if parts.len() == 3 || parts.len() == 4 {
            let r = parts[0].parse::<u8>().ok()?;
            let g = parts[1].parse::<u8>().ok()?;
            let b = parts[2].parse::<u8>().ok()?;
            let a = if parts.len() == 4 {
                let af = parts[3].parse::<f32>().ok()?;
                if !(0.0..=1.0).contains(&af) {
                    return None;
                }
                (af * 255.0).round() as u8
            } else {
                255
            };
            return Some(SmartColor { r, g, b, a });
        }
    }

    None
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Extracts a clean display domain (e.g., `figma.com`, `github.com`) from a URL.
pub fn extract_link_domain(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let after_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let host_port = after_scheme.split(['/', '?', '#']).next()?;
    let host = host_port.split('@').last()?.split(':').next()?;
    if host.is_empty() || !host.contains('.') {
        return None;
    }
    Some(host.strip_prefix("www.").unwrap_or(host).to_ascii_lowercase())
}

/// Zero-allocation check for valid JSON objects or arrays (up to 128 KB), used in 60fps icon painting.
pub fn is_valid_json(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.len() < 2 || trimmed.len() > 128 * 1024 {
        return false;
    }
    if !(trimmed.starts_with('{') && trimmed.ends_with('}')
        || trimmed.starts_with('[') && trimmed.ends_with(']'))
    {
        return false;
    }
    serde_json::from_str::<serde::de::IgnoredAny>(trimmed).is_ok()
}

/// Pretty-prints valid JSON objects or arrays (up to 128 KB) for clean preview display.
pub fn try_pretty_json(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.len() < 2 || trimmed.len() > 128 * 1024 {
        return None;
    }
    if !(trimmed.starts_with('{') && trimmed.ends_with('}')
        || trimmed.starts_with('[') && trimmed.ends_with(']'))
    {
        return None;
    }
    let val: Value = serde_json::from_str(trimmed).ok()?;
    serde_json::to_string_pretty(&val).ok()
}

/// Fast check for whether `ClipboardItem.metadata_json` contains non-empty OCR text
/// without allocating the full OCR string during 60fps list/card rendering.
#[inline]
pub fn has_ocr_text(metadata_json: &str) -> bool {
    if !metadata_json.contains("\"ocr_text\"") {
        return false;
    }
    serde_json::from_str::<Value>(metadata_json)
        .ok()
        .and_then(|v| v.get("ocr_text").and_then(|s| s.as_str()).map(|s| !s.trim().is_empty()))
        .unwrap_or(false)
}

/// Extracts indexed OCR text stored inside `ClipboardItem.metadata_json`.
pub fn extract_ocr_text(metadata_json: &str) -> Option<String> {
    if !metadata_json.contains("\"ocr_text\"") {
        return None;
    }
    let val: Value = serde_json::from_str(metadata_json).ok()?;
    let text = val.get("ocr_text")?.as_str()?.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_and_rgb_colors_and_converts() {
        let c1 = parse_color("#3d91ff").unwrap();
        assert_eq!(c1.to_hex(), "#3D91FF");
        assert_eq!(c1.to_rgb_string(), "rgb(61, 145, 255)");
        assert_eq!(c1.alternate_format("#3d91ff"), "rgb(61, 145, 255)");

        let c2 = parse_color("rgb(255, 0, 128)").unwrap();
        assert_eq!(c2.to_hex(), "#FF0080");
        assert_eq!(c2.alternate_format("rgb(255, 0, 128)"), "#FF0080");

        let c3 = parse_color("#fff").unwrap();
        assert_eq!(c3.to_hex(), "#FFFFFF");

        assert!(parse_color("hello world").is_none());
        assert!(parse_color("#12345").is_none());
    }

    #[test]
    fn extracts_clean_domain_and_pretty_json() {
        assert_eq!(
            extract_link_domain("https://www.figma.com/design/abc?node=1").as_deref(),
            Some("figma.com")
        );
        assert_eq!(
            extract_link_domain("http://github.com:443/xiaomaolu/clipisland").as_deref(),
            Some("github.com")
        );
        let pretty = try_pretty_json(r#"{"name":"ClipIsland","v":4}"#).unwrap();
        assert!(pretty.contains("\n  \"name\": \"ClipIsland\""));
        assert!(try_pretty_json("plain text").is_none());
    }
}
