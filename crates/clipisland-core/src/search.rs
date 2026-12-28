/// CJK bigram + ASCII word tokenizer for SQLite FTS5.
///
/// Why bigram instead of FTS5's built-in `trigram`?
/// - `trigram` requires at least 3 characters, so searching common 2-char Chinese terms
///   like "发票" or "密码" returns zero hits.
/// - Pre-tokenizing CJK runs into overlapping 2-char bigrams (plus single chars for 1-char
///   queries) while preserving ASCII alphanumeric tokens lets SQLite FTS5 `unicode61`
///   answer both 2-char Chinese and English prefix searches in single-digit milliseconds
///   with zero external ICU DLL dependencies.
pub fn tokenize_for_index(input: &str) -> String {
    let mut tokens = Vec::new();
    let mut ascii_buf = String::new();
    let mut cjk_run: Vec<char> = Vec::new();

    let flush_ascii = |buf: &mut String, out: &mut Vec<String>| {
        if !buf.is_empty() {
            out.push(buf.to_lowercase());
            buf.clear();
        }
    };

    let flush_cjk = |run: &mut Vec<char>, out: &mut Vec<String>| {
        if run.is_empty() {
            return;
        }
        if run.len() == 1 {
            out.push(run[0].to_string());
        } else {
            for win in run.windows(2) {
                let mut s = String::with_capacity(6);
                s.push(win[0]);
                s.push(win[1]);
                out.push(s);
            }
            // Also keep single chars for short runs (<= 16) so 1-char lookup works reliably.
            if run.len() <= 16 {
                for ch in run.iter() {
                    out.push(ch.to_string());
                }
            }
        }
        run.clear();
    };

    for ch in input.chars() {
        if is_cjk(ch) {
            flush_ascii(&mut ascii_buf, &mut tokens);
            cjk_run.push(ch);
        } else if ch.is_ascii_alphanumeric() || ch == '_' {
            flush_cjk(&mut cjk_run, &mut tokens);
            ascii_buf.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut tokens);
            flush_cjk(&mut cjk_run, &mut tokens);
        }
    }
    flush_ascii(&mut ascii_buf, &mut tokens);
    flush_cjk(&mut cjk_run, &mut tokens);

    tokens.join(" ")
}

/// Converts a raw user search query into a safe FTS5 MATCH expression.
/// Returns `None` if the query contains no searchable characters.
pub fn build_fts_query(raw_query: &str) -> Option<String> {
    let mut parts = Vec::new();
    let mut ascii_buf = String::new();
    let mut cjk_run: Vec<char> = Vec::new();

    let flush_ascii = |buf: &mut String, out: &mut Vec<String>| {
        if !buf.is_empty() {
            let clean = buf.to_lowercase().replace('"', "");
            if !clean.is_empty() {
                out.push(format!("\"{clean}\"*"));
            }
            buf.clear();
        }
    };

    let flush_cjk = |run: &mut Vec<char>, out: &mut Vec<String>| {
        if run.is_empty() {
            return;
        }
        if run.len() == 1 {
            out.push(format!("\"{}\"", run[0]));
        } else {
            for win in run.windows(2) {
                let mut s = String::with_capacity(6);
                s.push(win[0]);
                s.push(win[1]);
                out.push(format!("\"{s}\""));
            }
        }
        run.clear();
    };

    for ch in raw_query.chars() {
        if is_cjk(ch) {
            flush_ascii(&mut ascii_buf, &mut parts);
            cjk_run.push(ch);
        } else if ch.is_ascii_alphanumeric() || ch == '_' {
            flush_cjk(&mut cjk_run, &mut parts);
            ascii_buf.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut parts);
            flush_cjk(&mut cjk_run, &mut parts);
        }
    }
    flush_ascii(&mut ascii_buf, &mut parts);
    flush_cjk(&mut cjk_run, &mut parts);

    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" AND "))
    }
}

#[inline]
fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2A6DF
            | 0x3040..=0x30FF
            | 0xAC00..=0xD7AF
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_two_char_query_matches_index() {
        let idx = tokenize_for_index("电子发票开票信息 Fluent2");
        assert!(idx.contains("发票"));
        assert!(idx.contains("fluent2"));
        assert_eq!(build_fts_query("发票").as_deref(), Some("\"发票\""));
        assert_eq!(
            build_fts_query("发票 flu").as_deref(),
            Some("\"发票\" AND \"flu\"*")
        );
    }
}
