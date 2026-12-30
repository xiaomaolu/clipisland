//! Local Clipboard Timeline Calendar domain logic:
//! - Monday-first 6x7 month calendar grid generation (`chrono::NaiveDate`, leap-year accurate)
//! - Local-timezone day / day-part / hour timestamp bounds
//! - 24-hour activity bucketing & morning/afternoon/evening context narrative synthesis
//! - Zero-plaintext-leakage nightly digest builder citing today's user tags & highlights

use crate::model::{ClipboardItem, ItemType};
use chrono::{Datelike, Local, NaiveDate, TimeZone, Timelike};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Built-in quick tags for marking a day's context in the local calendar.
pub const PRESET_DAY_TAGS: [&str; 5] = ["项目A", "客户X", "bug排查", "发票资料", "重点复盘"];

/// Coarse time-of-day filter inside a selected calendar day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DayPart {
    #[default]
    All,
    /// 00:00 .. 12:00 (including early morning & forenoon)
    Morning,
    /// 12:00 .. 18:00
    Afternoon,
    /// 18:00 .. 24:00
    Evening,
}

impl DayPart {
    pub const ALL: [DayPart; 4] = [
        DayPart::All,
        DayPart::Morning,
        DayPart::Afternoon,
        DayPart::Evening,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            DayPart::All => "全天",
            DayPart::Morning => "上午",
            DayPart::Afternoon => "下午",
            DayPart::Evening => "晚间",
        }
    }

    pub const fn hour_range(self) -> (u8, u8) {
        match self {
            DayPart::All => (0, 24),
            DayPart::Morning => (0, 12),
            DayPart::Afternoon => (12, 18),
            DayPart::Evening => (18, 24),
        }
    }
}

/// One cell in a Monday-first 6x7 (42-cell) month calendar grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthGridCell {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub in_current_month: bool,
    pub is_today: bool,
    pub day_key: String,
}

/// Per-day summary shown as subtle indicators on the month grid and desktop Calendar card.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarDaySummary {
    pub day_key: String,
    pub total_count: usize,
    pub text_count: usize,
    pub image_count: usize,
    pub link_count: usize,
    pub file_count: usize,
    pub favorite_count: usize,
    pub tags: Vec<String>,
}

/// One hour slice (`0..=23`) of clipboard activity within a day.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HourBucket {
    pub hour: u8,
    pub count: usize,
    pub text_count: usize,
    pub image_count: usize,
    pub link_count: usize,
    pub file_count: usize,
}

/// Safe, compact highlight entry for context recall and nightly digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayHighlight {
    pub id: String,
    pub time_hhmm: String,
    pub item_type: ItemType,
    pub snippet: String,
    pub pinned: bool,
    pub favorite: bool,
}

/// Complete local timeline digest for a single calendar day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayContextDigest {
    pub day_key: String,
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub total_count: usize,
    pub text_count: usize,
    pub image_count: usize,
    pub link_count: usize,
    pub file_count: usize,
    pub favorite_count: usize,
    pub pinned_count: usize,
    pub tags: Vec<String>,
    pub hours: Vec<HourBucket>,
    pub peak_hour: Option<u8>,
    pub narrative: String,
    pub highlights: Vec<DayHighlight>,
}

/// Compact nightly review notification payload (zero sensitive plaintext leakage).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NightlyDigestNotification {
    pub day_key: String,
    pub title: String,
    pub body: String,
    pub has_content: bool,
}

/// Canonical `YYYY-MM-DD` key for local calendar days.
pub fn format_day_key(year: i32, month: u32, day: u32) -> String {
    format!("{year:04}-{month:02}-{day:02}")
}

/// Parses `YYYY-MM-DD` into `(year, month, day)`.
pub fn parse_day_key(key: &str) -> Option<(i32, u32, u32)> {
    let mut parts = key.trim().split('-');
    let y = parts.next()?.parse::<i32>().ok()?;
    let m = parts.next()?.parse::<u32>().ok()?;
    let d = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    NaiveDate::from_ymd_opt(y, m, d).map(|dt| (dt.year(), dt.month(), dt.day()))
}

/// Current local wall-clock date `(year, month, day)`.
pub fn today_local_ymd() -> (i32, u32, u32) {
    let now = Local::now().date_naive();
    (now.year(), now.month(), now.day())
}

/// Converts a UTC epoch millisecond timestamp into local `(year, month, day, hour, minute)`.
pub fn local_ymdhm(ts_ms: i64) -> (i32, u32, u32, u8, u8) {
    let dt = Local
        .timestamp_millis_opt(ts_ms)
        .single()
        .unwrap_or_else(Local::now);
    (
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour() as u8,
        dt.minute() as u8,
    )
}

/// Formats a UTC epoch millisecond timestamp as local `HH:MM`.
pub fn format_local_hhmm(ts_ms: i64) -> String {
    let (_, _, _, h, m) = local_ymdhm(ts_ms);
    format!("{h:02}:{m:02}")
}

/// Chinese short weekday label (`周一`..`周日`).
pub fn weekday_cn(year: i32, month: u32, day: u32) -> &'static str {
    let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
        return "";
    };
    match date.weekday().num_days_from_monday() {
        0 => "周一",
        1 => "周二",
        2 => "周三",
        3 => "周四",
        4 => "周五",
        5 => "周六",
        _ => "周日",
    }
}

/// Shifts `(year, month, day)` by `delta_days` (positive or negative).
pub fn shift_day(year: i32, month: u32, day: u32, delta_days: i64) -> (i32, u32, u32) {
    let base = NaiveDate::from_ymd_opt(year, month, day)
        .unwrap_or_else(|| Local::now().date_naive());
    let shifted = base + chrono::Duration::days(delta_days);
    (shifted.year(), shifted.month(), shifted.day())
}

/// Shifts `(year, month)` by `delta_months` (positive or negative).
pub fn shift_month(year: i32, month: u32, delta_months: i32) -> (i32, u32) {
    let total = year * 12 + (month as i32 - 1) + delta_months;
    let next_y = total.div_euclid(12);
    let next_m = (total.rem_euclid(12) + 1) as u32;
    (next_y, next_m)
}

/// Number of calendar days in `(year, month)`.
pub fn days_in_month(year: i32, month: u32) -> u32 {
    let (ny, nm) = shift_month(year, month, 1);
    let start = NaiveDate::from_ymd_opt(year, month, 1).unwrap();
    let end = NaiveDate::from_ymd_opt(ny, nm, 1).unwrap();
    (end - start).num_days().max(28) as u32
}

/// Resolves a local `NaiveDate` midnight to UTC epoch milliseconds cleanly (DST-safe).
fn local_midnight_ms(date: NaiveDate) -> i64 {
    let Some(naive_dt) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Local
        .from_local_datetime(&naive_dt)
        .earliest()
        .or_else(|| Local.from_local_datetime(&naive_dt).latest())
        .map(|dt| dt.timestamp_millis())
        .unwrap_or_else(|| Local::now().timestamp_millis())
}

/// Returns `[start_ms, end_ms)` UTC epoch milliseconds covering the full local calendar day.
pub fn local_day_bounds_ms(year: i32, month: u32, day: u32) -> (i64, i64) {
    let date = NaiveDate::from_ymd_opt(year, month, day)
        .unwrap_or_else(|| Local::now().date_naive());
    let next = date + chrono::Duration::days(1);
    (local_midnight_ms(date), local_midnight_ms(next))
}

/// Returns `[start_ms, end_ms)` UTC epoch milliseconds covering a single local hour `0..=23`.
pub fn local_hour_bounds_ms(year: i32, month: u32, day: u32, hour: u8) -> (i64, i64) {
    let date = NaiveDate::from_ymd_opt(year, month, day)
        .unwrap_or_else(|| Local::now().date_naive());
    let h = (hour as u32).min(23);
    let start = date
        .and_hms_opt(h, 0, 0)
        .and_then(|ndt| {
            Local
                .from_local_datetime(&ndt)
                .earliest()
                .or_else(|| Local.from_local_datetime(&ndt).latest())
        })
        .map(|dt| dt.timestamp_millis())
        .unwrap_or_else(|| local_midnight_ms(date) + (h as i64) * 3_600_000);
    let end = if h < 23 {
        date.and_hms_opt(h + 1, 0, 0)
            .and_then(|ndt| {
                Local
                    .from_local_datetime(&ndt)
                    .earliest()
                    .or_else(|| Local.from_local_datetime(&ndt).latest())
            })
            .map(|dt| dt.timestamp_millis())
            .unwrap_or(start + 3_600_000)
    } else {
        local_midnight_ms(date + chrono::Duration::days(1))
    };
    (start, end.max(start + 1))
}

/// Returns `[start_ms, end_ms)` UTC epoch milliseconds covering a `DayPart` within a local day.
pub fn local_day_part_bounds_ms(year: i32, month: u32, day: u32, part: DayPart) -> (i64, i64) {
    let (h_start, h_end) = part.hour_range();
    if h_start == 0 && h_end == 24 {
        return local_day_bounds_ms(year, month, day);
    }
    let (s, _) = local_hour_bounds_ms(year, month, day, h_start);
    let (_, e) = local_hour_bounds_ms(year, month, day, h_end.saturating_sub(1));
    (s, e)
}

/// Returns `[start_ms, end_ms)` UTC epoch milliseconds covering the full 42-cell month grid
/// (including leading/trailing neighbor-month cells) so the month grid shows indicators everywhere.
pub fn local_month_grid_bounds_ms(year: i32, month: u32) -> (i64, i64, String, String) {
    let cells = build_month_grid(year, month, today_local_ymd());
    let first = &cells[0];
    let last = &cells[cells.len() - 1];
    let (start_ms, _) = local_day_bounds_ms(first.year, first.month, first.day);
    let (_, end_ms) = local_day_bounds_ms(last.year, last.month, last.day);
    (start_ms, end_ms, first.day_key.clone(), last.day_key.clone())
}

/// Generates a Monday-first 6x7 (42-cell) month calendar grid.
pub fn build_month_grid(year: i32, month: u32, today: (i32, u32, u32)) -> Vec<MonthGridCell> {
    let first = NaiveDate::from_ymd_opt(year, month, 1)
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(2026, 1, 1).unwrap());
    let leading = first.weekday().num_days_from_monday() as i64;
    let grid_start = first - chrono::Duration::days(leading);
    let mut cells = Vec::with_capacity(42);
    for i in 0..42i64 {
        let d = grid_start + chrono::Duration::days(i);
        let y = d.year();
        let m = d.month();
        let day = d.day();
        cells.push(MonthGridCell {
            year: y,
            month: m,
            day,
            in_current_month: y == year && m == month,
            is_today: (y, m, day) == today,
            day_key: format_day_key(y, m, day),
        });
    }
    cells
}

/// Builds a concise, human-readable context narrative for a day from its 24-hour buckets.
/// Example: `上午 4条文本、1个链接 · 下午 3张截图、2个文件`
pub fn build_day_narrative(hours: &[HourBucket], total: usize) -> String {
    if total == 0 {
        return "当天暂无剪贴板记录".to_string();
    }
    let periods = [
        ("上午", 0usize..12),
        ("下午", 12usize..18),
        ("晚间", 18usize..24),
    ];
    let mut segs: Vec<String> = Vec::new();
    for (label, range) in periods {
        let mut text = 0usize;
        let mut img = 0usize;
        let mut link = 0usize;
        let mut file = 0usize;
        let mut sum = 0usize;
        for h in range {
            if let Some(b) = hours.get(h) {
                sum += b.count;
                text += b.text_count;
                img += b.image_count;
                link += b.link_count;
                file += b.file_count;
            }
        }
        if sum == 0 {
            continue;
        }
        let mut parts: Vec<String> = Vec::new();
        if text > 0 {
            parts.push(format!("{text}条文本"));
        }
        if img > 0 {
            parts.push(format!("{img}张图"));
        }
        if link > 0 {
            parts.push(format!("{link}个链接"));
        }
        if file > 0 {
            parts.push(format!("{file}个文件"));
        }
        if parts.is_empty() {
            parts.push(format!("{sum}条"));
        }
        segs.push(format!("{label} {}", parts.into_iter().take(2).collect::<Vec<_>>().join("、")));
    }
    if segs.is_empty() {
        format!("共 {total} 条记录")
    } else {
        segs.join(" · ")
    }
}

/// Aggregates raw day items and day tags into a complete [`DayContextDigest`].
pub fn assemble_day_digest(
    year: i32,
    month: u32,
    day: u32,
    items: &[ClipboardItem],
    tags: Vec<String>,
) -> DayContextDigest {
    let mut hours: Vec<HourBucket> = (0u8..24)
        .map(|h| HourBucket {
            hour: h,
            ..Default::default()
        })
        .collect();

    let mut text_count = 0usize;
    let mut image_count = 0usize;
    let mut link_count = 0usize;
    let mut file_count = 0usize;
    let mut favorite_count = 0usize;
    let mut pinned_count = 0usize;

    for it in items {
        let (_, _, _, h, _) = local_ymdhm(it.created_at);
        let b = &mut hours[(h as usize).min(23)];
        b.count += 1;
        match it.item_type {
            ItemType::Text | ItemType::Rich => {
                text_count += 1;
                b.text_count += 1;
            }
            ItemType::Image => {
                image_count += 1;
                b.image_count += 1;
            }
            ItemType::Link => {
                link_count += 1;
                b.link_count += 1;
            }
            ItemType::File => {
                file_count += 1;
                b.file_count += 1;
            }
        }
        if it.favorite {
            favorite_count += 1;
        }
        if it.pinned {
            pinned_count += 1;
        }
    }

    let peak_hour = hours
        .iter()
        .filter(|b| b.count > 0)
        .max_by_key(|b| (b.count, std::cmp::Reverse(b.hour)))
        .map(|b| b.hour);

    // Pick up to 3 non-sensitive highlights: prioritize pinned/favorite/reused items.
    let mut ranked: Vec<&ClipboardItem> = items.iter().filter(|i| !i.sensitive).collect();
    ranked.sort_by(|a, b| {
        let score = |i: &ClipboardItem| -> u32 {
            (if i.pinned { 100 } else { 0 })
                + (if i.favorite { 60 } else { 0 })
                + (i.use_count.min(20) as u32 * 5)
        };
        score(b)
            .cmp(&score(a))
            .then_with(|| b.created_at.cmp(&a.created_at))
    });
    let highlights: Vec<DayHighlight> = ranked
        .into_iter()
        .take(3)
        .map(|it| {
            let short: String = it
                .preview
                .replace(['\r', '\n'], " ")
                .trim()
                .chars()
                .take(32)
                .collect();
            DayHighlight {
                id: it.id.clone(),
                time_hhmm: format_local_hhmm(it.created_at),
                item_type: it.item_type,
                snippet: short,
                pinned: it.pinned,
                favorite: it.favorite,
            }
        })
        .collect();

    let narrative = build_day_narrative(&hours, items.len());
    DayContextDigest {
        day_key: format_day_key(year, month, day),
        year,
        month,
        day,
        total_count: items.len(),
        text_count,
        image_count,
        link_count,
        file_count,
        favorite_count,
        pinned_count,
        tags,
        hours,
        peak_hour,
        narrative,
        highlights,
    }
}

/// Builds a concise, privacy-safe nightly digest notification referencing today's tags & highlights.
pub fn build_nightly_digest_notification(digest: &DayContextDigest) -> NightlyDigestNotification {
    let has_content = digest.total_count > 0 || !digest.tags.is_empty();
    let title = if digest.tags.is_empty() {
        format!("今日复盘 · {}月{}日", digest.month, digest.day)
    } else {
        let tag_str = digest
            .tags
            .iter()
            .take(3)
            .map(|t| format!("#{t}"))
            .collect::<Vec<_>>()
            .join(" ");
        format!("今日复盘 · {tag_str}")
    };

    if !has_content {
        return NightlyDigestNotification {
            day_key: digest.day_key.clone(),
            title,
            body: "今日暂无剪贴板记录，点击打开本地时间轴日历。".to_string(),
            has_content: false,
        };
    }

    let mut segs: Vec<String> = Vec::new();
    if let Some(peak) = digest.peak_hour {
        segs.push(format!("共 {} 条（高峰 {:02}:00）", digest.total_count, peak));
    } else {
        segs.push(format!("共 {} 条", digest.total_count));
    }
    if !digest.narrative.is_empty() && digest.total_count > 0 {
        segs.push(digest.narrative.clone());
    }
    let starred: Vec<String> = digest
        .highlights
        .iter()
        .filter(|h| h.pinned || h.favorite)
        .take(2)
        .map(|h| format!("「{}」", h.snippet))
        .collect();
    if !starred.is_empty() {
        segs.push(format!("重点：{}", starred.join("、")));
    } else if digest.pinned_count + digest.favorite_count == 0 && !digest.tags.is_empty() {
        segs.push("已打日标记，点击回溯今日上下文".to_string());
    }

    NightlyDigestNotification {
        day_key: digest.day_key.clone(),
        title,
        body: segs.join(" · "),
        has_content: true,
    }
}

/// Groups lightweight `(created_at, item_type, favorite)` rows plus `day_tags` into month summaries.
pub fn assemble_month_summaries(
    rows: &[(i64, ItemType, bool)],
    tags_by_day: HashMap<String, Vec<String>>,
) -> HashMap<String, CalendarDaySummary> {
    let mut map: HashMap<String, CalendarDaySummary> = HashMap::new();
    for &(ts_ms, item_type, fav) in rows {
        let (y, m, d, _, _) = local_ymdhm(ts_ms);
        let key = format_day_key(y, m, d);
        let entry = map.entry(key.clone()).or_insert_with(|| CalendarDaySummary {
            day_key: key,
            ..Default::default()
        });
        entry.total_count += 1;
        match item_type {
            ItemType::Text | ItemType::Rich => entry.text_count += 1,
            ItemType::Image => entry.image_count += 1,
            ItemType::Link => entry.link_count += 1,
            ItemType::File => entry.file_count += 1,
        }
        if fav {
            entry.favorite_count += 1;
        }
    }
    for (day_key, tags) in tags_by_day {
        let entry = map
            .entry(day_key.clone())
            .or_insert_with(|| CalendarDaySummary {
                day_key,
                ..Default::default()
            });
        entry.tags = tags;
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_grid_is_monday_first_42_cells_and_handles_leap_february() {
        // 2026-12-01 is Tuesday -> leading Monday is 2026-11-30 (matches reference screenshot!)
        let dec = build_month_grid(2026, 12, (2026, 12, 30));
        assert_eq!(dec.len(), 42);
        assert_eq!((dec[0].year, dec[0].month, dec[0].day), (2026, 11, 30));
        assert!(!dec[0].in_current_month);
        assert_eq!((dec[1].year, dec[1].month, dec[1].day), (2026, 12, 1));
        assert!(dec[1].in_current_month);
        let today_cell = dec.iter().find(|c| c.is_today).expect("today cell");
        assert_eq!(today_cell.day_key, "2026-12-30");

        // Leap year check: 2024-02 has 29 days, 2026-02 has 28 days.
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(shift_month(2026, 12, 1), (2027, 1));
        assert_eq!(shift_month(2026, 1, -1), (2025, 12));
    }

    #[test]
    fn day_narrative_and_nightly_digest_cite_tags_and_exclude_sensitive_plaintext() {
        let (h10_ms, _) = local_hour_bounds_ms(2026, 12, 30, 10);
        let (h15_ms, _) = local_hour_bounds_ms(2026, 12, 30, 15);
        let make = |id: &str, ts: i64, kind: ItemType, prev: &str, fav: bool, sens: bool| {
            ClipboardItem {
                id: id.into(),
                item_type: kind,
                hash: id.into(),
                preview: prev.into(),
                text_ref: None,
                image_ref: None,
                rich_ref: None,
                thumb_ref: None,
                link_url: None,
                link_title: None,
                source_app: Some("Code.exe".into()),
                source_process_path: None,
                window_title: None,
                created_at: ts,
                last_used_at: None,
                use_count: 1,
                pinned: false,
                favorite: fav,
                sensitive: sens,
                size_bytes: 32,
                metadata_json: "{}".into(),
                files: vec![],
            }
        };
        let items = vec![
            make("1", h10_ms + 60_000, ItemType::Text, "客户需求确认清单", true, false),
            make("2", h15_ms + 60_000, ItemType::Image, "图片 1920x1080", false, false),
            make("3", h15_ms + 120_000, ItemType::File, "invoice.pdf", false, false),
            make("4", h15_ms + 180_000, ItemType::Text, "sk-live-secret-12345", true, true),
        ];
        let digest = assemble_day_digest(
            2026,
            12,
            30,
            &items,
            vec!["项目A".into(), "客户X".into()],
        );
        assert_eq!(digest.total_count, 4);
        assert_eq!(digest.peak_hour, Some(15));
        assert!(digest.narrative.contains("上午"));
        assert!(digest.narrative.contains("下午"));
        assert!(digest.highlights.iter().all(|h| !h.snippet.contains("sk-live")));

        let notif = build_nightly_digest_notification(&digest);
        assert!(notif.has_content);
        assert!(notif.title.contains("#项目A"));
        assert!(notif.title.contains("#客户X"));
        assert!(notif.body.contains("客户需求确认清单"));
        assert!(!notif.body.contains("sk-live"));
    }
}
