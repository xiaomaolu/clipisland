use crate::model::{ClipboardFormatEntry, CoreError, Result};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, GenericImageView, ImageFormat, Rgb, RgbImage};
use serde_json::Value;
use std::io::Cursor;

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

/// Extracts the recorded `format_manifest` (`metadata_json["formats"]`) for format diagnostics.
pub fn extract_format_manifest(metadata_json: &str) -> Vec<ClipboardFormatEntry> {
    if !metadata_json.contains("\"formats\"") {
        return Vec::new();
    }
    serde_json::from_str::<Value>(metadata_json)
        .ok()
        .and_then(|v| v.get("formats").cloned())
        .and_then(|arr| serde_json::from_value(arr).ok())
        .unwrap_or_default()
}

/// Concise 1-line summary of recorded clipboard formats for diagnostic display.
pub fn format_manifest_summary(metadata_json: &str) -> Option<String> {
    let fmts = extract_format_manifest(metadata_json);
    if fmts.is_empty() {
        return None;
    }
    let names: Vec<&str> = fmts.iter().take(4).map(|f| f.name.as_str()).collect();
    let mut joined = names.join(" · ");
    if fmts.len() > 4 {
        joined.push_str(&format!(" +{}", fmts.len() - 4));
    }
    Some(joined)
}

/// Extracts merged source application names (`metadata_json["sources"]`), falling back to `primary`.
pub fn extract_merged_sources(metadata_json: &str, primary: Option<&str>) -> Vec<String> {
    if metadata_json.contains("\"sources\"") {
        if let Some(list) = serde_json::from_str::<Value>(metadata_json)
            .ok()
            .and_then(|v| v.get("sources").and_then(|a| a.as_array()).cloned())
        {
            let out: Vec<String> = list
                .into_iter()
                .filter_map(|v| v.as_str().map(str::trim).map(str::to_string))
                .filter(|s| !s.is_empty())
                .collect();
            if !out.is_empty() {
                return out;
            }
        }
    }
    primary
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| vec![s.to_string()])
        .unwrap_or_default()
}

/// Minifies valid JSON into a single compact line.
pub fn try_minify_json(text: &str) -> Option<String> {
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
    serde_json::to_string(&val).ok()
}

/// Trims outer whitespace, normalizes CRLF/CR to LF, strips trailing spaces per line, and
/// collapses runs of 3+ blank lines down to a single blank line.
pub fn clean_text_whitespace(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines_out: Vec<&str> = Vec::new();
    let mut blank_run = 0usize;
    for raw_line in normalized.trim().split('\n') {
        let line = raw_line.trim_end_matches([' ', '\t']);
        if line.is_empty() {
            blank_run += 1;
            if blank_run <= 1 {
                lines_out.push("");
            }
        } else {
            blank_run = 0;
            lines_out.push(line);
        }
    }
    lines_out.join("\n")
}

/// Converts full-width ASCII (`！`..`～`, `\u{3000}`) to half-width, normalizes curly quotes
/// (`“”‘’`) to straight ASCII quotes, and unifies line endings to LF.
pub fn normalize_fullwidth_and_quotes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                let _ = chars.next();
            }
            out.push('\n');
            continue;
        }
        match ch {
            '\u{3000}' => out.push(' '),
            '\u{FF01}'..='\u{FF5E}' => {
                if let Some(ascii) = char::from_u32(ch as u32 - 0xFEE0) {
                    out.push(ascii);
                } else {
                    out.push(ch);
                }
            }
            '“' | '”' | '„' | '‟' => out.push('"'),
            '‘' | '’' | '‚' | '‛' => out.push('\''),
            _ => out.push(ch),
        }
    }
    out
}

/// Returns true if `text` looks like one or more Windows, POSIX, UNC, or WSL file paths.
pub fn looks_like_file_path(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 8192 {
        return false;
    }
    let mut valid_lines = 0usize;
    for raw in trimmed.lines() {
        let s = raw.trim().trim_matches('"').trim_matches('\'');
        if s.is_empty() {
            continue;
        }
        if s.starts_with("http://") || s.starts_with("https://") {
            return false;
        }
        let bytes = s.as_bytes();
        let is_win_drive = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/');
        let is_unc = s.starts_with("\\\\") && s.len() >= 5;
        let is_wsl = s.starts_with("/mnt/") && bytes.len() >= 7 && bytes[5].is_ascii_alphabetic();
        let is_unix_abs = s.starts_with('/')
            && !s.starts_with("//")
            && s.len() >= 3
            && !s.contains(' ')
            && s[1..].contains('/');
        if is_win_drive || is_unc || is_wsl || is_unix_abs {
            valid_lines += 1;
        } else {
            return false;
        }
    }
    valid_lines > 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathStyle {
    /// `C:\Users\foo\bar.rs`
    WindowsBackslash,
    /// `C:/Users/foo/bar.rs`
    PosixSlash,
    /// `/mnt/c/Users/foo/bar.rs`
    WslMount,
}

/// Converts single-line or multi-line file paths between Windows `\`, POSIX `/`, and WSL `/mnt/<drive>/...`.
pub fn convert_path_style(input: &str, style: PathStyle) -> String {
    input
        .lines()
        .map(|line| convert_single_path(line, style))
        .collect::<Vec<_>>()
        .join("\n")
}

fn convert_single_path(raw: &str, style: PathStyle) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(trimmed);

    // Handle \\wsl$\Distro\path or \\wsl.localhost\Distro\path
    let lower = unquoted.to_ascii_lowercase();
    if let Some(rest) = lower
        .strip_prefix("\\\\wsl$\\")
        .or_else(|| lower.strip_prefix("\\\\wsl.localhost\\"))
    {
        let orig_rest = &unquoted[unquoted.len() - rest.len()..];
        if let Some(slash_idx) = orig_rest.find(['\\', '/']) {
            let unix_tail = orig_rest[slash_idx..].replace('\\', "/");
            return match style {
                PathStyle::WindowsBackslash => unquoted.replace('/', "\\"),
                PathStyle::PosixSlash | PathStyle::WslMount => unix_tail,
            };
        }
    }

    // Parse `/mnt/<drive>/...`
    let b = unquoted.as_bytes();
    if unquoted.starts_with("/mnt/")
        && b.len() >= 6
        && b[5].is_ascii_alphabetic()
        && (b.len() == 6 || b[6] == b'/')
    {
        let drive = (b[5] as char).to_ascii_uppercase();
        let tail = if b.len() > 6 { &unquoted[6..] } else { "" };
        return match style {
            PathStyle::WslMount => format!("/mnt/{}{}", drive.to_ascii_lowercase(), tail.replace('\\', "/")),
            PathStyle::PosixSlash => {
                let t = tail.replace('\\', "/");
                if t.is_empty() {
                    format!("{drive}:/")
                } else {
                    format!("{drive}:{t}")
                }
            }
            PathStyle::WindowsBackslash => {
                let t = tail.replace('/', "\\");
                if t.is_empty() {
                    format!("{drive}:\\")
                } else {
                    format!("{drive}:{t}")
                }
            }
        };
    }

    // Parse `<Drive>:\...` or `<Drive>:/...`
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        let drive_upper = (b[0] as char).to_ascii_uppercase();
        let drive_lower = (b[0] as char).to_ascii_lowercase();
        let tail = &unquoted[2..];
        return match style {
            PathStyle::WindowsBackslash => {
                let t = tail.replace('/', "\\");
                if t.is_empty() {
                    format!("{drive_upper}:\\")
                } else if t.starts_with('\\') {
                    format!("{drive_upper}:{t}")
                } else {
                    format!("{drive_upper}:\\{t}")
                }
            }
            PathStyle::PosixSlash => {
                let t = tail.replace('\\', "/");
                if t.is_empty() {
                    format!("{drive_upper}:/")
                } else if t.starts_with('/') {
                    format!("{drive_upper}:{t}")
                } else {
                    format!("{drive_upper}:/{t}")
                }
            }
            PathStyle::WslMount => {
                let t = tail.replace('\\', "/");
                let clean_t = t.trim_start_matches('/');
                if clean_t.is_empty() {
                    format!("/mnt/{drive_lower}")
                } else {
                    format!("/mnt/{drive_lower}/{clean_t}")
                }
            }
        };
    }

    match style {
        PathStyle::WindowsBackslash => unquoted.replace('/', "\\"),
        PathStyle::PosixSlash | PathStyle::WslMount => unquoted.replace('\\', "/"),
    }
}

/// Fast check for whether plain text (TSV) or HTML clipboard payload contains a convertible table.
pub fn can_convert_to_markdown_table(plain: &str, html: Option<&str>) -> bool {
    if let Some(h) = html {
        let lower = h.to_ascii_lowercase();
        if lower.contains("<table") && lower.contains("<tr") && (lower.contains("<td") || lower.contains("<th")) {
            return true;
        }
    }
    let tab_lines: Vec<&str> = plain
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .take(8)
        .collect();
    tab_lines.len() >= 2 && tab_lines.iter().all(|l| l.contains('\t'))
}

/// Converts an HTML `<table>` (from Excel/Word/Web) or TSV text into a GitHub-Flavored Markdown table.
pub fn convert_to_markdown_table(plain: &str, html: Option<&str>) -> Option<String> {
    if let Some(h) = html {
        if let Some(rows) = parse_html_table_rows(h) {
            if let Some(md) = rows_to_markdown_table(&rows) {
                return Some(md);
            }
        }
    }
    let non_empty: Vec<&str> = plain
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty())
        .collect();
    if non_empty.len() < 2 || !non_empty.iter().any(|l| l.contains('\t')) {
        return None;
    }
    let rows: Vec<Vec<String>> = non_empty
        .into_iter()
        .map(|line| line.split('\t').map(|c| sanitize_md_cell(c)).collect())
        .collect();
    rows_to_markdown_table(&rows)
}

fn sanitize_md_cell(raw: &str) -> String {
    let collapsed = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    collapsed.replace('|', "\\|")
}

fn rows_to_markdown_table(rows: &[Vec<String>]) -> Option<String> {
    if rows.is_empty() {
        return None;
    }
    let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    if cols == 0 || (rows.len() < 2 && cols < 2) {
        return None;
    }
    let mut out = String::new();
    for (r_idx, row) in rows.iter().enumerate() {
        out.push('|');
        for c_idx in 0..cols {
            let cell = row.get(c_idx).map(String::as_str).unwrap_or("");
            out.push(' ');
            out.push_str(cell);
            out.push_str(" |");
        }
        out.push('\n');
        if r_idx == 0 {
            out.push('|');
            for _ in 0..cols {
                out.push_str(" --- |");
            }
            out.push('\n');
        }
    }
    Some(out.trim_end().to_string())
}

fn parse_html_table_rows(html: &str) -> Option<Vec<Vec<String>>> {
    let lower = html.to_ascii_lowercase();
    let tbl_start = lower.find("<table")?;
    let tbl_end = lower[tbl_start..]
        .find("</table>")
        .map(|i| tbl_start + i + 8)
        .unwrap_or(html.len());
    let slice = &html[tbl_start..tbl_end];
    let slice_lower = &lower[tbl_start..tbl_end];

    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut pos = 0usize;
    while let Some(tr_rel) = slice_lower[pos..].find("<tr") {
        let tr_open = pos + tr_rel;
        let Some(tr_body_rel) = slice_lower[tr_open..].find('>') else {
            break;
        };
        let tr_body_start = tr_open + tr_body_rel + 1;
        let tr_end = slice_lower[tr_body_start..]
            .find("</tr>")
            .map(|i| tr_body_start + i)
            .unwrap_or(slice.len());

        let row_html = &slice[tr_body_start..tr_end];
        let row_lower = &slice_lower[tr_body_start..tr_end];
        let mut cells: Vec<String> = Vec::new();
        let mut cpos = 0usize;
        while cpos < row_lower.len() {
            let next_td = row_lower[cpos..].find("<td");
            let next_th = row_lower[cpos..].find("<th");
            let (cell_rel, close_tag) = match (next_td, next_th) {
                (Some(d), Some(h)) if h < d => (h, "</th>"),
                (Some(d), _) => (d, "</td>"),
                (None, Some(h)) => (h, "</th>"),
                (None, None) => break,
            };
            let cell_open = cpos + cell_rel;
            let Some(gt_rel) = row_lower[cell_open..].find('>') else {
                break;
            };
            let content_start = cell_open + gt_rel + 1;
            let content_end = row_lower[content_start..]
                .find(close_tag)
                .map(|i| content_start + i)
                .unwrap_or(row_html.len());
            let text = strip_html_tags_and_entities(&row_html[content_start..content_end]);
            cells.push(sanitize_md_cell(&text));
            cpos = (content_end + close_tag.len()).min(row_lower.len());
        }
        if !cells.is_empty() {
            rows.push(cells);
        }
        pos = (tr_end + 5).min(slice.len());
    }
    if rows.is_empty() {
        None
    } else {
        Some(rows)
    }
}

fn strip_html_tags_and_entities(fragment: &str) -> String {
    let mut raw = String::with_capacity(fragment.len());
    let mut in_tag = false;
    for ch in fragment.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                raw.push(' ');
            }
            _ if !in_tag => raw.push(ch),
            _ => {}
        }
    }
    raw.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

fn composite_white_rgb(decoded: DynamicImage, max_edge: Option<u32>) -> RgbImage {
    let resized = match max_edge {
        Some(limit) if limit > 0 => {
            let (w, h) = decoded.dimensions();
            if w > limit || h > limit {
                decoded.resize(limit, limit, image::imageops::FilterType::Triangle)
            } else {
                decoded
            }
        }
        _ => decoded,
    };
    let rgba = resized.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut rgb = RgbImage::new(w, h);
    for (x, y, px) in rgba.enumerate_pixels() {
        let a = px[3] as u16;
        let inv = 255u16 - a;
        let r = ((px[0] as u16 * a + 255 * inv + 127) / 255) as u8;
        let g = ((px[1] as u16 * a + 255 * inv + 127) / 255) as u8;
        let b = ((px[2] as u16 * a + 255 * inv + 127) / 255) as u8;
        rgb.put_pixel(x, y, Rgb([r, g, b]));
    }
    rgb
}

/// Composites a PNG image onto a pure `#FFFFFF` white background (eliminating black alpha borders
/// in chat/office apps) and optionally downscales to `max_edge`, returning PNG bytes.
pub fn flatten_png_onto_white_png(png_bytes: &[u8], max_edge: Option<u32>) -> Result<Vec<u8>> {
    let decoded =
        image::load_from_memory(png_bytes).map_err(|e| CoreError::Image(e.to_string()))?;
    let rgb = composite_white_rgb(decoded, max_edge);
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(rgb)
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .map_err(|e| CoreError::Image(e.to_string()))?;
    Ok(out)
}

/// Composites a PNG image onto `#FFFFFF` white background, optionally downscales oversized images
/// to `max_edge`, and encodes compressed JPEG bytes at `quality` (`1..=100`).
pub fn encode_white_bg_jpeg(
    png_bytes: &[u8],
    quality: u8,
    max_edge: Option<u32>,
) -> Result<Vec<u8>> {
    let decoded =
        image::load_from_memory(png_bytes).map_err(|e| CoreError::Image(e.to_string()))?;
    let rgb = composite_white_rgb(decoded, max_edge);
    let mut out = Vec::new();
    let mut enc = JpegEncoder::new_with_quality(&mut out, quality.clamp(30, 98));
    enc.encode_image(&DynamicImage::ImageRgb8(rgb))
        .map_err(|e| CoreError::Image(e.to_string()))?;
    Ok(out)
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
        assert_eq!(
            try_minify_json(&pretty).as_deref(),
            Some(r#"{"name":"ClipIsland","v":4}"#)
        );
        assert!(try_pretty_json("plain text").is_none());
    }

    #[test]
    fn paste_as_path_styles_convert_windows_posix_and_wsl() {
        let win = r#"C:\Users\alice\repo\src\main.rs"#;
        assert!(looks_like_file_path(win));
        assert_eq!(
            convert_path_style(win, PathStyle::PosixSlash),
            "C:/Users/alice/repo/src/main.rs"
        );
        assert_eq!(
            convert_path_style(win, PathStyle::WslMount),
            "/mnt/c/Users/alice/repo/src/main.rs"
        );
        assert_eq!(
            convert_path_style("/mnt/d/work/demo.txt", PathStyle::WindowsBackslash),
            r#"D:\work\demo.txt"#
        );
        assert!(!looks_like_file_path("https://example.com/a/b"));
    }

    #[test]
    fn paste_as_converts_tsv_and_html_tables_to_markdown() {
        let tsv = "模块\t耗时\t状态\n存储\t1.2ms\tOK\n渲染\t0.8ms\tOK\n";
        assert!(can_convert_to_markdown_table(tsv, None));
        let md = convert_to_markdown_table(tsv, None).unwrap();
        assert!(md.contains("| 模块 | 耗时 | 状态 |"));
        assert!(md.contains("| --- | --- | --- |"));
        assert!(md.contains("| 存储 | 1.2ms | OK |"));

        let html = "<html><body><table><tr><th>Col A</th><th>Col B</th></tr><tr><td>1|2</td><td>&amp;ok</td></tr></table></body></html>";
        assert!(can_convert_to_markdown_table("", Some(html)));
        let md_html = convert_to_markdown_table("", Some(html)).unwrap();
        assert!(md_html.contains("| Col A | Col B |"));
        assert!(md_html.contains("| 1\\|2 | &ok |"));
    }

    #[test]
    fn paste_as_cleans_whitespace_fullwidth_and_flattens_transparent_image() {
        let messy = "  Ｈｅｌｌｏ　“世界”  \r\n\r\n\r\n\r\n  第二行   \r\n";
        let cleaned = clean_text_whitespace(&normalize_fullwidth_and_quotes(messy));
        assert_eq!(cleaned, "Hello \"世界\"\n\n  第二行");

        // 4x4 transparent RGBA image -> white background PNG & JPEG
        let mut rgba = image::RgbaImage::new(4, 4);
        for px in rgba.pixels_mut() {
            *px = image::Rgba([0, 0, 0, 0]);
        }
        let mut src_png = Vec::new();
        DynamicImage::ImageRgba8(rgba)
            .write_to(&mut Cursor::new(&mut src_png), ImageFormat::Png)
            .unwrap();

        let white_png = flatten_png_onto_white_png(&src_png, Some(2)).unwrap();
        let decoded = image::load_from_memory(&white_png).unwrap().to_rgb8();
        assert_eq!(decoded.dimensions(), (2, 2));
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 255, 255]);

        let jpg = encode_white_bg_jpeg(&src_png, 85, Some(4)).unwrap();
        assert!(jpg.starts_with(&[0xFF, 0xD8]));
    }
}

