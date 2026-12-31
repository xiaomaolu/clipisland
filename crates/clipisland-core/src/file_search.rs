//! Compact, high-performance in-memory NTFS/multi-drive file index and Named Pipe protocol.
//!
//! Designed for minimal resident memory (~40 bytes/file, ~320 MB for 8M files) and millisecond
//! multi-volume parallel queries:
//! - Filenames live in a SINGLE contiguous UTF-8 byte arena (`arena`) — zero duplicate lowercase
//!   arena and zero per-file `String` allocations.
//! - Each file record is 12 bytes (`parent_idx: u32`, `name_off: u32`, `name_len: u16`, `flags: u8`)
//!   with pre-resolved `parent_idx` and O(N) propagated `FLAG_NOISE_ANCESTOR` bits.
//! - Scanned FRNs live in a compact sorted `Vec<u64>` (8 B/entry, zero HashMap bucket waste);
//!   only live post-scan USN creations touch `extra_frn_to_idx`.
//! - Multi-volume queries run concurrently via `std::thread::scope` with zero external crates.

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
const FLAG_NOISE_ANCESTOR: u8 = 1 << 3;

const PARENT_ROOT: u32 = u32::MAX - 1;
const PARENT_UNKNOWN: u32 = u32::MAX;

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
    /// Uppercase drive letters explicitly excluded from indexing (e.g. `['S']` for a backup drive).
    #[serde(default)]
    pub excluded_drives: Vec<char>,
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
            excluded_drives: Vec::new(),
        }
    }
}

impl FileSearchConfig {
    pub fn normalize(&mut self) {
        self.max_results = self.max_results.clamp(10, 200);
        self.excluded_drives = self
            .excluded_drives
            .iter()
            .filter(|c| c.is_ascii_alphabetic())
            .map(|c| c.to_ascii_uppercase())
            .collect();
        self.excluded_drives.sort_unstable();
        self.excluded_drives.dedup();
    }

    pub fn is_drive_excluded(&self, drive: char) -> bool {
        let up = drive.to_ascii_uppercase();
        self.excluded_drives.iter().any(|&c| c.to_ascii_uppercase() == up)
    }

    pub fn toggle_drive(&mut self, drive: char) {
        let up = drive.to_ascii_uppercase();
        if let Some(pos) = self
            .excluded_drives
            .iter()
            .position(|&c| c.to_ascii_uppercase() == up)
        {
            self.excluded_drives.remove(pos);
        } else {
            self.excluded_drives.push(up);
            self.normalize();
        }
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
    /// Currently indexed volumes.
    pub volumes: Vec<char>,
    /// All detected searchable volumes (including user-excluded ones).
    #[serde(default)]
    pub available_volumes: Vec<char>,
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
    SetExcludedDrives {
        excluded_drives: Vec<char>,
    },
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

/// Ultra-compact fixed-size record stored per file/directory (12 bytes).
#[derive(Debug, Clone, Copy)]
struct FileEntry {
    parent_idx: u32,
    name_off: u32,
    name_len: u16,
    flags: u8,
}

/// Per-volume file table snapshot kept in sync via USN Journal.
#[derive(Debug, Default)]
pub struct VolumeIndex {
    pub drive: char,
    pub root_frn: u64,
    pub journal_id: u64,
    pub next_usn: i64,
    entries: Vec<FileEntry>,
    arena: Vec<u8>,
    /// Strictly ascending FRNs corresponding 1:1 with `entries[0..sorted_frns.len()]` after finalize.
    sorted_frns: Vec<u64>,
    /// Dynamic FRN overrides for entries added/updated via live USN after `finalize_scan`.
    extra_frn_to_idx: HashMap<u64, u32>,
    /// Temporary `parent_frn` list populated during scan and freed inside `finalize_scan`.
    pending_parent_frns: Vec<u64>,
    finalized: bool,
    live_count: usize,
    live_name_bytes: usize,
    ancestry_dirty: bool,
    revision: u64,
}

impl VolumeIndex {
    pub fn new(drive: char, root_frn: u64) -> Self {
        Self {
            drive: drive.to_ascii_uppercase(),
            root_frn,
            ..Self::default()
        }
    }

    pub fn with_capacity(drive: char, root_frn: u64, est_entries: usize) -> Self {
        Self {
            drive: drive.to_ascii_uppercase(),
            root_frn,
            entries: Vec::with_capacity(est_entries),
            arena: Vec::with_capacity(est_entries.saturating_mul(22)),
            sorted_frns: Vec::with_capacity(est_entries),
            pending_parent_frns: Vec::with_capacity(est_entries),
            ..Self::default()
        }
    }

    pub fn live_count(&self) -> usize {
        self.live_count
    }

    pub fn approx_mem_bytes(&self) -> usize {
        self.entries.capacity() * std::mem::size_of::<FileEntry>()
            + self.arena.capacity()
            + self.sorted_frns.capacity() * std::mem::size_of::<u64>()
            + self.extra_frn_to_idx.capacity() * 16
            + self.pending_parent_frns.capacity() * std::mem::size_of::<u64>()
    }

    #[inline]
    fn lookup_frn(&self, frn: u64) -> Option<u32> {
        if let Some(&idx) = self.extra_frn_to_idx.get(&frn) {
            return Some(idx);
        }
        if self.finalized {
            self.sorted_frns.binary_search(&frn).ok().map(|i| i as u32)
        } else {
            None
        }
    }

    /// Inserts or updates a file record by NTFS File Reference Number (`frn`).
    ///
    /// Before `finalize_scan()`, entries are appended cleanly into compact vectors (zero HashMap
    /// allocations during an 8M-file MFT scan). After `finalize_scan()`, live USN updates resolve
    /// `parent_idx` and `FLAG_NOISE_ANCESTOR` immediately in O(log N).
    pub fn upsert(&mut self, frn: u64, parent_frn: u64, name: &str, is_dir: bool) {
        if name.is_empty() || name.len() > u16::MAX as usize {
            return;
        }
        let old = self.lookup_frn(frn);
        // Reuse storage for equal/shorter renames (also covers redundant USN close events).
        let name_off = if let Some(prev) = old
            .map(|idx| self.entries[idx as usize])
            .filter(|e| name.len() <= e.name_len as usize)
        {
            let start = prev.name_off as usize;
            self.arena[start..start + name.len()].copy_from_slice(name.as_bytes());
            prev.name_off
        } else {
            let start = self.arena.len();
            if start > u32::MAX as usize - name.len() {
                return;
            }
            // A single post-scan append mustn't double a multi-million-file buffer.
            if self.finalized && self.arena.capacity() - start < name.len() {
                self.arena
                    .reserve_exact((start / 32).clamp(4096, 4 << 20).max(name.len()));
            }
            self.arena.extend_from_slice(name.as_bytes());
            start as u32
        };

        let mut flags = 0u8;
        if is_dir {
            flags |= FLAG_DIR;
        }
        if is_noise_filename_raw(name, is_dir) {
            flags |= FLAG_NOISE_NAME | FLAG_NOISE_ANCESTOR;
        }

        if !self.finalized {
            // Fast scan-phase append: zero HashMap insertions, zero String allocations.
            if self.entries.len() >= (PARENT_ROOT as usize) {
                return;
            }
            self.entries.push(FileEntry {
                parent_idx: PARENT_UNKNOWN,
                name_off,
                name_len: name.len() as u16,
                flags,
            });
            self.sorted_frns.push(frn);
            self.pending_parent_frns.push(parent_frn);
            self.live_count += 1;
            return;
        }

        let parent_idx = if parent_frn == 0 {
            PARENT_UNKNOWN
        } else if parent_frn == self.root_frn {
            PARENT_ROOT
        } else {
            self.lookup_frn(parent_frn).unwrap_or(PARENT_UNKNOWN)
        };
        if parent_idx < self.entries.len() as u32
            && (self.entries[parent_idx as usize].flags & (FLAG_NOISE_NAME | FLAG_NOISE_ANCESTOR))
                != 0
        {
            flags |= FLAG_NOISE_ANCESTOR;
        }

        let entry = FileEntry {
            parent_idx,
            name_off,
            name_len: name.len() as u16,
            flags,
        };

        if let Some(idx) = old {
            let slot = &mut self.entries[idx as usize];
            if (slot.flags & FLAG_DELETED) != 0 {
                self.live_count += 1;
            } else {
                self.live_name_bytes -= slot.name_len as usize;
            }
            if is_dir && (slot.flags ^ flags) & FLAG_NOISE_ANCESTOR != 0 {
                self.ancestry_dirty = true;
            }
            self.live_name_bytes += name.len();
            *slot = entry;
        } else if let Ok(idx) = u32::try_from(self.entries.len()) {
            if idx < PARENT_ROOT {
                if self.entries.len() == self.entries.capacity() {
                    self.entries
                        .reserve_exact((self.entries.len() / 32).clamp(128, 131072));
                }
                self.entries.push(entry);
                self.extra_frn_to_idx.insert(frn, idx);
                self.live_count += 1;
                self.live_name_bytes += name.len();
            }
        }
    }

    /// Finalizes a scanned volume:
    /// 1. Ensures `sorted_frns` is strictly ascending (deduplicating last-write-wins if needed).
    /// 2. Resolves every `parent_frn` into a 4-byte `parent_idx` and frees `pending_parent_frns`.
    /// 3. Propagates `FLAG_NOISE_ANCESTOR` in O(N) with cycle protection.
    /// 4. Calls `shrink_to_fit()` on all buffers to reclaim 25–40% vector growth slack.
    pub fn finalize_scan(&mut self) {
        if self.finalized {
            return;
        }
        let n = self.entries.len();
        if n > 1 {
            let strictly_sorted = self.sorted_frns.windows(2).all(|w| w[0] < w[1]);
            if !strictly_sorted {
                let mut order: Vec<usize> = (0..n).collect();
                // Stable sort by FRN so duplicate FRNs keep the latest entry at the end.
                order.sort_by_key(|&i| self.sorted_frns[i]);

                let mut new_entries = Vec::with_capacity(n);
                let mut new_frns = Vec::with_capacity(n);
                let mut new_parents = Vec::with_capacity(n);
                for orig_idx in order {
                    let frn = self.sorted_frns[orig_idx];
                    let entry = self.entries[orig_idx];
                    let pfrn = self.pending_parent_frns[orig_idx];
                    if new_frns.last() == Some(&frn) {
                        if let (Some(last_entry), Some(last_parent)) =
                            (new_entries.last_mut(), new_parents.last_mut())
                        {
                            *last_entry = entry;
                            *last_parent = pfrn;
                        }
                    } else {
                        new_frns.push(frn);
                        new_entries.push(entry);
                        new_parents.push(pfrn);
                    }
                }
                self.entries = new_entries;
                self.sorted_frns = new_frns;
                self.pending_parent_frns = new_parents;
            }
        }

        let len = self.entries.len();
        self.live_count = len;
        self.finalized = true;

        // Resolve parent_frn -> parent_idx via binary search on sorted_frns.
        for i in 0..len {
            let pfrn = self.pending_parent_frns[i];
            let pidx = if pfrn == 0 {
                PARENT_UNKNOWN
            } else if pfrn == self.root_frn {
                PARENT_ROOT
            } else {
                self.sorted_frns
                    .binary_search(&pfrn)
                    .ok()
                    .map(|p| p as u32)
                    .unwrap_or(PARENT_UNKNOWN)
            };
            self.entries[i].parent_idx = pidx;
        }
        // Free temporary parent_frn vector immediately.
        self.pending_parent_frns = Vec::new();
        self.live_name_bytes = self.entries.iter().map(|e| e.name_len as usize).sum();
        self.refresh_ancestry();

        // Reclaim all geometric Vec growth slack (typically 25–40% of total RAM).
        self.entries.shrink_to_fit();
        self.arena.shrink_to_fit();
        self.sorted_frns.shrink_to_fit();
        self.extra_frn_to_idx.shrink_to_fit();
    }

    fn refresh_ancestry(&mut self) {
        let len = self.entries.len();
        self.ancestry_dirty = false;
        // O(N) iterative cycle-safe propagation of FLAG_NOISE_ANCESTOR.
        // state: 0 = unvisited, 1 = on current path (cycle guard), 2 = clean, 3 = noisy
        let mut state = vec![0u8; len];
        let mut chain: Vec<usize> = Vec::with_capacity(32);
        for start in 0..len {
            if state[start] >= 2 {
                continue;
            }
            chain.clear();
            let mut cur = start;
            let mut noisy = false;
            loop {
                if cur >= len {
                    break;
                }
                let st = state[cur];
                if st == 3 {
                    noisy = true;
                    break;
                }
                if st == 2 || st == 1 {
                    break;
                }
                if (self.entries[cur].flags & FLAG_NOISE_NAME) != 0 {
                    state[cur] = 3;
                    noisy = true;
                    break;
                }
                state[cur] = 1;
                chain.push(cur);
                let p = self.entries[cur].parent_idx;
                if p == PARENT_ROOT || p == PARENT_UNKNOWN {
                    break;
                }
                cur = p as usize;
            }
            let final_st = if noisy { 3 } else { 2 };
            for &node in &chain {
                state[node] = final_st;
                if noisy {
                    self.entries[node].flags |= FLAG_NOISE_ANCESTOR;
                }
            }
        }
    }

    /// Marks `frn` as deleted (tombstone) in O(log N) / O(1) time.
    pub fn remove(&mut self, frn: u64) {
        if let Some(idx) = self.lookup_frn(frn) {
            let slot = &mut self.entries[idx as usize];
            if (slot.flags & FLAG_DELETED) == 0 {
                slot.flags |= FLAG_DELETED;
                self.live_count = self.live_count.saturating_sub(1);
                self.live_name_bytes -= slot.name_len as usize;
            }
        }
    }

    #[inline]
    fn entry_name(&self, e: &FileEntry) -> &str {
        let start = e.name_off as usize;
        let end = start.saturating_add(e.name_len as usize);
        if end > self.arena.len() {
            return "";
        }
        std::str::from_utf8(&self.arena[start..end]).unwrap_or("")
    }

    // A subtree can move without a USN event for each descendant. Until the next
    // idle pass, consult current parent links only for actual filename matches.
    fn has_noisy_parent(&self, entry: &FileEntry) -> bool {
        let mut parent = entry.parent_idx;
        for _ in 0..64 {
            let Some(p) = self.entries.get(parent as usize) else {
                return parent != PARENT_ROOT;
            };
            if p.flags & (FLAG_NOISE_NAME | FLAG_DELETED) != 0 {
                return true;
            }
            parent = p.parent_idx;
        }
        parent != PARENT_ROOT
    }

    fn needs_compaction(&self) -> bool {
        let tombstones = self.entries.len() - self.live_count;
        let waste = self.arena.len() - self.live_name_bytes + tombstones * 20;
        self.ancestry_dirty || waste >= (self.approx_mem_bytes() / 8).clamp(256 << 10, 32 << 20)
    }

    // Preserve the sorted FRN prefix and the USN tail separately. Renumbering via
    // an old -> new slot table avoids a second MFT scan, sorting or path parsing.
    fn compacted(&self) -> Self {
        let mut packed = Self {
            drive: self.drive,
            root_frn: self.root_frn,
            journal_id: self.journal_id,
            next_usn: self.next_usn,
            entries: Vec::with_capacity(self.live_count),
            arena: Vec::with_capacity(self.live_name_bytes),
            sorted_frns: Vec::with_capacity(self.live_count.min(self.sorted_frns.len())),
            finalized: true,
            live_count: self.live_count,
            live_name_bytes: self.live_name_bytes,
            revision: self.revision,
            ..Self::default()
        };
        let mut remap = vec![PARENT_UNKNOWN; self.entries.len()];
        for (i, &old) in self.entries.iter().enumerate() {
            if old.flags & FLAG_DELETED != 0 {
                continue;
            }
            remap[i] = packed.entries.len() as u32;
            if let Some(&frn) = self.sorted_frns.get(i) {
                packed.sorted_frns.push(frn);
            }
            let mut new = old;
            new.name_off = packed.arena.len() as u32;
            if new.flags & FLAG_NOISE_NAME == 0 {
                new.flags &= !FLAG_NOISE_ANCESTOR;
            }
            packed
                .arena
                .extend_from_slice(self.entry_name(&old).as_bytes());
            packed.entries.push(new);
        }
        for (&frn, &idx) in &self.extra_frn_to_idx {
            let new = remap[idx as usize];
            if new != PARENT_UNKNOWN {
                packed.extra_frn_to_idx.insert(frn, new);
            }
        }
        for e in &mut packed.entries {
            if let Some(&idx) = remap.get(e.parent_idx as usize) {
                e.parent_idx = idx;
            }
        }
        drop(remap);
        packed.sorted_frns.shrink_to_fit();
        packed.refresh_ancestry();
        packed
    }

    /// Reconstructs `(full_path, parent_dir, has_noise_ancestor)` by walking `parent_idx` up to
    /// the volume root using direct array indexing (zero HashMap lookups). Guards against cycles
    /// with a fixed depth cap (64).
    fn reconstruct_path(&self, e: &FileEntry) -> Option<(String, String, bool)> {
        let mut parts: Vec<&str> = Vec::with_capacity(8);
        let mut noise_ancestor = e.flags & FLAG_NOISE_NAME != 0;
        let name = self.entry_name(e);
        if name.is_empty() {
            return None;
        }
        parts.push(name);

        let mut cur_parent = e.parent_idx;
        let mut depth = 0usize;
        while cur_parent != PARENT_ROOT && cur_parent != PARENT_UNKNOWN && depth < 64 {
            depth += 1;
            let Some(pe) = self.entries.get(cur_parent as usize) else {
                return None;
            };
            if (pe.flags & FLAG_DELETED) != 0 {
                return None;
            }
            if pe.flags & FLAG_NOISE_NAME != 0 {
                noise_ancestor = true;
            }
            let pname = self.entry_name(pe);
            if !pname.is_empty() {
                parts.push(pname);
            }
            if pe.parent_idx == cur_parent {
                break;
            }
            cur_parent = pe.parent_idx;
        }
        if cur_parent == PARENT_UNKNOWN {
            return None;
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
            parent_len = full.len().saturating_sub(parts[0].len() + 1);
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
    revision: u64,
    available_volumes: Vec<char>,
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

    pub fn set_available_volumes(&mut self, mut drives: Vec<char>) {
        for d in &mut drives {
            *d = d.to_ascii_uppercase();
        }
        drives.sort_unstable();
        drives.dedup();
        self.available_volumes = drives;
    }

    pub fn replace_volume(&mut self, mut vol: VolumeIndex) {
        vol.finalize_scan();
        self.revision = self.revision.wrapping_add(1);
        vol.revision = self.revision;
        let d = vol.drive;
        if let Some(existing) = self.volumes.iter_mut().find(|v| v.drive == d) {
            *existing = vol;
        } else {
            self.volumes.push(vol);
            self.volumes.sort_by_key(|v| v.drive);
        }
        if !self.available_volumes.contains(&d) {
            self.available_volumes.push(d);
            self.available_volumes.sort_unstable();
        }
    }

    /// Immediately removes an excluded volume from RAM.
    pub fn remove_volume(&mut self, drive: char) {
        let up = drive.to_ascii_uppercase();
        self.volumes.retain(|v| v.drive != up);
    }

    pub fn indexed_drives(&self) -> Vec<char> {
        self.volumes.iter().map(|v| v.drive).collect()
    }

    /// Build under a shared lock so searches can proceed. Publish only if no
    /// journal updates, rescans or exclusions invalidated this snapshot.
    pub fn prepare_compaction(&self, drive: char) -> Option<VolumeIndex> {
        self.volumes
            .iter()
            .find(|v| v.drive == drive && v.needs_compaction())
            .map(VolumeIndex::compacted)
    }

    pub fn install_compaction(&mut self, packed: VolumeIndex) -> bool {
        let Some(slot) = self
            .volumes
            .iter_mut()
            .find(|v| v.drive == packed.drive && v.revision == packed.revision)
        else {
            return false;
        };
        *slot = packed;
        true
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
            self.revision = self.revision.wrapping_add(1);
            v.revision = self.revision;
        }
    }

    pub fn apply_usn_delete(&mut self, drive: char, frn: u64) {
        let d = drive.to_ascii_uppercase();
        if let Some(v) = self.volumes.iter_mut().find(|v| v.drive == d) {
            v.remove(frn);
            self.revision = self.revision.wrapping_add(1);
            v.revision = self.revision;
        }
    }

    pub fn total_files(&self) -> usize {
        self.volumes.iter().map(VolumeIndex::live_count).sum()
    }

    pub fn status(&self) -> FileSearchStatus {
        let approx_bytes: usize = self.volumes.iter().map(VolumeIndex::approx_mem_bytes).sum();
        let indexed: Vec<char> = self.volumes.iter().map(|v| v.drive).collect();
        let available = if self.available_volumes.is_empty() {
            indexed.clone()
        } else {
            self.available_volumes.clone()
        };
        FileSearchStatus {
            running: true,
            indexing: self.indexing,
            indexed_files: self.total_files(),
            volumes: indexed,
            available_volumes: available,
            approx_mem_kb: approx_bytes / 1024,
            error: None,
        }
    }

    /// Searches all indexed volumes concurrently (via `std::thread::scope`) and returns up to
    /// `limit` best-ranked hits along with elapsed milliseconds.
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

        let target_vols: Vec<(usize, &VolumeIndex)> = self
            .volumes
            .iter()
            .enumerate()
            .filter(|(_, vol)| parsed.drive_filter.is_none_or(|df| vol.drive == df))
            .collect();

        if target_vols.is_empty() {
            return (Vec::new(), 0);
        }

        // Per-volume bounded candidate pool (noise descendants are already skipped in O(1) via
        // FLAG_NOISE_ANCESTOR, so the pool is never drowned by `node_modules` or `WinSxS`).
        let pool_cap = (cap * 4).clamp(120, 400);

        let mut candidates: Vec<(i32, usize, usize)> = if target_vols.len() <= 1 {
            let (vi, vol) = target_vols[0];
            search_volume_candidates(vi, vol, &parsed, filter_noise, pool_cap)
        } else {
            std::thread::scope(|scope| {
                let handles: Vec<_> = target_vols
                    .iter()
                    .map(|&(vi, vol)| {
                        let parsed_ref = &parsed;
                        scope.spawn(move || {
                            search_volume_candidates(vi, vol, parsed_ref, filter_noise, pool_cap)
                        })
                    })
                    .collect();
                let mut merged = Vec::with_capacity(pool_cap * target_vols.len().min(4));
                for h in handles {
                    if let Ok(part) = h.join() {
                        merged.extend(part);
                    }
                }
                merged
            })
        };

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

fn search_volume_candidates(
    vi: usize,
    vol: &VolumeIndex,
    parsed: &ParsedQuery,
    filter_noise: bool,
    pool_cap: usize,
) -> Vec<(i32, usize, usize)> {
    let mut candidates: Vec<(i32, usize, usize)> = Vec::with_capacity(pool_cap.min(256));
    let mut min_score_in_pool = i32::MIN;

    for (ei, e) in vol.entries.iter().enumerate() {
        if (e.flags & FLAG_DELETED) != 0 {
            continue;
        }
        if filter_noise
            && (e.flags & FLAG_NOISE_NAME != 0
                || (!vol.ancestry_dirty && e.flags & FLAG_NOISE_ANCESTOR != 0))
        {
            continue;
        }
        let name = vol.entry_name(e);
        if name.is_empty() {
            continue;
        }
        let name_bytes = name.as_bytes();

        // Extension filter (zero-alloc ASCII case-insensitive suffix check)
        if !parsed.ext_filters.is_empty()
            && !parsed
                .ext_filters
                .iter()
                .any(|ext| ends_with_ignore_ascii_case(name_bytes, ext.as_bytes()))
        {
            continue;
        }

        // Multi-term filename AND check + score (zero heap allocation!)
        let mut score: i32 = 0;
        let mut matched = true;
        for term in &parsed.name_terms {
            if let Some(pos) = find_substring_ignore_ascii_case(name_bytes, term.as_bytes()) {
                if name_bytes.len() == term.len() {
                    score += 1000;
                } else if pos == 0 {
                    score += 420;
                } else if is_word_boundary(name_bytes, pos) {
                    score += 200;
                } else {
                    score += 80;
                }
            } else if is_ascii_letters(term) && matches_initials_ignore_case(name, term) {
                score += 110;
            } else {
                matched = false;
                break;
            }
        }
        if !matched || (filter_noise && vol.ancestry_dirty && vol.has_noisy_parent(e)) {
            continue;
        }

        // Prefer shorter, cleaner names and files when extension is specified
        let len_bonus = 64i32.saturating_sub(name_bytes.len() as i32).max(0);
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
            if let Some(worst_pos) = candidates.iter().position(|c| c.0 == min_score_in_pool) {
                candidates[worst_pos] = (score, vi, ei);
                min_score_in_pool = candidates.iter().map(|c| c.0).min().unwrap_or(i32::MIN);
            }
        }
    }

    candidates
}

#[inline]
fn ends_with_ignore_ascii_case(haystack: &[u8], suffix_lower: &[u8]) -> bool {
    if suffix_lower.len() > haystack.len() {
        return false;
    }
    let tail = &haystack[haystack.len() - suffix_lower.len()..];
    for (&h, &n) in tail.iter().zip(suffix_lower.iter()) {
        if h.to_ascii_lowercase() != n {
            return false;
        }
    }
    true
}

/// Fast zero-allocation ASCII case-insensitive substring search (works identically on UTF-8
/// CJK bytes because non-ASCII UTF-8 bytes >= 0x80 are untouched by `to_ascii_lowercase`).
#[inline]
fn find_substring_ignore_ascii_case(haystack: &[u8], needle_lower: &[u8]) -> Option<usize> {
    if needle_lower.is_empty() {
        return Some(0);
    }
    if needle_lower.len() > haystack.len() {
        return None;
    }
    let first = needle_lower[0];
    let last_start = haystack.len() - needle_lower.len();
    let mut i = 0;
    while i <= last_start {
        if haystack[i].to_ascii_lowercase() == first {
            let mut eq = true;
            let mut j = 1;
            while j < needle_lower.len() {
                if haystack[i + j].to_ascii_lowercase() != needle_lower[j] {
                    eq = false;
                    break;
                }
                j += 1;
            }
            if eq {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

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
/// AND Chinese pinyin initials for CJK filenames (e.g. `ht` / `xmht` -> `项目合同_2026.pdf`),
/// case-insensitively with zero heap allocation.
fn matches_initials_ignore_case(name: &str, query_lower: &str) -> bool {
    let q = query_lower.as_bytes();
    if q.is_empty() {
        return false;
    }

    // Fast path for pure-ASCII names: zero UTF-8 decoding overhead.
    if name.is_ascii() {
        return matches_ascii_word_initials_icase(name.as_bytes(), q);
    }

    // Mixed / Chinese filename: collect up to 64 initial letters on the stack.
    let mut initials = [0u8; 64];
    let mut len = 0usize;
    let mut at_boundary = true;
    for ch in name.chars() {
        if len >= initials.len() {
            break;
        }
        if ch.is_ascii() {
            let b = (ch as u8).to_ascii_lowercase();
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
    if find_substring(&initials[..len], q).is_some() {
        return true;
    }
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
fn matches_ascii_word_initials_icase(bytes: &[u8], q: &[u8]) -> bool {
    let mut qi = 0usize;
    let mut at_boundary = true;
    for &raw in bytes {
        let b = raw.to_ascii_lowercase();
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

    let mut raw_ranges: Vec<(u32, u32)> = Vec::new();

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

/// Zero-allocation filter for noisy NTFS metafiles and high-churn system/build directories.
#[inline]
fn is_noise_filename_raw(name: &str, is_dir: bool) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    if bytes[0] == b'$' || (bytes.len() >= 2 && bytes[0] == b'~' && bytes[1] == b'$') {
        return true;
    }
    if is_dir {
        return name.eq_ignore_ascii_case("$recycle.bin")
            || name.eq_ignore_ascii_case("system volume information")
            || name.eq_ignore_ascii_case("winsxs")
            || name.eq_ignore_ascii_case("node_modules")
            || name.eq_ignore_ascii_case(".git")
            || name.eq_ignore_ascii_case("__pycache__")
            || name.eq_ignore_ascii_case(".venv")
            || name.eq_ignore_ascii_case("$windows.~bt")
            || name.eq_ignore_ascii_case("$windows.~ws")
            || name.eq_ignore_ascii_case("servicing")
            || name.eq_ignore_ascii_case("assembly");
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
        c.upsert(14, 12, "Clip_Search_Design.md", false);
        // Noisy node_modules tree
        c.upsert(20, 11, "node_modules", true);
        c.upsert(21, 20, "项目合同_2026.pdf", false);
        // Temp office lock file
        c.upsert(22, 12, "~$项目合同_2026.docx", false);
        idx.replace_volume(c);

        let mut d = VolumeIndex::new('D', 5);
        d.upsert(30, 5, "Work", true);
        d.upsert(31, 30, "Report_2026.pdf", false);
        idx.replace_volume(d);
        idx
    }

    #[test]
    fn file_entry_stays_ultra_compact_12_bytes() {
        assert_eq!(std::mem::size_of::<FileEntry>(), 12);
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

        // Drive filter scopes to D: (case-insensitive on mixed-case filename `Report_2026.pdf`)
        let (d_hits, _) = idx.search("d: report .pdf", 20, true);
        assert_eq!(d_hits.len(), 1);
        assert_eq!(d_hits[0].path, r"D:\Work\Report_2026.pdf");

        // Word-initial matching finds Clip_Search_Design.md via `csd`
        let (init_hits, _) = idx.search("csd", 10, true);
        assert_eq!(init_hits.len(), 1);
        assert_eq!(init_hits[0].name, "Clip_Search_Design.md");
    }

    #[test]
    fn noise_ancestor_bit_prevents_node_modules_from_drowning_real_matches() {
        let mut idx = CompactFileIndex::new();
        let mut c = VolumeIndex::new('C', 5);
        c.upsert(10, 5, "Work", true);
        c.upsert(11, 10, "config.json", false);
        c.upsert(20, 5, "node_modules", true);
        // Add 1,000 nested config.json files inside node_modules (larger than candidate pool_cap!)
        for i in 0..1000u64 {
            let pkg_frn = 100 + i * 2;
            let file_frn = pkg_frn + 1;
            c.upsert(pkg_frn, 20, &format!("pkg_{i}"), true);
            c.upsert(file_frn, pkg_frn, "config.json", false);
        }
        idx.replace_volume(c);

        let (hits, _) = idx.search("config.json", 20, true);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, r"C:\Work\config.json");
    }

    #[test]
    fn searches_chinese_pinyin_initials_and_computes_highlights() {
        let idx = sample_index();
        let (hits, _) = idx.search("xmht", 10, true);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "项目合同_2026.pdf");

        let (hits2, _) = idx.search("ht .pdf", 10, true);
        assert_eq!(hits2.len(), 1);
        assert_eq!(hits2[0].name, "项目合同_2026.pdf");

        let ranges = highlight_match_ranges_utf16("项目合同_2026.pdf", "ht .pdf");
        assert_eq!(ranges, vec![(2, 2), (9, 4)]);

        let ascii_ranges = highlight_match_ranges_utf16("Clip_Search_Design.md", "csd");
        assert_eq!(ascii_ranges, vec![(0, 1), (5, 1), (12, 1)]);
    }

    #[test]
    fn moving_subtrees_changes_noise_filter_before_and_after_idle_compaction() {
        let mut idx = sample_index();
        idx.apply_usn_upsert('C', 20, 11, "Documents", true);
        assert_eq!(idx.search("合同 .pdf", 20, true).0.len(), 2);
        idx.apply_usn_upsert('C', 40, 11, ".git", true);
        idx.apply_usn_upsert('C', 12, 40, "Desktop", true);
        let visible = idx.search("合同 .pdf", 20, true).0;
        assert_eq!(visible.len(), 1);
        assert_eq!(
            visible[0].path,
            r"C:\Users\Alice\Documents\项目合同_2026.pdf"
        );
        assert_eq!(idx.search("合同 .pdf", 20, false).0.len(), 2);
        let packed = idx.prepare_compaction('C').unwrap();
        assert!(idx.install_compaction(packed));
        assert_eq!(idx.search("合同 .pdf", 20, true).0[0].path, visible[0].path);
        assert_eq!(idx.search("csd", 20, true).0.len(), 0);
        idx.apply_usn_upsert('C', 12, 11, "Desktop", true);
        assert_eq!(idx.search("csd", 20, true).0.len(), 1);
    }

    #[test]
    fn rename_reuses_name_space_and_compaction_remaps_live_frns() {
        let mut idx = sample_index();
        let before = idx.volumes[0].arena.len();
        for n in 0..10_000 {
            idx.apply_usn_upsert('C', 13, 12, &format!("sample{n:04}.pdf"), false);
        }
        assert_eq!(idx.volumes[0].arena.len(), before);
        idx.apply_usn_delete('C', 13);
        idx.apply_usn_upsert('C', 50, 12, "Project", true);
        idx.apply_usn_upsert('C', 51, 50, "notes.txt", false);
        for n in 100..12_100 {
            idx.apply_usn_upsert('C', n, 50, "temporary.dat", false);
            idx.apply_usn_delete('C', n);
        }
        let live = idx.total_files();
        let packed = idx.prepare_compaction('C').unwrap();
        assert!(packed.approx_mem_bytes() < idx.volumes[0].approx_mem_bytes() / 10);
        assert_eq!(packed.arena.len(), packed.live_name_bytes);
        assert_eq!(packed.entries.len(), packed.live_count);
        assert!(idx.install_compaction(packed));
        assert_eq!(idx.total_files(), live);
        assert!(idx.prepare_compaction('C').is_none());
        idx.apply_usn_upsert('C', 50, 12, "Work", true);
        assert_eq!(
            idx.search("notes.txt", 10, true).0[0].path,
            r"C:\Users\Alice\Desktop\Work\notes.txt"
        );
        idx.apply_usn_delete('C', 14);
        assert!(idx.search("csd", 10, true).0.is_empty());
        assert_eq!(idx.search("d: report .pdf", 10, true).0.len(), 1);
    }

    #[test]
    fn maintenance_does_not_revert_new_usn_events_or_restore_an_excluded_drive() {
        let mut idx = sample_index();
        idx.apply_usn_upsert('C', 20, 11, "Documents", true);
        let packed = idx.prepare_compaction('C').unwrap();
        idx.apply_usn_delete('C', 21);
        assert!(!idx.install_compaction(packed));
        assert_eq!(idx.search("合同 .pdf", 20, true).0.len(), 1);
        let packed = idx.prepare_compaction('C').unwrap();
        idx.remove_volume('C');
        assert!(!idx.install_compaction(packed));
        assert_eq!(idx.indexed_drives(), vec!['D']);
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

        // Create a brand new file via USN post-finalize
        idx.apply_usn_upsert('C', 999, 12, "新增方案.md", false);
        assert_eq!(idx.total_files(), 11);
        let (new_hits, _) = idx.search("xzfa", 10, true);
        assert_eq!(new_hits.len(), 1);
        assert_eq!(new_hits[0].path, r"C:\Users\Alice\Desktop\新增方案.md");

        // Delete frn 13
        idx.apply_usn_delete('C', 13);
        assert_eq!(idx.total_files(), 10);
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
    fn excluded_drives_config_normalizes_and_toggles() {
        let mut cfg = FileSearchConfig::default();
        cfg.excluded_drives = vec!['s', 'f', 'S', '1'];
        cfg.normalize();
        assert_eq!(cfg.excluded_drives, vec!['F', 'S']);
        assert!(cfg.is_drive_excluded('s'));
        cfg.toggle_drive('S');
        assert_eq!(cfg.excluded_drives, vec!['F']);
        cfg.toggle_drive('e');
        assert_eq!(cfg.excluded_drives, vec!['E', 'F']);
    }

    #[test]
    fn ipc_protocol_roundtrips_json() {
        let req = FileSearchRequest::SetExcludedDrives {
            excluded_drives: vec!['F', 'S'],
        };
        let line = serde_json::to_string(&req).unwrap();
        let parsed: FileSearchRequest = serde_json::from_str(&line).unwrap();
        assert_eq!(req, parsed);
    }
}
