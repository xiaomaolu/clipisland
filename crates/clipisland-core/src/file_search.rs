//! Compact, high-performance in-memory NTFS file index and Named Pipe protocol.
//!
//! Designed for minimal resident memory (~50 bytes/file) and millisecond full-disk queries:
//! - Filenames live in contiguous byte arenas (`arena` + `arena_lower`) — zero per-file `String`
//!   allocations.
//! - Each file record stores only `(frn, parent_frn, arena offsets, flags)` — full paths are
//!   reconstructed on demand solely for the top matching hits (with cycle protection).
//! - Supports multi-term AND queries, `.ext` / `ext:` extension filters, path segment filters,
//!   and configurable system/dev noise directory filtering.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Instant;

/// Named pipe endpoint served by `clipisland.exe --search-service`.
pub const SEARCH_PIPE_NAME: &str = r"\\.\pipe\ClipIslandSearch";
/// Windows service name registered on user opt-in.
pub const SEARCH_SERVICE_NAME: &str = "ClipIslandSearch";
/// Display name shown in Windows Services (`services.msc`).
pub const SEARCH_SERVICE_DISPLAY_NAME: &str = "布吉岛极速文件搜索服务 (ClipIsland Search)";

const FLAG_DIR: u8 = 1 << 0;
const FLAG_DELETED: u8 = 1 << 1;
const FLAG_NOISE_NAME: u8 = 1 << 2;

/// User-facing configuration persisted in `AppConfig::file_search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileSearchConfig {
    /// Opt-in flag; when `false`, no search service is required and zero resources are used.
    pub enabled: bool,
    /// Hide system/developer noise (`$Recycle.Bin`, `WinSxS`, `node_modules`, `.git`, `~$*`).
    #[serde(default = "default_true")]
    pub filter_noise: bool,
    /// Maximum number of results returned per query (clamped to 10..=200).
    #[serde(default = "default_max_results")]
    pub max_results: usize,
}

fn default_true() -> bool {
    true
}

fn default_max_results() -> usize {
    50
}

impl Default for FileSearchConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            filter_noise: true,
            max_results: default_max_results(),
        }
    }
}

impl FileSearchConfig {
    pub fn normalize(&mut self) {
        self.max_results = self.max_results.clamp(10, 200);
    }
}

/// A single matched file or folder returned to the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSearchHit {
    pub path: String,
    pub name: String,
    pub parent_dir: String,
    pub is_dir: bool,
    pub drive: char,
}

/// Live health & index statistics reported by the background service.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSearchStatus {
    pub running: bool,
    pub indexing: bool,
    pub indexed_files: usize,
    pub volumes: Vec<char>,
    pub approx_mem_kb: usize,
    pub error: Option<String>,
}

/// JSON-line IPC request sent from the UI process to `ClipIslandSearch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum FileSearchRequest {
    Query {
        query: String,
        limit: usize,
        filter_noise: bool,
    },
    Status,
    Rebuild,
}

/// JSON-line IPC response returned by `ClipIslandSearch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum FileSearchResponse {
    Hits {
        hits: Vec<FileSearchHit>,
        elapsed_ms: u32,
        indexed_total: usize,
    },
    Status(FileSearchStatus),
    Ack {
        ok: bool,
        message: String,
    },
}

/// Compact fixed-size record stored per NTFS file/directory (24 bytes).
#[derive(Debug, Clone, Copy)]
struct FileEntry {
    parent_frn: u64,
    name_off: u32,
    lower_off: u32,
    name_len: u16,
    lower_len: u16,
    flags: u8,
}

/// Per-volume NTFS file table snapshot kept in sync via USN Journal.
#[derive(Debug, Default)]
pub struct VolumeIndex {
    pub drive: char,
    pub root_frn: u64,
    pub journal_id: u64,
    pub next_usn: i64,
    entries: Vec<FileEntry>,
    arena: Vec<u8>,
    arena_lower: Vec<u8>,
    frn_to_idx: HashMap<u64, u32>,
    live_count: usize,
}

impl VolumeIndex {
    pub fn new(drive: char, root_frn: u64) -> Self {
        Self {
            drive: drive.to_ascii_uppercase(),
            root_frn,
            journal_id: 0,
            next_usn: 0,
            entries: Vec::new(),
            arena: Vec::new(),
            arena_lower: Vec::new(),
            frn_to_idx: HashMap::new(),
            live_count: 0,
        }
    }

    pub fn with_capacity(drive: char, root_frn: u64, est_entries: usize) -> Self {
        Self {
            drive: drive.to_ascii_uppercase(),
            root_frn,
            journal_id: 0,
            next_usn: 0,
            entries: Vec::with_capacity(est_entries),
            arena: Vec::with_capacity(est_entries.saturating_mul(22)),
            arena_lower: Vec::with_capacity(est_entries.saturating_mul(22)),
            frn_to_idx: HashMap::with_capacity(est_entries),
            live_count: 0,
        }
    }

    pub fn live_count(&self) -> usize {
        self.live_count
    }

    pub fn approx_mem_bytes(&self) -> usize {
        self.entries.capacity() * std::mem::size_of::<FileEntry>()
            + self.arena.capacity()
            + self.arena_lower.capacity()
            + self.frn_to_idx.capacity() * 16
    }

    /// Inserts or updates a file record by NTFS File Reference Number (`frn`).
    pub fn upsert(&mut self, frn: u64, parent_frn: u64, name: &str, is_dir: bool) {
        if name.is_empty() || name.len() > u16::MAX as usize {
            return;
        }
        let lower = name.to_lowercase();
        if lower.len() > u16::MAX as usize {
            return;
        }
        let name_off = match u32::try_from(self.arena.len()) {
            Ok(v) => v,
            Err(_) => return,
        };
        let lower_off = match u32::try_from(self.arena_lower.len()) {
            Ok(v) => v,
            Err(_) => return,
        };
        self.arena.extend_from_slice(name.as_bytes());
        self.arena_lower.extend_from_slice(lower.as_bytes());

        let mut flags = 0u8;
        if is_dir {
            flags |= FLAG_DIR;
        }
        if is_noise_filename(&lower, is_dir) {
            flags |= FLAG_NOISE_NAME;
        }

        let entry = FileEntry {
            parent_frn,
            name_off,
            lower_off,
            name_len: name.len() as u16,
            lower_len: lower.len() as u16,
            flags,
        };

        if let Some(&idx) = self.frn_to_idx.get(&frn) {
            let slot = &mut self.entries[idx as usize];
            if (slot.flags & FLAG_DELETED) != 0 {
                self.live_count += 1;
            }
            *slot = entry;
        } else if let Ok(idx) = u32::try_from(self.entries.len()) {
            self.entries.push(entry);
            self.frn_to_idx.insert(frn, idx);
            self.live_count += 1;
        }
    }

    /// Marks `frn` as deleted (tombstone) in O(1) time.
    pub fn remove(&mut self, frn: u64) {
        if let Some(&idx) = self.frn_to_idx.get(&frn) {
            let slot = &mut self.entries[idx as usize];
            if (slot.flags & FLAG_DELETED) == 0 {
                slot.flags |= FLAG_DELETED;
                self.live_count = self.live_count.saturating_sub(1);
            }
        }
    }

    #[inline]
    fn entry_name(&self, e: &FileEntry) -> &str {
        let start = e.name_off as usize;
        let end = start + e.name_len as usize;
        std::str::from_utf8(&self.arena[start..end]).unwrap_or("")
    }

    #[inline]
    fn entry_lower(&self, e: &FileEntry) -> &str {
        let start = e.lower_off as usize;
        let end = start + e.lower_len as usize;
        std::str::from_utf8(&self.arena_lower[start..end]).unwrap_or("")
    }

    /// Reconstructs `(full_path, parent_dir, has_noise_ancestor)` by walking `parent_frn` up to
    /// the volume root. Guards against cycles with a fixed depth cap (64).
    fn reconstruct_path(&self, e: &FileEntry) -> Option<(String, String, bool)> {
        let mut parts: Vec<&str> = Vec::with_capacity(8);
        let mut noise_ancestor = (e.flags & FLAG_NOISE_NAME) != 0;
        let name = self.entry_name(e);
        if name.is_empty() {
            return None;
        }
        parts.push(name);

        let mut cur_parent = e.parent_frn;
        let mut depth = 0usize;
        while cur_parent != 0 && cur_parent != self.root_frn && depth < 64 {
            depth += 1;
            let Some(&pidx) = self.frn_to_idx.get(&cur_parent) else {
                // Orphaned entry whose parent is no longer in the index (deleted folder).
                return None;
            };
            let pe = &self.entries[pidx as usize];
            if (pe.flags & FLAG_DELETED) != 0 {
                return None;
            }
            if (pe.flags & FLAG_NOISE_NAME) != 0 {
                noise_ancestor = true;
            }
            let pname = self.entry_name(pe);
            if !pname.is_empty() {
                parts.push(pname);
            }
            if pe.parent_frn == cur_parent {
                break;
            }
            cur_parent = pe.parent_frn;
        }

        // Build `C:\dir1\dir2\name` and `C:\dir1\dir2`
        let mut full = String::with_capacity(3 + parts.iter().map(|p| p.len() + 1).sum::<usize>());
        full.push(self.drive);
        full.push_str(":\\");
        let parent_len;
        if parts.len() == 1 {
            parent_len = full.len();
            full.push_str(parts[0]);
        } else {
            for (i, seg) in parts.iter().rev().enumerate() {
                if i > 0 {
                    full.push('\\');
                }
                full.push_str(seg);
            }
            parent_len = full.len() - parts[0].len() - 1;
        }
        let parent_dir = if parent_len <= 3 {
            format!("{}:\\", self.drive)
        } else {
            full[..parent_len].to_string()
        };
        Some((full, parent_dir, noise_ancestor))
    }
}

/// Multi-volume compact file index shared across reader queries and USN writer threads.
#[derive(Debug, Default)]
pub struct CompactFileIndex {
    volumes: Vec<VolumeIndex>,
    pub indexing: bool,
}

#[derive(Debug)]
struct ParsedQuery {
    name_terms: Vec<String>,
    ext_filters: Vec<String>,
    path_terms: Vec<String>,
    drive_filter: Option<char>,
}

impl ParsedQuery {
    fn parse(raw: &str) -> Self {
        let mut name_terms = Vec::new();
        let mut ext_filters = Vec::new();
        let mut path_terms = Vec::new();
        let mut drive_filter = None;

        for tok in raw.split_whitespace() {
            let low = tok.to_lowercase();
            if low.is_empty() {
                continue;
            }
            if let Some(rest) = low.strip_prefix("ext:") {
                let ext = rest.trim_start_matches('.');
                if !ext.is_empty() {
                    ext_filters.push(format!(".{ext}"));
                }
                continue;
            }
            if low.len() == 2 && low.ends_with(':') && low.as_bytes()[0].is_ascii_alphabetic() {
                drive_filter = Some((low.as_bytes()[0] as char).to_ascii_uppercase());
                continue;
            }
            if low.starts_with('.') && low.len() >= 2 && !low.contains(['\\', '/']) {
                ext_filters.push(low);
                continue;
            }
            if low.contains(['\\', '/']) {
                path_terms.push(low.replace('/', "\\"));
                continue;
            }
            name_terms.push(low);
        }

        Self {
            name_terms,
            ext_filters,
            path_terms,
            drive_filter,
        }
    }

    fn is_empty(&self) -> bool {
        self.name_terms.is_empty()
            && self.ext_filters.is_empty()
            && self.path_terms.is_empty()
            && self.drive_filter.is_none()
    }
}

impl CompactFileIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn replace_volume(&mut self, vol: VolumeIndex) {
        if let Some(existing) = self.volumes.iter_mut().find(|v| v.drive == vol.drive) {
            *existing = vol;
        } else {
            self.volumes.push(vol);
            self.volumes.sort_by_key(|v| v.drive);
        }
    }

    pub fn apply_usn_upsert(
        &mut self,
        drive: char,
        frn: u64,
        parent_frn: u64,
        name: &str,
        is_dir: bool,
    ) {
        let d = drive.to_ascii_uppercase();
        if let Some(v) = self.volumes.iter_mut().find(|v| v.drive == d) {
            v.upsert(frn, parent_frn, name, is_dir);
        }
    }

    pub fn apply_usn_delete(&mut self, drive: char, frn: u64) {
        let d = drive.to_ascii_uppercase();
        if let Some(v) = self.volumes.iter_mut().find(|v| v.drive == d) {
            v.remove(frn);
        }
    }

    pub fn total_files(&self) -> usize {
        self.volumes.iter().map(VolumeIndex::live_count).sum()
    }

    pub fn status(&self) -> FileSearchStatus {
        let approx_bytes: usize = self.volumes.iter().map(VolumeIndex::approx_mem_bytes).sum();
        FileSearchStatus {
            running: true,
            indexing: self.indexing,
            indexed_files: self.total_files(),
            volumes: self.volumes.iter().map(|v| v.drive).collect(),
            approx_mem_kb: approx_bytes / 1024,
            error: None,
        }
    }

    /// Searches all indexed volumes and returns up to `limit` best-ranked hits along with
    /// elapsed milliseconds.
    pub fn search(
        &self,
        raw_query: &str,
        limit: usize,
        filter_noise: bool,
    ) -> (Vec<FileSearchHit>, u32) {
        let start = Instant::now();
        let parsed = ParsedQuery::parse(raw_query);
        let cap = limit.clamp(1, 200);
        if parsed.is_empty() {
            return (Vec::new(), 0);
        }

        // Collect a bounded pool of top-scoring `(score, vol_idx, entry_idx)` candidates before
        // reconstructing full paths so we never allocate Strings for non-matching entries.
        let pool_cap = (cap * 6).min(600);
        let mut candidates: Vec<(i32, usize, usize)> = Vec::with_capacity(pool_cap.min(256));
        let mut min_score_in_pool = i32::MIN;

        for (vi, vol) in self.volumes.iter().enumerate() {
            if let Some(df) = parsed.drive_filter {
                if vol.drive != df {
                    continue;
                }
            }
            for (ei, e) in vol.entries.iter().enumerate() {
                if (e.flags & FLAG_DELETED) != 0 {
                    continue;
                }
                if filter_noise && (e.flags & FLAG_NOISE_NAME) != 0 {
                    continue;
                }
                let lower = vol.entry_lower(e);
                if lower.is_empty() {
                    continue;
                }

                // Extension filter (fast suffix check)
                if !parsed.ext_filters.is_empty()
                    && !parsed.ext_filters.iter().any(|ext| lower.ends_with(ext))
                {
                    continue;
                }

                // Multi-term filename AND check + score
                let mut score: i32 = 0;
                let mut matched = true;
                for term in &parsed.name_terms {
                    if let Some(pos) = find_substring(lower.as_bytes(), term.as_bytes()) {
                        if lower.len() == term.len() {
                            score += 1000;
                        } else if pos == 0 {
                            score += 420;
                        } else if is_word_boundary(lower.as_bytes(), pos) {
                            score += 200;
                        } else {
                            score += 80;
                        }
                    } else if is_ascii_letters(term) && matches_initials(lower, term) {
                        score += 110;
                    } else {
                        matched = false;
                        break;
                    }
                }
                if !matched {
                    continue;
                }

                // Prefer shorter, cleaner names and files when extension is specified
                let len_bonus = 64i32.saturating_sub(lower.len() as i32).max(0);
                score += len_bonus;
                if (e.flags & FLAG_DIR) != 0 {
                    if parsed.ext_filters.is_empty() {
                        score += 15;
                    } else {
                        score -= 50;
                    }
                }

                if candidates.len() < pool_cap {
                    candidates.push((score, vi, ei));
                    if candidates.len() == pool_cap {
                        min_score_in_pool = candidates.iter().map(|c| c.0).min().unwrap_or(i32::MIN);
                    }
                } else if score > min_score_in_pool {
                    if let Some(worst_pos) =
                        candidates.iter().position(|c| c.0 == min_score_in_pool)
                    {
                        candidates[worst_pos] = (score, vi, ei);
                        min_score_in_pool =
                            candidates.iter().map(|c| c.0).min().unwrap_or(i32::MIN);
                    }
                }
            }
        }

        candidates.sort_by(|a, b| b.0.cmp(&a.0));

        let mut hits = Vec::with_capacity(cap);
        for (_, vi, ei) in candidates {
            if hits.len() >= cap {
                break;
            }
            let vol = &self.volumes[vi];
            let e = &vol.entries[ei];
            let Some((full_path, parent_dir, noise_ancestor)) = vol.reconstruct_path(e) else {
                continue;
            };
            if filter_noise && noise_ancestor {
                continue;
            }
            if !parsed.path_terms.is_empty() {
                let full_low = full_path.to_lowercase();
                if !parsed.path_terms.iter().all(|pt| full_low.contains(pt)) {
                    continue;
                }
            }
            hits.push(FileSearchHit {
                name: vol.entry_name(e).to_string(),
                path: full_path,
                parent_dir,
                is_dir: (e.flags & FLAG_DIR) != 0,
                drive: vol.drive,
            });
        }

        let elapsed_ms = start.elapsed().as_millis().min(u32::MAX as u128) as u32;
        (hits, elapsed_ms)
    }
}

/// Fast byte-slice substring search (avoids UTF-8 char boundary overhead on hot loop).
#[inline]
fn find_substring(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    if needle.len() > haystack.len() {
        return None;
    }
    let first = needle[0];
    let last_start = haystack.len() - needle.len();
    let mut i = 0;
    while i <= last_start {
        if haystack[i] == first && &haystack[i..i + needle.len()] == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[inline]
fn is_word_boundary(bytes: &[u8], pos: usize) -> bool {
    if pos == 0 {
        return true;
    }
    matches!(bytes[pos - 1], b' ' | b'_' | b'-' | b'.' | b'(' | b'[')
}

#[inline]
fn is_ascii_letters(s: &str) -> bool {
    s.len() >= 2 && s.len() <= 12 && s.bytes().all(|b| b.is_ascii_alphabetic())
}

/// Matches word-initial letters for multi-word ASCII filenames (e.g. `csd` -> `clip_search_design.md`)
/// AND Chinese pinyin initials for CJK filenames (e.g. `ht` / `xmht` -> `项目合同_2026.pdf`).
fn matches_initials(lower_name: &str, query: &str) -> bool {
    let q = query.as_bytes();
    if q.is_empty() {
        return false;
    }

    // Fast path for pure-ASCII names: zero UTF-8 decoding overhead.
    if lower_name.is_ascii() {
        return matches_ascii_word_initials(lower_name.as_bytes(), q);
    }

    // Mixed / Chinese filename: collect up to 64 initial letters (CJK pinyin initials + ASCII
    // word-start letters) on the stack — zero heap allocation in the hot search loop.
    let mut initials = [0u8; 64];
    let mut len = 0usize;
    let mut at_boundary = true;
    for ch in lower_name.chars() {
        if len >= initials.len() {
            break;
        }
        if ch.is_ascii() {
            let b = ch as u8;
            if matches!(b, b' ' | b'_' | b'-' | b'.' | b'(' | b'[' | b'/') {
                at_boundary = true;
            } else {
                if at_boundary && b.is_ascii_alphabetic() {
                    initials[len] = b;
                    len += 1;
                }
                at_boundary = false;
            }
        } else {
            if let Some(py) = crate::pinyin_initials::cjk_pinyin_initial(ch) {
                initials[len] = py;
                len += 1;
            }
            at_boundary = true;
        }
    }
    if len < q.len() {
        return false;
    }
    // Prefer contiguous substring of initials (e.g. `ht` in `xmht`, `bg` in `jdbg`).
    if find_substring(&initials[..len], q).is_some() {
        return true;
    }
    // Fallback: ordered subsequence for multi-word jumps when query length >= 3.
    if q.len() >= 3 {
        let mut qi = 0usize;
        for &b in &initials[..len] {
            if b == q[qi] {
                qi += 1;
                if qi == q.len() {
                    return true;
                }
            }
        }
    }
    false
}

#[inline]
fn matches_ascii_word_initials(bytes: &[u8], q: &[u8]) -> bool {
    let mut qi = 0usize;
    let mut at_boundary = true;
    for &b in bytes {
        if matches!(b, b' ' | b'_' | b'-' | b'.' | b'(' | b'[') {
            at_boundary = true;
            continue;
        }
        if at_boundary && b == q[qi] {
            qi += 1;
            if qi == q.len() {
                return true;
            }
        }
        at_boundary = false;
    }
    false
}

/// Computes merged UTF-16 `(start, length)` highlight ranges in `name` for the active search query.
/// Designed for DirectWrite `IDWriteTextLayout::SetDrawingEffect` on the visible top-N rows.
pub fn highlight_match_ranges_utf16(name: &str, query: &str) -> Vec<(u32, u32)> {
    let parsed = ParsedQuery::parse(query);
    if name.is_empty() || (parsed.name_terms.is_empty() && parsed.ext_filters.is_empty()) {
        return Vec::new();
    }

    // Build per-char lowercase + UTF-16 offset map once for `name`.
    let mut chars_lower: Vec<(char, u32, u32)> = Vec::with_capacity(name.len());
    let mut lower_str = String::with_capacity(name.len());
    let mut utf16_pos: u32 = 0;
    for ch in name.chars() {
        let u16_len = ch.len_utf16() as u32;
        let low = ch.to_lowercase().next().unwrap_or(ch);
        chars_lower.push((low, utf16_pos, u16_len));
        lower_str.push(low);
        utf16_pos += u16_len;
    }

    let mut byte_to_u16: Vec<u32> = Vec::with_capacity(lower_str.len() + 1);
    let mut cur_u16 = 0u32;
    for ch in lower_str.chars() {
        for _ in 0..ch.len_utf8() {
            byte_to_u16.push(cur_u16);
        }
        cur_u16 += ch.len_utf16() as u32;
    }
    byte_to_u16.push(cur_u16);

    let mut raw_ranges: Vec<(u32, u32)> = Vec::new(); // (start_u16, end_u16)

    // 1. Extension filters (e.g. `.pdf`)
    for ext in &parsed.ext_filters {
        if lower_str.ends_with(ext.as_str()) {
            let start_b = lower_str.len() - ext.len();
            let s = byte_to_u16[start_b];
            let e = byte_to_u16[lower_str.len()];
            if e > s {
                raw_ranges.push((s, e));
            }
        }
    }

    // 2. Name terms: direct substring match first, then pinyin / word-initial match
    for term in &parsed.name_terms {
        if let Some(pos_b) = find_substring(lower_str.as_bytes(), term.as_bytes()) {
            let end_b = pos_b + term.len();
            if end_b <= lower_str.len() {
                let s = byte_to_u16[pos_b];
                let e = byte_to_u16[end_b];
                if e > s {
                    raw_ranges.push((s, e));
                    continue;
                }
            }
        }
        if is_ascii_letters(term) {
            let q = term.as_bytes();
            // Collect (initial_byte, start_u16, len_u16)
            let mut init_slots: Vec<(u8, u32, u32)> = Vec::with_capacity(32);
            let mut at_boundary = true;
            for &(low_ch, u16_s, u16_l) in &chars_lower {
                if low_ch.is_ascii() {
                    let b = low_ch as u8;
                    if matches!(b, b' ' | b'_' | b'-' | b'.' | b'(' | b'[' | b'/') {
                        at_boundary = true;
                    } else {
                        if at_boundary && b.is_ascii_alphabetic() {
                            init_slots.push((b, u16_s, u16_l));
                        }
                        at_boundary = false;
                    }
                } else {
                    if let Some(py) = crate::pinyin_initials::cjk_pinyin_initial(low_ch) {
                        init_slots.push((py, u16_s, u16_l));
                    }
                    at_boundary = true;
                }
            }
            let init_bytes: Vec<u8> = init_slots.iter().map(|s| s.0).collect();
            if let Some(pos) = find_substring(&init_bytes, q) {
                for slot in &init_slots[pos..pos + q.len()] {
                    raw_ranges.push((slot.1, slot.1 + slot.2));
                }
            } else {
                let mut qi = 0usize;
                for slot in &init_slots {
                    if slot.0 == q[qi] {
                        raw_ranges.push((slot.1, slot.1 + slot.2));
                        qi += 1;
                        if qi == q.len() {
                            break;
                        }
                    }
                }
            }
        }
    }

    if raw_ranges.is_empty() {
        return Vec::new();
    }
    raw_ranges.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(raw_ranges.len());
    for (s, e) in raw_ranges {
        if let Some(last) = merged.last_mut() {
            let last_end = last.0 + last.1;
            if s <= last_end {
                let new_end = last_end.max(e);
                last.1 = new_end - last.0;
                continue;
            }
        }
        merged.push((s, e - s));
    }
    merged
}

/// Filters noisy NTFS metafiles and high-churn system/build directories.
fn is_noise_filename(lower: &str, is_dir: bool) -> bool {
    if lower.starts_with("~$") || lower.starts_with('$') {
        return true;
    }
    if is_dir {
        return matches!(
            lower,
            "$recycle.bin"
                | "system volume information"
                | "winsxs"
                | "node_modules"
                | ".git"
                | "__pycache__"
                | ".venv"
                | "$windows.~bt"
                | "$windows.~ws"
                | "servicing"
                | "assembly"
        );
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_index() -> CompactFileIndex {
        let mut idx = CompactFileIndex::new();
        let mut c = VolumeIndex::new('C', 5);
        // C:\Users\Alice\Desktop\项目合同_2026.pdf
        c.upsert(10, 5, "Users", true);
        c.upsert(11, 10, "Alice", true);
        c.upsert(12, 11, "Desktop", true);
        c.upsert(13, 12, "项目合同_2026.pdf", false);
        c.upsert(14, 12, "clip_search_design.md", false);
        // Noisy node_modules tree
        c.upsert(20, 11, "node_modules", true);
        c.upsert(21, 20, "项目合同_2026.pdf", false);
        // Temp office lock file
        c.upsert(22, 12, "~$项目合同_2026.docx", false);
        idx.replace_volume(c);

        let mut d = VolumeIndex::new('D', 5);
        d.upsert(30, 5, "Work", true);
        d.upsert(31, 30, "report_2026.pdf", false);
        idx.replace_volume(d);
        idx
    }

    #[test]
    fn searches_multi_term_ext_drive_and_filters_noise() {
        let idx = sample_index();
        let (hits, _) = idx.search("合同 .pdf", 20, true);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, r"C:\Users\Alice\Desktop\项目合同_2026.pdf");
        assert_eq!(hits[0].parent_dir, r"C:\Users\Alice\Desktop");

        // Disabling noise filter exposes node_modules copy too
        let (all_hits, _) = idx.search("合同 .pdf", 20, false);
        assert_eq!(all_hits.len(), 2);

        // Drive filter scopes to D:
        let (d_hits, _) = idx.search("d: 2026 .pdf", 20, true);
        assert_eq!(d_hits.len(), 1);
        assert_eq!(d_hits[0].path, r"D:\Work\report_2026.pdf");

        // Word-initial matching finds clip_search_design.md via `csd`
        let (init_hits, _) = idx.search("csd", 10, true);
        assert_eq!(init_hits.len(), 1);
        assert_eq!(init_hits[0].name, "clip_search_design.md");
    }

    #[test]
    fn searches_chinese_pinyin_initials_and_computes_highlights() {
        let idx = sample_index();
        // `xmht` matches `项目合同_2026.pdf`
        let (hits, _) = idx.search("xmht", 10, true);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "项目合同_2026.pdf");

        // Contiguous inner pinyin `ht .pdf` matches `项目合同_2026.pdf`
        let (hits2, _) = idx.search("ht .pdf", 10, true);
        assert_eq!(hits2.len(), 1);
        assert_eq!(hits2[0].name, "项目合同_2026.pdf");

        // Highlight ranges for `ht .pdf` on `项目合同_2026.pdf`:
        // `项`(0) `目`(1) `合`(2) `同`(3) `_`(4) `2`(5) `0`(6) `2`(7) `6`(8) `.pdf`(9..13)
        let ranges = highlight_match_ranges_utf16("项目合同_2026.pdf", "ht .pdf");
        assert_eq!(ranges, vec![(2, 2), (9, 4)]);

        // Highlight ranges for ASCII word-initials `csd` on `clip_search_design.md`
        let ascii_ranges = highlight_match_ranges_utf16("clip_search_design.md", "csd");
        assert_eq!(ascii_ranges, vec![(0, 1), (5, 1), (12, 1)]);
    }

    #[test]
    fn usn_upsert_rename_and_delete_stay_consistent() {
        let mut idx = sample_index();
        assert_eq!(idx.total_files(), 10);

        // Rename frn 13
        idx.apply_usn_upsert('C', 13, 12, "最终合同_2026.pdf", false);
        assert_eq!(idx.total_files(), 10);
        let (hits, _) = idx.search("最终合同", 10, true);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, r"C:\Users\Alice\Desktop\最终合同_2026.pdf");

        // Delete frn 13
        idx.apply_usn_delete('C', 13);
        assert_eq!(idx.total_files(), 9);
        let (hits_after, _) = idx.search("最终合同", 10, true);
        assert!(hits_after.is_empty());
    }

    #[test]
    fn cycle_in_parent_frn_never_infinite_loops() {
        let mut v = VolumeIndex::new('C', 5);
        v.upsert(100, 101, "a", true);
        v.upsert(101, 100, "b", true);
        v.upsert(102, 101, "target.txt", false);
        let mut idx = CompactFileIndex::new();
        idx.replace_volume(v);
        let (hits, _) = idx.search("target.txt", 10, true);
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn ipc_protocol_roundtrips_json() {
        let req = FileSearchRequest::Query {
            query: "合同 .pdf".into(),
            limit: 50,
            filter_noise: true,
        };
        let line = serde_json::to_string(&req).unwrap();
        let parsed: FileSearchRequest = serde_json::from_str(&line).unwrap();
        assert_eq!(req, parsed);
    }
}
