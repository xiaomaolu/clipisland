//! Persistent traffic ledger for the network card's upload/download statistics.
//!
//! - Per-minute buckets (`unix_minute -> [rx, tx]`) retained for 8 days give minute-accurate
//!   cycle windows and manual subtotal resets for any cycle length up to 7 days.
//! - A separate running accumulator (`running_since_reset`) is never pruned and supports
//!   "一直累计" (cumulative until manual subtotal reset) across unlimited time.

use crate::model::Result;
use crate::widgets::TrafficMode;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

const RETAIN_MINUTES: u64 = 8 * 24 * 60; // 8 days
/// Version 2 discards ledgers written while virtual WAN-miniport counters were double-counted.
pub const TRAFFIC_LEDGER_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrafficLedger {
    /// Accounting version; files without this field (0) were written by the old counter scope.
    #[serde(default)]
    pub version: u32,
    /// unix_minute -> `[rx_bytes, tx_bytes]`
    pub minutes: BTreeMap<u64, [u64; 2]>,
    /// Running upload/download totals since last reset (`[rx, tx]`), never pruned.
    pub running_since_reset: [u64; 2],
    /// Minute slot of the last manual reset (for exact sub-second boundary subtraction).
    pub reset_slot: u64,
    /// Byte counters already present in `reset_slot`'s minute bucket at the moment of reset.
    pub reset_slot_baseline: [u64; 2],
}

impl Default for TrafficLedger {
    fn default() -> Self {
        Self {
            version: TRAFFIC_LEDGER_VERSION,
            minutes: BTreeMap::new(),
            running_since_reset: [0, 0],
            reset_slot: 0,
            reset_slot_baseline: [0, 0],
        }
    }
}

/// Start timestamp (unix seconds) of the local-time cycle containing `now_unix_secs`.
/// - `1` hour aligns to local whole hours; `24` aligns to local midnight;
/// - multiples of hours align via `div_euclid` on local wall-clock seconds;
/// - `168` (7 days) aligns to Monday 00:00 local time.
pub fn local_cycle_start(now_unix_secs: i64, cycle_hours: i64, tz_offset_secs: i64) -> i64 {
    let ch = cycle_hours.clamp(1, 168);
    let period = ch * 3600;
    let local_now = now_unix_secs + tz_offset_secs;
    let shift = if ch == 168 { 3 * 86_400 } else { 0 };
    (local_now + shift).div_euclid(period) * period - shift - tz_offset_secs
}

/// Effective cycle window start timestamp for manual reset interaction.
/// In `Cycle` mode: `max(natural_cycle_start, manual_reset_at)`; in `Continuous` mode unused.
pub fn effective_cycle_start(cycle_hours: i64, reset_at: i64, now_unix_secs: i64, tz_offset_secs: i64) -> i64 {
    local_cycle_start(now_unix_secs, cycle_hours, tz_offset_secs).max(reset_at)
}

impl TrafficLedger {
    pub fn add_usage(&mut self, unix_secs: i64, rx: u64, tx: u64) {
        if rx == 0 && tx == 0 {
            return;
        }
        let slot = unix_secs.div_euclid(60) as u64;
        let entry = self.minutes.entry(slot).or_insert([0, 0]);
        entry[0] = entry[0].saturating_add(rx);
        entry[1] = entry[1].saturating_add(tx);
        self.running_since_reset[0] = self.running_since_reset[0].saturating_add(rx);
        self.running_since_reset[1] = self.running_since_reset[1].saturating_add(tx);
    }

    /// Resets the cumulative "重新小计" counter and records the current minute baseline so
    /// Cycle-mode windows starting right now exclude bytes downloaded earlier in this minute.
    pub fn reset_counters_at(&mut self, unix_secs: i64) {
        self.running_since_reset = [0, 0];
        let slot = unix_secs.max(0).div_euclid(60) as u64;
        self.reset_slot = slot;
        self.reset_slot_baseline = self.minutes.get(&slot).copied().unwrap_or([0, 0]);
    }

    pub fn reset_counters(&mut self) {
        self.running_since_reset = [0, 0];
    }

    /// Sums minute buckets in `[start_unix ..= now_unix]` (minute resolution).
    pub fn usage_since(&self, start_unix_secs: i64, now_unix_secs: i64) -> (u64, u64) {
        let s = start_unix_secs.max(0).div_euclid(60) as u64;
        let e = now_unix_secs.max(0).div_euclid(60) as u64;
        let mut rx = 0u64;
        let mut tx = 0u64;
        for (_, v) in self.minutes.range(s..=e) {
            rx = rx.saturating_add(v[0]);
            tx = tx.saturating_add(v[1]);
        }
        (rx, tx)
    }

    /// Upload/download totals for the card's traffic mode.
    pub fn traffic_totals(
        &self,
        mode: TrafficMode,
        cycle_hours: i64,
        reset_at: i64,
        now_unix_secs: i64,
        tz_offset_secs: i64,
    ) -> (u64, u64) {
        match mode {
            TrafficMode::Continuous => (self.running_since_reset[0], self.running_since_reset[1]),
            TrafficMode::Cycle => {
                let start = effective_cycle_start(cycle_hours, reset_at, now_unix_secs, tz_offset_secs);
                let (mut rx, mut tx) = self.usage_since(start, now_unix_secs);
                let s = start.max(0).div_euclid(60) as u64;
                if s == self.reset_slot && reset_at > 0 {
                    rx = rx.saturating_sub(self.reset_slot_baseline[0]);
                    tx = tx.saturating_sub(self.reset_slot_baseline[1]);
                }
                (rx, tx)
            }
        }
    }

    pub fn prune(&mut self, now_unix_secs: i64) {
        let cutoff = (now_unix_secs.div_euclid(60) as u64).saturating_sub(RETAIN_MINUTES);
        self.minutes.retain(|slot, _| *slot >= cutoff);
    }

    pub fn load(path: &Path) -> Self {
        if let Ok(raw) = fs::read_to_string(path) {
            if let Ok(mut l) = serde_json::from_str::<TrafficLedger>(&raw) {
                if l.version < TRAFFIC_LEDGER_VERSION {
                    return Self::default();
                }
                l.version = TRAFFIC_LEDGER_VERSION;
                return l;
            }
        }
        Self::default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string(self)?;
        let staged = path.with_extension("json.tmp");
        fs::write(&staged, json)?;
        fs::rename(staged, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Local, TimeZone, Datelike, Timelike, Weekday};

    fn local_ts(y: i32, m: u32, d: u32, h: u32, min: u32) -> i64 {
        Local.with_ymd_and_hms(y, m, d, h, min, 0).single().unwrap().timestamp()
    }

    #[test]
    fn cycle_start_aligns_local_hours_midnight_and_monday() {
        let tz = Local::now().offset().local_minus_utc() as i64;
        let now = local_ts(2026, 12, 28, 14, 37);
        assert_eq!(local_cycle_start(now, 1, tz), local_ts(2026, 12, 28, 14, 0));
        assert_eq!(local_cycle_start(now, 24, tz), local_ts(2026, 12, 28, 0, 0));
        assert_eq!(local_cycle_start(now, 6, tz), local_ts(2026, 12, 28, 12, 0));

        let mon = local_cycle_start(now, 168, tz);
        let mon_local = Local.timestamp_opt(mon, 0).unwrap();
        assert_eq!(mon_local.weekday(), Weekday::Mon);
        assert_eq!((mon_local.hour(), mon_local.minute()), (0, 0));
    }

    #[test]
    fn manual_reset_in_cycle_takes_max_of_natural_start_and_reset() {
        let tz = 0i64;
        let now = 1_000_000i64;
        let cyc = local_cycle_start(now, 24, tz);
        assert_eq!(effective_cycle_start(24, 0, now, tz), cyc);
        assert_eq!(effective_cycle_start(24, now - 60, now, tz), now - 60);
        assert_eq!(effective_cycle_start(24, cyc - 100, now, tz), cyc);
    }

    #[test]
    fn upload_download_separate_and_continuous_reset() {
        let tz = 0i64;
        let base = local_ts(2026, 12, 28, 12, 0);
        let mut l = TrafficLedger::default();
        l.add_usage(base, 100, 50); // download 100, upload 50
        l.add_usage(base + 30, 200, 70);
        assert_eq!(l.usage_since(base, base + 59), (300, 120));
        assert_eq!(l.traffic_totals(TrafficMode::Continuous, 24, 0, base + 59, tz), (300, 120));
        // Continuous ignores reset_at, uses running_since_reset
        assert_eq!(l.traffic_totals(TrafficMode::Continuous, 24, base + 20, base + 59, tz), (300, 120));
        // Minute resolution: reset at base+40 falls in minute 0, whose whole bucket is included.
        l.add_usage(base + 65, 1000, 500);
        let got = l.traffic_totals(TrafficMode::Cycle, 24, base + 40, base + 70, tz);
        assert_eq!(got, (1300, 620));
        // Reset aligned to minute boundary base+60 excludes minute 0's bucket.
        let exact = l.traffic_totals(TrafficMode::Cycle, 24, base + 60, base + 70, tz);
        assert_eq!(exact, (1000, 500));
        // Minute baseline reset makes reset at base+40 exclude earlier minute-0 bytes!
        l.reset_counters_at(base + 40);
        assert_eq!(l.traffic_totals(TrafficMode::Cycle, 24, base + 40, base + 70, tz), (1000, 500), "reset at base+40 subtracts earlier minute-0 baseline");
        // Reset counters zeroes continuous subtotal
        l.reset_counters();
        assert_eq!(l.traffic_totals(TrafficMode::Continuous, 24, 0, base + 70, tz), (0, 0));
        // Cycle subtotal still intact from minute buckets
        assert_eq!(l.traffic_totals(TrafficMode::Cycle, 24, base + 60, base + 70, tz), (1000, 500));
    }

    #[test]
    fn prune_retains_recent_minutes_and_running_total() {
        let mut l = TrafficLedger::default();
        let base = 10_000_000i64;
        l.add_usage(base, 500, 200);
        l.add_usage(base + 9 * 24 * 3600, 10, 10);
        l.prune(base + 9 * 24 * 3600);
        assert_eq!(l.minutes.len(), 1, "old minute bucket pruned");
        assert_eq!(l.running_since_reset, [510, 210], "running total never pruned");
    }

    #[test]
    fn persistence_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("traffic_stats.json");
        let mut l = TrafficLedger::default();
        l.add_usage(1_700_000_000, 123, 456);
        l.save(&path).unwrap();
        assert_eq!(TrafficLedger::load(&path), l);
    }

    #[test]
    fn old_ledger_without_version_is_discarded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("traffic_stats.json");
        fs::write(
            &path,
            r#"{"minutes":{"29974564":[100,900]},"running_since_reset":[100,900],"reset_slot":0,"reset_slot_baseline":[0,0]}"#,
        )
        .unwrap();
        let loaded = TrafficLedger::load(&path);
        assert_eq!(loaded.version, TRAFFIC_LEDGER_VERSION);
        assert!(loaded.minutes.is_empty());
        assert_eq!(loaded.running_since_reset, [0, 0]);

        // A file written by the current version round-trips normally.
        let mut fresh = TrafficLedger::default();
        fresh.add_usage(1_700_000_000, 777, 333);
        fresh.save(&path).unwrap();
        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"version\":2"));
        assert_eq!(TrafficLedger::load(&path), fresh);
    }
}
