//! Lightweight pure-Rust Markdown parser & editor helpers for ClipIsland Sticky Notes.
//!
//! Designed for fast, zero-dependency DirectWrite rendering:
//! - Block elements: H1–H3 headings, checklists (`- [ ]` / `- [x]` + `!` high-priority),
//!   unordered & ordered lists, blockquotes (`>`), fenced code blocks (```` ``` ````), horizontal
//!   rules (`---`), paragraphs, and spacers.
//! - Inline elements: `**bold**`, `*italic*`, `~~strikethrough~~`, `` `code` ``, and
//!   `[label](https://...)` links.
//! - Every interactive block preserves its exact 0-based `line_idx` into the source body so
//!   direct checkbox toggling always mutates the right line even when a leading `# Title` is
//!   folded into the card header.

/// A single styled inline run inside a Markdown block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineRun {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: Option<String>,
}

impl InlineRun {
    fn plain(text: String) -> Self {
        Self {
            text,
            bold: false,
            italic: false,
            strike: false,
            code: false,
            link: None,
        }
    }
}

/// Flattened UTF-16 span matching DirectWrite's `DWRITE_TEXT_RANGE` indexing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Utf16Span {
    pub start_u16: u32,
    pub len_u16: u32,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: Option<String>,
}

/// Flattened plain text plus UTF-16 style ranges ready for `IDWriteTextLayout`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlattenedInline {
    pub text: String,
    pub spans: Vec<Utf16Span>,
}

/// Parsed Markdown block with 0-based source line indices for interactive items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdBlock {
    Heading {
        level: u8,
        line_idx: usize,
        runs: Vec<InlineRun>,
    },
    Todo {
        checked: bool,
        high_priority: bool,
        line_idx: usize,
        runs: Vec<InlineRun>,
    },
    Bullet {
        line_idx: usize,
        runs: Vec<InlineRun>,
    },
    Ordered {
        number: u32,
        line_idx: usize,
        runs: Vec<InlineRun>,
    },
    Quote {
        line_idx: usize,
        runs: Vec<InlineRun>,
    },
    CodeBlock {
        lang: String,
        code: String,
    },
    Rule,
    Paragraph {
        line_idx: usize,
        runs: Vec<InlineRun>,
    },
    Spacer,
}

/// Extracts the first non-empty line if it is an H1 Markdown heading (`# Title`).
/// Returns `None` for `##` / `###` or plain text.
pub fn extract_h1_title(body: &str) -> Option<String> {
    let norm = body.replace("\r\n", "\n").replace('\r', "\n");
    for line in norm.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(rest) = t.strip_prefix("# ") {
            let clean = rest.trim().trim_end_matches('#').trim();
            if !clean.is_empty() {
                return Some(clean.chars().take(40).collect());
            }
        }
        return None;
    }
    None
}

/// Parses a Markdown note body into blocks.
///
/// When `skip_leading_h1_matching` is `Some(card_title)` and the first non-empty line is an H1
/// heading whose text matches `card_title` (case-insensitive), that heading line is omitted from
/// the rendered body (so it isn't duplicated under the card's own header) while all subsequent
/// blocks preserve their original 0-based `line_idx` into `body`.
pub fn parse_markdown(body: &str, skip_leading_h1_matching: Option<&str>) -> Vec<MdBlock> {
    let norm = body.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = norm.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0usize;
    let mut seen_non_empty = false;

    while i < lines.len() {
        let raw = lines[i];
        let trimmed = raw.trim();

        if trimmed.is_empty() {
            if seen_non_empty && !matches!(blocks.last(), Some(MdBlock::Spacer)) {
                blocks.push(MdBlock::Spacer);
            }
            i += 1;
            continue;
        }

        // Fenced code block ```lang ... ```
        if let Some(fence_rest) = trimmed.strip_prefix("```") {
            seen_non_empty = true;
            let lang = fence_rest.trim().to_string();
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() {
                if lines[i].trim().starts_with("```") {
                    i += 1;
                    break;
                }
                code_lines.push(lines[i]);
                i += 1;
            }
            blocks.push(MdBlock::CodeBlock {
                lang,
                code: code_lines.join("\n"),
            });
            continue;
        }

        // Horizontal rule: ---, ***, ___ (3+ identical chars)
        if is_horizontal_rule(trimmed) {
            seen_non_empty = true;
            blocks.push(MdBlock::Rule);
            i += 1;
            continue;
        }

        // Headings: #, ##, ###
        if let Some((level, text)) = parse_heading(trimmed) {
            let is_first = !seen_non_empty;
            seen_non_empty = true;
            if is_first && level == 1 {
                if let Some(card_title) = skip_leading_h1_matching {
                    let clean_h1 = text.trim();
                    let clean_t = card_title.trim();
                    if !clean_t.is_empty() && clean_h1.eq_ignore_ascii_case(clean_t) {
                        i += 1;
                        continue;
                    }
                }
            }
            blocks.push(MdBlock::Heading {
                level,
                line_idx: i,
                runs: parse_inline(text),
            });
            i += 1;
            continue;
        }

        seen_non_empty = true;

        // Checklist item: - [ ] / - [x] / - [X]
        let left_trimmed = raw.trim_start();
        if let Some(rest) = left_trimmed.strip_prefix("- [ ] ") {
            let (high, clean) = crate::notes::parse_todo_priority(rest);
            blocks.push(MdBlock::Todo {
                checked: false,
                high_priority: high,
                line_idx: i,
                runs: parse_inline(clean),
            });
            i += 1;
            continue;
        }
        if let Some(rest) = left_trimmed
            .strip_prefix("- [x] ")
            .or_else(|| left_trimmed.strip_prefix("- [X] "))
        {
            let (high, clean) = crate::notes::parse_todo_priority(rest);
            blocks.push(MdBlock::Todo {
                checked: true,
                high_priority: high,
                line_idx: i,
                runs: parse_inline(clean),
            });
            i += 1;
            continue;
        }

        // Blockquote: > ...
        if let Some(rest) = left_trimmed.strip_prefix("> ").or_else(|| {
            if left_trimmed == ">" {
                Some("")
            } else {
                None
            }
        }) {
            blocks.push(MdBlock::Quote {
                line_idx: i,
                runs: parse_inline(rest),
            });
            i += 1;
            continue;
        }

        // Unordered bullet: - ... or * ...
        if let Some(rest) = left_trimmed
            .strip_prefix("- ")
            .or_else(|| left_trimmed.strip_prefix("* "))
        {
            blocks.push(MdBlock::Bullet {
                line_idx: i,
                runs: parse_inline(rest),
            });
            i += 1;
            continue;
        }

        // Ordered list: 1. ...
        if let Some((num, rest)) = parse_ordered_item(left_trimmed) {
            blocks.push(MdBlock::Ordered {
                number: num,
                line_idx: i,
                runs: parse_inline(rest),
            });
            i += 1;
            continue;
        }

        // Normal paragraph line: also omit if it duplicates the header title on line 0 and more
        // content follows, so plain-text first-line titles don't repeat directly under the header.
        let is_first_plain = blocks.is_empty() && !lines[..i].iter().any(|l| !l.trim().is_empty());
        if is_first_plain {
            if let Some(card_title) = skip_leading_h1_matching {
                let clean_t = card_title.trim();
                let has_more = lines[i + 1..].iter().any(|l| !l.trim().is_empty());
                if has_more && !clean_t.is_empty() && trimmed.eq_ignore_ascii_case(clean_t) {
                    i += 1;
                    continue;
                }
            }
        }
        blocks.push(MdBlock::Paragraph {
            line_idx: i,
            runs: parse_inline(raw),
        });
        i += 1;
    }

    while matches!(blocks.last(), Some(MdBlock::Spacer)) {
        blocks.pop();
    }

    blocks
}

fn is_horizontal_rule(s: &str) -> bool {
    let compact: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.len() < 3 {
        return false;
    }
    let first = compact.as_bytes()[0];
    matches!(first, b'-' | b'*' | b'_') && compact.bytes().all(|b| b == first)
}

fn parse_heading(trimmed: &str) -> Option<(u8, &str)> {
    if let Some(rest) = trimmed.strip_prefix("### ") {
        Some((3, rest.trim().trim_end_matches('#').trim()))
    } else if let Some(rest) = trimmed.strip_prefix("## ") {
        Some((2, rest.trim().trim_end_matches('#').trim()))
    } else if let Some(rest) = trimmed.strip_prefix("# ") {
        Some((1, rest.trim().trim_end_matches('#').trim()))
    } else {
        None
    }
}

fn parse_ordered_item(s: &str) -> Option<(u32, &str)> {
    let dot_pos = s.find(". ")?;
    if dot_pos == 0 || dot_pos > 4 {
        return None;
    }
    let digits = &s[..dot_pos];
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let num = digits.parse::<u32>().ok()?;
    Some((num, &s[dot_pos + 2..]))
}

/// Parses inline Markdown syntax: `` `code` ``, `[label](url)`, `**bold**`, `~~strike~~`, `*italic*`.
pub fn parse_inline(input: &str) -> Vec<InlineRun> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    let flush_plain = |buf: &mut String, out: &mut Vec<InlineRun>| {
        if !buf.is_empty() {
            out.push(InlineRun::plain(std::mem::take(buf)));
        }
    };

    while i < len {
        // Inline code: `...`
        if bytes[i] == b'`' {
            if let Some(rel_end) = input[i + 1..].find('`') {
                if rel_end > 0 {
                    flush_plain(&mut plain, &mut out);
                    let content = &input[i + 1..i + 1 + rel_end];
                    out.push(InlineRun {
                        text: content.to_string(),
                        bold: false,
                        italic: false,
                        strike: false,
                        code: true,
                        link: None,
                    });
                    i += rel_end + 2;
                    continue;
                }
            }
        }

        // Link: [label](https://... or http://...)
        if bytes[i] == b'[' {
            if let Some((label, url, consumed)) = parse_md_link(&input[i..]) {
                flush_plain(&mut plain, &mut out);
                out.push(InlineRun {
                    text: label.to_string(),
                    bold: false,
                    italic: false,
                    strike: false,
                    code: false,
                    link: Some(url.to_string()),
                });
                i += consumed;
                continue;
            }
        }

        // Bold: **...**
        if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'*' {
            if let Some(rel_end) = input[i + 2..].find("**") {
                if rel_end > 0 {
                    flush_plain(&mut plain, &mut out);
                    let inner = &input[i + 2..i + 2 + rel_end];
                    out.push(InlineRun {
                        text: inner.to_string(),
                        bold: true,
                        italic: false,
                        strike: false,
                        code: false,
                        link: None,
                    });
                    i += rel_end + 4;
                    continue;
                }
            }
        }

        // Strikethrough: ~~...~~
        if i + 1 < len && bytes[i] == b'~' && bytes[i + 1] == b'~' {
            if let Some(rel_end) = input[i + 2..].find("~~") {
                if rel_end > 0 {
                    flush_plain(&mut plain, &mut out);
                    let inner = &input[i + 2..i + 2 + rel_end];
                    out.push(InlineRun {
                        text: inner.to_string(),
                        bold: false,
                        italic: false,
                        strike: true,
                        code: false,
                        link: None,
                    });
                    i += rel_end + 4;
                    continue;
                }
            }
        }

        // Italic: *...* (not starting with whitespace, not double **)
        if bytes[i] == b'*' && (i + 1 >= len || bytes[i + 1] != b'*') {
            if let Some(rel_end) = input[i + 1..].find('*') {
                if rel_end > 0 && !input[i + 1..i + 1 + rel_end].starts_with(' ') {
                    flush_plain(&mut plain, &mut out);
                    let inner = &input[i + 1..i + 1 + rel_end];
                    out.push(InlineRun {
                        text: inner.to_string(),
                        bold: false,
                        italic: true,
                        strike: false,
                        code: false,
                        link: None,
                    });
                    i += rel_end + 2;
                    continue;
                }
            }
        }

        // Advance one UTF-8 char safely.
        let ch = input[i..].chars().next().unwrap_or('\0');
        plain.push(ch);
        i += ch.len_utf8();
    }

    flush_plain(&mut plain, &mut out);
    out
}

fn parse_md_link(s: &str) -> Option<(&str, &str, usize)> {
    if !s.starts_with('[') {
        return None;
    }
    let close_bracket = s.find("](")?;
    let label = &s[1..close_bracket];
    if label.is_empty() || label.contains('[') || label.contains('\n') {
        return None;
    }
    let after = &s[close_bracket + 2..];
    let close_paren = after.find(')')?;
    let url = after[..close_paren].trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    let consumed = close_bracket + 2 + close_paren + 1;
    Some((label, url, consumed))
}

/// Flattens inline runs into a plain string plus UTF-16 ranges for DirectWrite styling.
pub fn flatten_inline_utf16(runs: &[InlineRun]) -> FlattenedInline {
    let mut text = String::new();
    let mut spans = Vec::with_capacity(runs.len());
    let mut pos_u16: u32 = 0;
    for r in runs {
        let len_u16 = r.text.encode_utf16().count() as u32;
        if len_u16 == 0 {
            continue;
        }
        text.push_str(&r.text);
        if r.bold || r.italic || r.strike || r.code || r.link.is_some() {
            spans.push(Utf16Span {
                start_u16: pos_u16,
                len_u16,
                bold: r.bold,
                italic: r.italic,
                strike: r.strike,
                code: r.code,
                link: r.link.clone(),
            });
        }
        pos_u16 = pos_u16.saturating_add(len_u16);
    }
    FlattenedInline { text, spans }
}

/// Converts a UTF-16 code-unit offset in `s` into a safe UTF-8 byte offset.
pub fn utf16_to_utf8_offset(s: &str, u16_pos: usize) -> usize {
    let mut acc = 0usize;
    for (byte_idx, ch) in s.char_indices() {
        if acc >= u16_pos {
            return byte_idx;
        }
        acc += ch.len_utf16();
    }
    s.len()
}

/// Wraps (or unwraps) the selected UTF-16 range `[start_u16, end_u16]` with Markdown markers
/// (e.g. `**` for bold, `*` for italic, `` ` `` for code). Returns `(new_text, new_sel_start, new_sel_end)`.
pub fn wrap_selection_markdown(
    text: &str,
    start_u16: usize,
    end_u16: usize,
    marker: &str,
) -> (String, usize, usize) {
    let (lo_u16, hi_u16) = if start_u16 <= end_u16 {
        (start_u16, end_u16)
    } else {
        (end_u16, start_u16)
    };
    let lo = utf16_to_utf8_offset(text, lo_u16);
    let hi = utf16_to_utf8_offset(text, hi_u16);
    let m_u16 = marker.encode_utf16().count();

    let before = &text[..lo];
    let selected = &text[lo..hi];
    let after = &text[hi..];

    // Toggle off if already surrounded by `marker`.
    if !selected.is_empty() && before.ends_with(marker) && after.starts_with(marker) {
        let new_before = &before[..before.len() - marker.len()];
        let new_after = &after[marker.len()..];
        let mut out = String::with_capacity(text.len().saturating_sub(marker.len() * 2));
        out.push_str(new_before);
        out.push_str(selected);
        out.push_str(new_after);
        let ns = lo_u16.saturating_sub(m_u16);
        let ne = hi_u16.saturating_sub(m_u16);
        return (out, ns, ne);
    }

    let mut out = String::with_capacity(text.len() + marker.len() * 2);
    out.push_str(before);
    out.push_str(marker);
    out.push_str(selected);
    out.push_str(marker);
    out.push_str(after);
    let ns = lo_u16 + m_u16;
    let ne = hi_u16 + m_u16;
    (out, ns, ne)
}

/// Toggles `- [ ] ` checklist prefix on the line containing `cursor_u16`:
/// plain line -> `- [ ] line`, `- [ ] line` -> `- [x] line`, `- [x] line` -> `line`.
/// Works cleanly with CRLF (`\r\n`) used by Win32 `EDIT` controls.
pub fn toggle_todo_on_current_line(text: &str, cursor_u16: usize) -> (String, usize) {
    let byte_pos = utf16_to_utf8_offset(text, cursor_u16);
    let line_start = text[..byte_pos].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let line_end_raw = text[byte_pos..]
        .find('\n')
        .map(|rel| byte_pos + rel)
        .unwrap_or(text.len());
    let line_end = if line_end_raw > line_start && text.as_bytes()[line_end_raw - 1] == b'\r' {
        line_end_raw - 1
    } else {
        line_end_raw
    };

    let line = &text[line_start..line_end];
    let trimmed = line.trim_start();
    let indent_len = line.len() - trimmed.len();
    let indent = &line[..indent_len];

    let (new_line, delta_u16): (String, isize) = if let Some(rest) = trimmed.strip_prefix("- [ ] ") {
        (format!("{indent}- [x] {rest}"), 0)
    } else if let Some(rest) = trimmed
        .strip_prefix("- [x] ")
        .or_else(|| trimmed.strip_prefix("- [X] "))
    {
        (format!("{indent}{rest}"), -6)
    } else if let Some(rest) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
    {
        (format!("{indent}- [ ] {rest}"), 4)
    } else {
        (format!("{indent}- [ ] {trimmed}"), 6)
    };

    let mut out = String::with_capacity(text.len() + 8);
    out.push_str(&text[..line_start]);
    out.push_str(&new_line);
    out.push_str(&text[line_end..]);
    let new_cursor = (cursor_u16 as isize + delta_u16).max(0) as usize;
    (out, new_cursor)
}

/// Cycles Markdown heading prefix on the current line: plain -> `# ` -> `## ` -> plain.
pub fn cycle_heading_on_current_line(text: &str, cursor_u16: usize) -> (String, usize) {
    let byte_pos = utf16_to_utf8_offset(text, cursor_u16);
    let line_start = text[..byte_pos].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let line_end_raw = text[byte_pos..]
        .find('\n')
        .map(|rel| byte_pos + rel)
        .unwrap_or(text.len());
    let line_end = if line_end_raw > line_start && text.as_bytes()[line_end_raw - 1] == b'\r' {
        line_end_raw - 1
    } else {
        line_end_raw
    };
    let line = &text[line_start..line_end];
    let (new_line, delta_u16): (String, isize) = if let Some(rest) = line.strip_prefix("## ") {
        (rest.to_string(), -3)
    } else if let Some(rest) = line.strip_prefix("# ") {
        (format!("## {rest}"), 1)
    } else if let Some(rest) = line.strip_prefix("### ") {
        (rest.to_string(), -4)
    } else {
        (format!("# {line}"), 2)
    };
    let mut out = String::with_capacity(text.len() + 4);
    out.push_str(&text[..line_start]);
    out.push_str(&new_line);
    out.push_str(&text[line_end..]);
    let new_cursor = (cursor_u16 as isize + delta_u16).max(0) as usize;
    (out, new_cursor)
}

/// Computes Markdown Enter continuation for checklists (`- [ ] `), unordered lists (`- `, `* `),
/// and ordered lists (`1. ` -> `2. `). Pressing Enter on an empty list marker clears the prefix.
pub fn markdown_enter_op(
    utf16: &[u16],
    sel_start: usize,
    sel_end: usize,
) -> Option<crate::widgets::ChecklistEnterOp> {
    if let Some(op) = crate::widgets::DesktopWidgetConfig::checklist_enter_op(utf16, sel_start, sel_end) {
        return Some(op);
    }
    if sel_start != sel_end || sel_start > utf16.len() {
        return None;
    }
    // Find current line bounds in UTF-16 units.
    let mut line_start = sel_start;
    while line_start > 0 && utf16[line_start - 1] != b'\n' as u16 {
        line_start -= 1;
    }
    let mut line_end = sel_start;
    while line_end < utf16.len() && utf16[line_end] != b'\n' as u16 && utf16[line_end] != b'\r' as u16 {
        line_end += 1;
    }
    if sel_start < line_end {
        return None;
    }
    let line = String::from_utf16_lossy(&utf16[line_start..line_end]);
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];

    // Unordered list: "- " or "* " (skip checklist markers already handled above)
    for marker in ["- ", "* "] {
        if let Some(rest) = trimmed.strip_prefix(marker) {
            if rest.trim().is_empty() {
                return Some(crate::widgets::ChecklistEnterOp::ClearEmptyPrefix {
                    line_start,
                    line_end,
                });
            }
            return Some(crate::widgets::ChecklistEnterOp::InsertContinuation(format!(
                "\r\n{indent}{marker}"
            )));
        }
    }

    // Ordered list: "1. ", "2. ", ...
    if let Some((num, rest)) = parse_ordered_item(trimmed) {
        if rest.trim().is_empty() {
            return Some(crate::widgets::ChecklistEnterOp::ClearEmptyPrefix {
                line_start,
                line_end,
            });
        }
        let next = num.saturating_add(1);
        return Some(crate::widgets::ChecklistEnterOp::InsertContinuation(format!(
            "\r\n{indent}{next}. "
        )));
    }

    None
}

/// Toggles unordered bullet (`- `) on the line containing `cursor_u16`.
pub fn toggle_bullet_on_current_line(text: &str, cursor_u16: usize) -> (String, usize) {
    let byte_pos = utf16_to_utf8_offset(text, cursor_u16);
    let line_start = text[..byte_pos].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let line_end_raw = text[byte_pos..]
        .find('\n')
        .map(|rel| byte_pos + rel)
        .unwrap_or(text.len());
    let line_end = if line_end_raw > line_start && text.as_bytes()[line_end_raw - 1] == b'\r' {
        line_end_raw - 1
    } else {
        line_end_raw
    };
    let line = &text[line_start..line_end];
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];

    let (new_line, delta_u16): (String, isize) = if let Some(rest) = trimmed
        .strip_prefix("- [ ] ")
        .or_else(|| trimmed.strip_prefix("- [x] "))
        .or_else(|| trimmed.strip_prefix("- [X] "))
    {
        (format!("{indent}- {rest}"), -4)
    } else if let Some(rest) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
    {
        (format!("{indent}{rest}"), -2)
    } else {
        (format!("{indent}- {trimmed}"), 2)
    };
    let mut out = String::with_capacity(text.len() + 4);
    out.push_str(&text[..line_start]);
    out.push_str(&new_line);
    out.push_str(&text[line_end..]);
    let new_cursor = (cursor_u16 as isize + delta_u16).max(0) as usize;
    (out, new_cursor)
}

/// Inserts or wraps a Markdown link `[label](https://)` and selects `https://` for quick paste.
pub fn insert_link_markdown(
    text: &str,
    start_u16: usize,
    end_u16: usize,
) -> (String, usize, usize) {
    let (lo_u16, hi_u16) = if start_u16 <= end_u16 {
        (start_u16, end_u16)
    } else {
        (end_u16, start_u16)
    };
    let lo = utf16_to_utf8_offset(text, lo_u16);
    let hi = utf16_to_utf8_offset(text, hi_u16);
    let selected = &text[lo..hi];
    let label = if selected.is_empty() { "链接" } else { selected };
    let url = "https://";
    let inserted = format!("[{label}]({url})");
    let label_u16 = label.encode_utf16().count();
    let url_start = lo_u16 + 1 + label_u16 + 2;
    let url_end = url_start + url.encode_utf16().count();

    let mut out = String::with_capacity(text.len() + inserted.len());
    out.push_str(&text[..lo]);
    out.push_str(&inserted);
    out.push_str(&text[hi..]);
    (out, url_start, url_end)
}

/// Indents or outdents the current line by 2 spaces (`Tab` / `Shift+Tab`), CRLF-safe.
pub fn indent_current_line(text: &str, cursor_u16: usize, outdent: bool) -> (String, usize) {
    let byte_pos = utf16_to_utf8_offset(text, cursor_u16);
    let line_start = text[..byte_pos].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let line_end_raw = text[byte_pos..]
        .find('\n')
        .map(|rel| byte_pos + rel)
        .unwrap_or(text.len());
    let line_end = if line_end_raw > line_start && text.as_bytes()[line_end_raw - 1] == b'\r' {
        line_end_raw - 1
    } else {
        line_end_raw
    };
    let line = &text[line_start..line_end];

    let (new_line, delta_u16): (String, isize) = if outdent {
        if let Some(rest) = line.strip_prefix("  ") {
            (rest.to_string(), -2)
        } else if let Some(rest) = line.strip_prefix('\t').or_else(|| line.strip_prefix(' ')) {
            (rest.to_string(), -1)
        } else {
            return (text.to_string(), cursor_u16);
        }
    } else {
        (format!("  {line}"), 2)
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push_str(&text[..line_start]);
    out.push_str(&new_line);
    out.push_str(&text[line_end..]);
    let new_cursor = (cursor_u16 as isize + delta_u16).max(0) as usize;
    (out, new_cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_todos_lists_quotes_code_and_rules() {
        let md = "# 今日计划\n\n- [ ] ! 交付 v0.5.31\n- [x] 优化文件搜索\n- 普通清单\n1. 第一步\n> 记住保持轻量化\n---\n```rust\nlet x = 1;\n```\n普通正文";
        let blocks = parse_markdown(md, None);
        assert!(matches!(blocks[0], MdBlock::Heading { level: 1, line_idx: 0, .. }));
        assert!(matches!(blocks[1], MdBlock::Spacer));
        assert!(matches!(
            blocks[2],
            MdBlock::Todo {
                checked: false,
                high_priority: true,
                line_idx: 2,
                ..
            }
        ));
        assert!(matches!(
            blocks[3],
            MdBlock::Todo {
                checked: true,
                high_priority: false,
                line_idx: 3,
                ..
            }
        ));
        assert!(matches!(blocks[4], MdBlock::Bullet { line_idx: 4, .. }));
        assert!(matches!(blocks[5], MdBlock::Ordered { number: 1, line_idx: 5, .. }));
        assert!(matches!(blocks[6], MdBlock::Quote { line_idx: 6, .. }));
        assert!(matches!(blocks[7], MdBlock::Rule));
        assert!(matches!(blocks[8], MdBlock::CodeBlock { .. }));
        assert!(matches!(blocks[9], MdBlock::Paragraph { line_idx: 11, .. }));
    }

    #[test]
    fn skipping_matching_h1_preserves_checkbox_line_indices() {
        let md = "# 研发待办\n- [ ] 第一项\n- [x] 第二项";
        assert_eq!(extract_h1_title(md).as_deref(), Some("研发待办"));
        let blocks = parse_markdown(md, Some("研发待办"));
        assert_eq!(blocks.len(), 2);
        assert!(matches!(blocks[0], MdBlock::Todo { checked: false, line_idx: 1, .. }));
        assert!(matches!(blocks[1], MdBlock::Todo { checked: true, line_idx: 2, .. }));

        // Plain first-line title also deduplicates when followed by more content, but not on 1-line notes.
        let plain_multi = "测试\n## 你好\n- [ ] 项";
        let blocks2 = parse_markdown(plain_multi, Some("测试"));
        assert_eq!(blocks2.len(), 2);
        assert!(matches!(blocks2[0], MdBlock::Heading { level: 2, line_idx: 1, .. }));
        assert!(matches!(blocks2[1], MdBlock::Todo { line_idx: 2, .. }));
        let plain_single = parse_markdown("测试", Some("测试"));
        assert_eq!(plain_single.len(), 1);
    }

    #[test]
    fn parses_inline_styles_and_utf16_offsets_with_cjk_and_emoji() {
        let runs = parse_inline("完成 **重点** 与 ~~旧项~~ `cargo test` [文档](https://example.com)");
        let flat = flatten_inline_utf16(&runs);
        assert_eq!(flat.text, "完成 重点 与 旧项 cargo test 文档");
        assert_eq!(flat.spans.len(), 4);
        assert!(flat.spans[0].bold);
        assert!(flat.spans[1].strike);
        assert!(flat.spans[2].code);
        assert_eq!(flat.spans[3].link.as_deref(), Some("https://example.com"));
    }

    #[test]
    fn wrap_and_toggle_todo_helpers_handle_crlf_and_cjk() {
        let (wrapped, s, e) = wrap_selection_markdown("你好世界", 2, 4, "**");
        assert_eq!(wrapped, "你好**世界**");
        assert_eq!((s, e), (4, 6));
        let (unwrapped, s2, e2) = wrap_selection_markdown(&wrapped, s, e, "**");
        assert_eq!(unwrapped, "你好世界");
        assert_eq!((s2, e2), (2, 4));

        let (t1, c1) = toggle_todo_on_current_line("第一行\r\n写周报", 7);
        assert_eq!(t1, "第一行\r\n- [ ] 写周报");
        let (t2, _) = toggle_todo_on_current_line(&t1, c1);
        assert_eq!(t2, "第一行\r\n- [x] 写周报");
        let (t3, _) = toggle_todo_on_current_line(&t2, c1);
        assert_eq!(t3, "第一行\r\n写周报");
    }

    #[test]
    fn markdown_enter_continues_bullets_and_ordered_lists_and_clears_empty() {
        let u16_bullet: Vec<u16> = "- 第一条".encode_utf16().collect();
        assert_eq!(
            markdown_enter_op(&u16_bullet, u16_bullet.len(), u16_bullet.len()),
            Some(crate::widgets::ChecklistEnterOp::InsertContinuation(
                "\r\n- ".to_string()
            ))
        );
        let u16_empty: Vec<u16> = "- ".encode_utf16().collect();
        assert_eq!(
            markdown_enter_op(&u16_empty, u16_empty.len(), u16_empty.len()),
            Some(crate::widgets::ChecklistEnterOp::ClearEmptyPrefix {
                line_start: 0,
                line_end: 2,
            })
        );
        let u16_ord: Vec<u16> = "2. 第二步".encode_utf16().collect();
        assert_eq!(
            markdown_enter_op(&u16_ord, u16_ord.len(), u16_ord.len()),
            Some(crate::widgets::ChecklistEnterOp::InsertContinuation(
                "\r\n3. ".to_string()
            ))
        );

        let (h1, c1) = cycle_heading_on_current_line("标题", 2);
        assert_eq!(h1, "# 标题");
        let (h2, c2) = cycle_heading_on_current_line(&h1, c1);
        assert_eq!(h2, "## 标题");
        let (h3, _) = cycle_heading_on_current_line(&h2, c2);
        assert_eq!(h3, "标题");
    }

    #[test]
    fn bullet_link_and_indent_helpers_work_cleanly() {
        let (b1, c1) = toggle_bullet_on_current_line("清单项", 1);
        assert_eq!(b1, "- 清单项");
        let (b2, _) = toggle_bullet_on_current_line(&b1, c1);
        assert_eq!(b2, "清单项");

        let (l1, s, e) = insert_link_markdown("点击这里查看", 2, 4);
        assert_eq!(l1, "点击[这里](https://)查看");
        assert_eq!((s, e), (7, 15));

        let (ind, ci) = indent_current_line("a\r\n- 项", 5, false);
        assert_eq!(ind, "a\r\n  - 项");
        let (outd, _) = indent_current_line(&ind, ci, true);
        assert_eq!(outd, "a\r\n- 项");
    }
}
