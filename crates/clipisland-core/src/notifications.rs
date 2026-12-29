use rusqlite::{Connection, OpenFlags};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Windows FILETIME epoch offset relative to Unix epoch (seconds between 1601-01-01 and 1970-01-01).
const FILETIME_UNIX_EPOCH_DIFF_SECS: i64 = 11_644_473_600;
const FILETIME_TICKS_PER_MS: i64 = 10_000;

/// Visual and interaction role of a notification row when duplicate stacking is enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotificationRowRole {
    /// Standalone notification (`repeat_count == 1`).
    #[default]
    Single,
    /// Collapsed group header (`repeat_count > 1`; clicking expands its individual notifications).
    CollapsedGroup,
    /// Expanded group header (`repeat_count > 1`; clicking collapses it back into one stacked row).
    ExpandedGroupHeader,
    /// Individual notification displayed underneath an expanded group header.
    ExpandedGroupChild,
}

/// One captured Windows system notification (or synthetic local test notification).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemNotification {
    /// Positive IDs come from Windows `wpndatabase.db` (`Notification.Id`).
    /// Negative IDs are reserved for synthetic/in-app test notifications.
    pub id: i64,
    /// Raw Windows AUMID / handler primary ID (e.g. `Microsoft.Windows.Explorer`).
    pub app_id: String,
    /// Friendly display name resolved from `HandlerAssets` or AUMID heuristics.
    pub app_name: String,
    /// Primary notification headline (first `<text>` node in toast XML).
    pub title: String,
    /// Secondary notification body (remaining `<text>` nodes joined cleanly).
    pub body: String,
    /// Optional attribution / header title (e.g. workspace or sender group).
    pub attribution: Option<String>,
    /// Auto-extracted 4–8 digit verification / OTP code when present.
    pub otp_code: Option<String>,
    /// Arrival timestamp in Unix epoch milliseconds.
    pub arrived_at_ms: i64,
    /// Whether the user has read this notification inside ClipIsland.
    pub read: bool,
    /// Number of repetitive notifications folded into this stack card (`1` = ungrouped).
    pub repeat_count: usize,
    /// All underlying notification IDs belonging to this card (for group read/dismiss).
    pub grouped_ids: Vec<i64>,
    /// Stacking role for UI rendering and click behavior (expand/collapse vs copy single).
    pub stack_role: NotificationRowRole,
}

impl SystemNotification {
    /// Stable grouping key used to stack repetitive notifications from the same app + topic.
    pub fn dedup_key(&self) -> String {
        let app = self.app_name.trim().to_ascii_lowercase();
        let title = flatten_whitespace(&self.title).to_ascii_lowercase();
        if !title.is_empty() {
            format!("{app}\x1f{title}")
        } else {
            let body = flatten_whitespace(&self.body).to_ascii_lowercase();
            format!("{app}\x1f{body}")
        }
    }

    /// True when clicking this row should toggle expanding/collapsing its folded notifications.
    pub fn is_group_header(&self) -> bool {
        matches!(
            self.stack_role,
            NotificationRowRole::CollapsedGroup | NotificationRowRole::ExpandedGroupHeader
        )
    }

    /// True when this row is an expanded child item underneath an expanded group header.
    pub fn is_group_child(&self) -> bool {
        self.stack_role == NotificationRowRole::ExpandedGroupChild
    }

    /// Returns all IDs represented by this notification card (always non-empty).
    pub fn effective_ids(&self) -> Vec<i64> {
        if self.grouped_ids.is_empty() {
            vec![self.id]
        } else {
            self.grouped_ids.clone()
        }
    }

    /// Text placed on the clipboard when the user clicks to copy the full notification.
    pub fn copyable_text(&self) -> String {
        match (self.title.trim().is_empty(), self.body.trim().is_empty()) {
            (false, false) => format!("{}\n{}", self.title.trim(), self.body.trim()),
            (false, true) => self.title.trim().to_string(),
            (true, false) => self.body.trim().to_string(),
            (true, true) => self.app_name.clone(),
        }
    }

    /// Compact single-line summary for the Dynamic Island Live-Activity banner pill.
    pub fn banner_headline(&self) -> String {
        if self.title.trim().is_empty() {
            self.app_name.clone()
        } else if self.title.eq_ignore_ascii_case(&self.app_name) {
            self.title.clone()
        } else {
            format!("{} · {}", self.app_name, self.title)
        }
    }

    /// Compact single-line secondary preview for the Live-Activity banner pill.
    pub fn banner_subtitle(&self) -> String {
        if let Some(ref otp) = self.otp_code {
            return format!("验证码 {otp} · 点击一键复制");
        }
        let body = flatten_whitespace(&self.body);
        if !body.is_empty() {
            body
        } else if let Some(ref attr) = self.attribution {
            attr.clone()
        } else {
            "点击查看通知详情".to_string()
        }
    }
}

/// Live listener health & telemetry displayed in Settings.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NotificationListenerStatus {
    pub watching: bool,
    pub db_found: bool,
    pub total_synced: usize,
    pub last_error: Option<String>,
}

impl NotificationListenerStatus {
    /// Human-readable one-line status for Island empty states and Settings.
    pub fn summary(&self) -> String {
        if let Some(ref err) = self.last_error {
            format!("监听异常：{err}")
        } else if !self.watching {
            "监听未启动（可在设置中开启）".to_string()
        } else if !self.db_found {
            "正在等待 Windows 通知中心初始化…".to_string()
        } else if self.total_synced > 0 {
            format!("实时监听中（零轮询）· 已同步 {} 条", self.total_synced)
        } else {
            "实时监听中（零轮询）· 等待新系统通知".to_string()
        }
    }
}

/// Converts a Windows 64-bit FILETIME (100ns ticks since 1601-01-01 UTC) to Unix epoch milliseconds.
pub fn filetime_to_unix_ms(filetime: i64) -> i64 {
    if filetime <= 0 {
        return 0;
    }
    let ms_since_1601 = filetime / FILETIME_TICKS_PER_MS;
    ms_since_1601.saturating_sub(FILETIME_UNIX_EPOCH_DIFF_SECS * 1000)
}

/// Parses a Windows Toast Notification XML payload into `(title, body, attribution)`.
pub fn parse_toast_xml(xml: &str) -> (String, String, Option<String>) {
    let header_title = extract_header_title(xml);
    let mut texts: Vec<String> = Vec::new();
    let mut attribution: Option<String> = header_title;

    let bytes = xml.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let Some(open_rel) = find_ascii_tag_start(&xml[i..], "text") else {
            break;
        };
        let tag_start = i + open_rel;
        let Some(gt_rel) = xml[tag_start..].find('>') else {
            break;
        };
        let open_end = tag_start + gt_rel;
        let open_tag = &xml[tag_start..=open_end];
        if open_tag.ends_with("/>") {
            i = open_end + 1;
            continue;
        }
        let content_start = open_end + 1;
        let Some(close_rel) = find_ascii_closing_tag(&xml[content_start..], "text") else {
            break;
        };
        let raw_inner = &xml[content_start..content_start + close_rel];
        let cleaned = flatten_whitespace(&decode_xml_text(raw_inner));
        let is_attribution = open_tag
            .to_ascii_lowercase()
            .contains("placement=\"attribution\"")
            || open_tag
                .to_ascii_lowercase()
                .contains("placement='attribution'");

        if !cleaned.is_empty() {
            if is_attribution {
                if attribution.is_none() {
                    attribution = Some(cleaned);
                }
            } else {
                texts.push(cleaned);
            }
        }
        // Advance past `</text>`
        let after_close = content_start + close_rel;
        i = xml[after_close..]
            .find('>')
            .map(|p| after_close + p + 1)
            .unwrap_or(bytes.len());
    }

    let title = texts.first().cloned().unwrap_or_default();
    let body = if texts.len() > 1 {
        texts[1..].join("\n")
    } else {
        String::new()
    };
    (title, body, attribution)
}

fn find_ascii_tag_start(haystack: &str, tag_name: &str) -> Option<usize> {
    let b = haystack.as_bytes();
    let tb = tag_name.as_bytes();
    let mut i = 0usize;
    while i + 1 + tb.len() < b.len() {
        if b[i] == b'<'
            && b[i + 1..i + 1 + tb.len()].eq_ignore_ascii_case(tb)
            && matches!(b[i + 1 + tb.len()], b'>' | b' ' | b'\t' | b'\r' | b'\n' | b'/')
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn find_ascii_closing_tag(haystack: &str, tag_name: &str) -> Option<usize> {
    let b = haystack.as_bytes();
    let tb = tag_name.as_bytes();
    let mut i = 0usize;
    while i + 2 + tb.len() < b.len() {
        if b[i] == b'<'
            && b[i + 1] == b'/'
            && b[i + 2..i + 2 + tb.len()].eq_ignore_ascii_case(tb)
            && matches!(b[i + 2 + tb.len()], b'>' | b' ' | b'\t' | b'\r' | b'\n')
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn extract_header_title(xml: &str) -> Option<String> {
    let pos = find_ascii_tag_start(xml, "header")?;
    let end = xml[pos..].find('>')?;
    let tag = &xml[pos..=pos + end];
    let lower = tag.to_ascii_lowercase();
    let key_pos = lower.find("title=")?;
    let rest = &tag[key_pos + 6..];
    let quote = rest.as_bytes().first().copied()?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let inner = &rest[1..];
    let close = inner.find(quote as char)?;
    let decoded = flatten_whitespace(&decode_xml_text(&inner[..close]));
    if decoded.is_empty() {
        None
    } else {
        Some(decoded)
    }
}

fn decode_xml_text(raw: &str) -> String {
    let stripped = if let Some(s) = raw.strip_prefix("<![CDATA[") {
        s.strip_suffix("]]>").unwrap_or(s)
    } else {
        raw
    };
    let mut out = String::with_capacity(stripped.len());
    let chars: Vec<char> = stripped.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '&' {
            if let Some(semi_rel) = chars[i + 1..].iter().position(|&c| c == ';') {
                if semi_rel <= 12 {
                    let entity: String = chars[i + 1..i + 1 + semi_rel].iter().collect();
                    let decoded = match entity.as_str() {
                        "amp" => Some('&'),
                        "lt" => Some('<'),
                        "gt" => Some('>'),
                        "quot" => Some('"'),
                        "apos" => Some('\''),
                        s if s.starts_with("#x") || s.starts_with("#X") => {
                            u32::from_str_radix(&s[2..], 16).ok().and_then(char::from_u32)
                        }
                        s if s.starts_with('#') => {
                            s[1..].parse::<u32>().ok().and_then(char::from_u32)
                        }
                        _ => None,
                    };
                    if let Some(ch) = decoded {
                        out.push(ch);
                        i += semi_rel + 2;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn flatten_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Detects a 4–8 digit verification / OTP code when the notification text contains verification
/// keywords (Chinese or English) so ClipIsland can offer 1-click OTP copy.
pub fn extract_otp_code(title: &str, body: &str) -> Option<String> {
    let combined = format!("{title} {body}");
    let lower = combined.to_ascii_lowercase();
    let has_keyword = [
        "验证码",
        "校验码",
        "动态码",
        "安全码",
        "登录码",
        "确认码",
        "取件码",
        "verification code",
        "security code",
        "passcode",
        "one-time",
        "otp",
        "2fa",
        "login code",
        "auth code",
        "code is",
        "code:",
    ]
    .iter()
    .any(|kw| lower.contains(kw));
    if !has_keyword {
        return None;
    }

    // Scan contiguous ASCII digit runs of length 4..=8 that are not part of a date/time/URL/year.
    let chars: Vec<char> = combined.chars().collect();
    let mut i = 0usize;
    let mut best: Option<String> = None;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            let len = i - start;
            if (4..=8).contains(&len) {
                let prev = start.checked_sub(1).map(|p| chars[p]);
                let prev2 = start.checked_sub(2).map(|p| chars[p]);
                let next = chars.get(i).copied();
                let next2 = chars.get(i + 1).copied();
                // Skip dates/times/versions like 2026-12-28, 12/28, 14:30, or 1.2.3,
                // while allowing sentence-ending periods ("904271.") and prefixes ("code:904271").
                let prev_temporal = match prev {
                    Some('-' | '/') => true,
                    Some(':' | '.') => prev2.is_some_and(|c| c.is_ascii_digit()),
                    _ => false,
                };
                let next_temporal = match next {
                    Some('-' | '/') => true,
                    Some(':' | '.') => next2.is_some_and(|c| c.is_ascii_digit()),
                    _ => false,
                };
                let looks_temporal = prev_temporal || next_temporal;
                let run: String = chars[start..i].iter().collect();
                let is_year = len == 4 && (run.starts_with("19") || run.starts_with("20"));
                if !looks_temporal && !is_year {
                    // Prefer 6-digit OTPs immediately; otherwise remember first valid 4-8 digit run.
                    if len == 6 {
                        return Some(run);
                    }
                    if best.is_none() {
                        best = Some(run);
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    best
}

/// Maps a raw Windows AUMID / `NotificationHandler.PrimaryId` (and optional `HandlerAssets` name)
/// to a clean human-readable app label.
pub fn resolve_app_display_name(primary_id: &str, asset_display_name: Option<&str>) -> String {
    if let Some(name) = asset_display_name {
        let trimmed = name.trim();
        if !trimmed.is_empty() && !trimmed.starts_with("ms-resource:") && !trimmed.starts_with('@') {
            return trimmed.to_string();
        }
    }

    let raw = primary_id.trim();
    if raw.is_empty() {
        return "系统通知".to_string();
    }
    let lower = raw.to_ascii_lowercase();
    let known: &[(&str, &str)] = &[
        ("wechat", "微信"),
        ("weixin", "微信"),
        ("wxwork", "企业微信"),
        ("wecom", "企业微信"),
        ("tencent.qq", "QQ"),
        ("qq.exe", "QQ"),
        ("feishu", "飞书"),
        ("lark", "飞书"),
        ("dingtalk", "钉钉"),
        ("telegram", "Telegram"),
        ("discord", "Discord"),
        ("slack", "Slack"),
        ("msteams", "Teams"),
        ("teams", "Teams"),
        ("outlook", "Outlook"),
        ("windowscommunicationsapps", "邮件与日历"),
        ("msedge", "Edge"),
        ("chrome", "Chrome"),
        ("firefox", "Firefox"),
        ("visualstudiocode", "VS Code"),
        ("code.exe", "VS Code"),
        ("sechealthui", "Windows 安全中心"),
        ("windows.systemtoast.security", "Windows 安全中心"),
        ("windows.systemtoast.bth", "蓝牙"),
        ("windows.systemtoast.usb", "USB 设备"),
        ("windows.systemtoast.windowsupdate", "Windows 更新"),
        ("windows.systemtoast", "Windows 系统"),
        ("windows.explorer", "文件资源管理器"),
        ("windows.immersivecontrolpanel", "Windows 设置"),
        ("screenclip", "截图工具"),
        ("screensketch", "截图工具"),
        ("snippingtool", "截图工具"),
        ("clipisland", "布吉岛"),
    ];
    for (needle, friendly) in known {
        if lower.contains(needle) {
            return (*friendly).to_string();
        }
    }

    // Fallback: extract clean leaf segment from paths or reverse-DNS AUMIDs.
    let without_bang = raw.split('!').next().unwrap_or(raw);
    let leaf = without_bang
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(without_bang);
    let leaf = leaf
        .strip_suffix(".exe")
        .or_else(|| leaf.strip_suffix(".EXE"))
        .unwrap_or(leaf);
    // Strip UWP package publisher suffix (`AppName_8wekyb3d8bbwe`)
    let clean = leaf.split('_').next().unwrap_or(leaf);
    let final_seg = clean.rsplit('.').next().unwrap_or(clean).trim();
    if final_seg.is_empty() {
        "系统通知".to_string()
    } else {
        final_seg.to_string()
    }
}

/// Reads recent Toast notifications from a Windows `wpndatabase.db` SQLite store strictly read-only.
///
/// Works on both Windows 10 (1607+) and Windows 11 without package identity or elevation.
pub fn read_wpn_notifications(
    db_path: &Path,
    limit: usize,
) -> std::result::Result<Vec<SystemNotification>, String> {
    if !db_path.exists() {
        return Err(format!("未找到 Windows 通知数据库: {}", db_path.display()));
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(db_path, flags)
        .map_err(|e| format!("无法只读打开通知库: {e}"))?;
    let _ = conn.busy_timeout(std::time::Duration::from_millis(180));
    let _ = conn.execute_batch("PRAGMA query_only = ON;");

    // Optional DisplayName lookup from HandlerAssets (best-effort across Win10/Win11 schema variants)
    let mut handler_names: HashMap<i64, String> = HashMap::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT HandlerId, AssetValue FROM HandlerAssets \
         WHERE LOWER(AssetKey) = 'displayname' AND AssetValue IS NOT NULL",
    ) {
        if let Ok(rows) = stmt.query_map([], |row| {
            let hid: i64 = row.get(0)?;
            let val: String = row.get(1)?;
            Ok((hid, val))
        }) {
            for r in rows.flatten() {
                handler_names.insert(r.0, r.1);
            }
        }
    }

    let sql = "SELECT n.Id, n.HandlerId, n.ArrivalTime, n.Payload, COALESCE(h.PrimaryId, '') \
               FROM Notification n \
               LEFT JOIN NotificationHandler h ON n.HandlerId = h.RecordId \
               WHERE LOWER(COALESCE(n.Type, '')) = 'toast' \
                 AND n.Payload IS NOT NULL \
               ORDER BY n.ArrivalTime DESC, n.Id DESC \
               LIMIT ?1";

    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| format!("查询 Windows 通知表失败: {e}"))?;

    let rows = stmt
        .query_map([limit.clamp(1, 200) as i64], |row| {
            let id: i64 = row.get(0)?;
            let handler_id: i64 = row.get::<_, Option<i64>>(1)?.unwrap_or(0);
            let arrival_ft: i64 = row.get::<_, Option<i64>>(2)?.unwrap_or(0);
            let payload_val = row.get_ref(3)?;
            let payload_str = match payload_val {
                rusqlite::types::ValueRef::Text(bytes) => {
                    String::from_utf8_lossy(bytes).into_owned()
                }
                rusqlite::types::ValueRef::Blob(bytes) => {
                    String::from_utf8_lossy(bytes).into_owned()
                }
                _ => String::new(),
            };
            let primary_id: String = row.get(4)?;
            Ok((id, handler_id, arrival_ft, payload_str, primary_id))
        })
        .map_err(|e| format!("读取 Windows 通知记录失败: {e}"))?;

    let mut out = Vec::new();
    for entry in rows.flatten() {
        let (id, handler_id, arrival_ft, payload, primary_id) = entry;
        let (title, body, attribution) = parse_toast_xml(&payload);
        if title.is_empty() && body.is_empty() {
            continue;
        }
        let asset_name = handler_names.get(&handler_id).map(String::as_str);
        let app_name = resolve_app_display_name(&primary_id, asset_name);
        let otp_code = extract_otp_code(&title, &body);
        out.push(SystemNotification {
            id,
            app_id: primary_id,
            app_name,
            title,
            body,
            attribution,
            otp_code,
            arrived_at_ms: filetime_to_unix_ms(arrival_ft),
            read: false,
            repeat_count: 1,
            grouped_ids: vec![id],
            stack_role: NotificationRowRole::Single,
        });
    }
    Ok(out)
}

/// Stateful in-memory notification feed supporting initial quiet hydration, live new-arrival
/// detection, read/dismiss tracking, synthetic test notifications, and filtering.
#[derive(Debug, Default)]
pub struct NotificationFeed {
    items: Vec<SystemNotification>,
    seen_ids: HashSet<i64>,
    read_ids: HashSet<i64>,
    dismissed_ids: HashSet<i64>,
    high_water_id: i64,
    next_local_id: i64,
    initialized: bool,
    max_items: usize,
}

impl NotificationFeed {
    pub fn new(max_items: usize) -> Self {
        Self {
            items: Vec::new(),
            seen_ids: HashSet::new(),
            read_ids: HashSet::new(),
            dismissed_ids: HashSet::new(),
            high_water_id: 0,
            next_local_id: -1,
            initialized: false,
            max_items: max_items.clamp(20, 200),
        }
    }

    pub fn set_max_items(&mut self, max_items: usize) {
        self.max_items = max_items.clamp(20, 200);
        if self.items.len() > self.max_items {
            self.items.truncate(self.max_items);
        }
    }

    /// Reconciles a fresh snapshot from `wpndatabase.db` and returns genuinely newly arrived
    /// notifications (empty on the very first hydration so startup never floods banners).
    pub fn ingest_wpn_snapshot(&mut self, snapshot: Vec<SystemNotification>) -> Vec<SystemNotification> {
        let mut newly_arrived = Vec::new();
        let initial_pass = !self.initialized;

        for mut item in snapshot {
            if item.id <= 0 {
                continue;
            }
            if self.dismissed_ids.contains(&item.id) {
                self.seen_ids.insert(item.id);
                self.high_water_id = self.high_water_id.max(item.id);
                continue;
            }

            let is_new = !self.seen_ids.contains(&item.id) && item.id > self.high_water_id;
            self.seen_ids.insert(item.id);

            if initial_pass {
                // Hydrate recent notifications as already read so startup doesn't scream unread/banners.
                item.read = true;
                self.read_ids.insert(item.id);
            } else {
                item.read = self.read_ids.contains(&item.id);
            }

            if let Some(existing) = self.items.iter_mut().find(|n| n.id == item.id) {
                let was_read = existing.read;
                *existing = item;
                existing.read = was_read || self.read_ids.contains(&existing.id);
            } else {
                if !initial_pass && is_new {
                    // Suppress duplicate live-banner popups when identical app+title+body arrives within 30s.
                    let is_recent_exact_dup = self.items.iter().any(|prev| {
                        (item.arrived_at_ms - prev.arrived_at_ms).abs() <= 30_000
                            && prev.app_name.eq_ignore_ascii_case(&item.app_name)
                            && prev.title.trim() == item.title.trim()
                            && prev.body.trim() == item.body.trim()
                    });
                    if !is_recent_exact_dup {
                        newly_arrived.push(item.clone());
                    }
                }
                self.items.push(item);
            }
        }

        for n in &self.items {
            if n.id > 0 {
                self.high_water_id = self.high_water_id.max(n.id);
            }
        }
        self.initialized = true;

        self.items
            .sort_by(|a, b| b.arrived_at_ms.cmp(&a.arrived_at_ms).then_with(|| b.id.cmp(&a.id)));
        if self.items.len() > self.max_items {
            self.items.truncate(self.max_items);
        }
        newly_arrived.sort_by(|a, b| a.arrived_at_ms.cmp(&b.arrived_at_ms).then_with(|| a.id.cmp(&b.id)));
        newly_arrived
    }

    /// Inserts a synthetic local notification (e.g. "发送测试通知") and returns it.
    pub fn push_local(
        &mut self,
        app_name: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
        arrived_at_ms: i64,
    ) -> SystemNotification {
        let id = self.next_local_id;
        self.next_local_id -= 1;
        let title_s = title.into();
        let body_s = body.into();
        let otp_code = extract_otp_code(&title_s, &body_s);
        let item = SystemNotification {
            id,
            app_id: "ClipIsland.Local".to_string(),
            app_name: app_name.into(),
            title: title_s,
            body: body_s,
            attribution: Some("布吉岛通知中心".to_string()),
            otp_code,
            arrived_at_ms,
            read: false,
            repeat_count: 1,
            grouped_ids: vec![id],
            stack_role: NotificationRowRole::Single,
        };
        self.items.insert(0, item.clone());
        self.items
            .sort_by(|a, b| b.arrived_at_ms.cmp(&a.arrived_at_ms));
        if self.items.len() > self.max_items {
            self.items.truncate(self.max_items);
        }
        item
    }

    pub fn items(&self) -> &[SystemNotification] {
        &self.items
    }

    pub fn filtered(&self, unread_only: bool, query: &str) -> Vec<SystemNotification> {
        let q = query.trim().to_ascii_lowercase();
        self.items
            .iter()
            .filter(|n| !unread_only || !n.read)
            .filter(|n| {
                if q.is_empty() {
                    true
                } else {
                    n.app_name.to_ascii_lowercase().contains(&q)
                        || n.title.to_ascii_lowercase().contains(&q)
                        || n.body.to_ascii_lowercase().contains(&q)
                        || n.otp_code
                            .as_deref()
                            .map(|c| c.contains(&q))
                            .unwrap_or(false)
                }
            })
            .cloned()
            .collect()
    }

    /// Returns filtered notifications, optionally stacking/collapsing repetitive messages
    /// sharing the same app + topic (`dedup_key`) into a single card with `repeat_count` and
    /// `grouped_ids` pointing to all folded items.
    pub fn filtered_grouped(
        &self,
        unread_only: bool,
        query: &str,
        group_duplicates: bool,
    ) -> Vec<SystemNotification> {
        self.filtered_grouped_with_expanded(unread_only, query, group_duplicates, &HashSet::new())
    }

    /// Returns filtered notifications with duplicate stacking and optional inline expansion for
    /// any group whose `dedup_key()` is present in `expanded_keys`.
    pub fn filtered_grouped_with_expanded(
        &self,
        unread_only: bool,
        query: &str,
        group_duplicates: bool,
        expanded_keys: &HashSet<String>,
    ) -> Vec<SystemNotification> {
        let raw = self.filtered(unread_only, query);
        if !group_duplicates {
            return raw
                .into_iter()
                .map(|mut n| {
                    n.repeat_count = 1;
                    n.grouped_ids = vec![n.id];
                    n.stack_role = NotificationRowRole::Single;
                    n
                })
                .collect();
        }
        let mut groups: Vec<(String, Vec<SystemNotification>)> = Vec::new();
        let mut index_by_key: HashMap<String, usize> = HashMap::new();
        for item in raw {
            let key = item.dedup_key();
            if let Some(&idx) = index_by_key.get(&key) {
                groups[idx].1.push(item);
            } else {
                let idx = groups.len();
                index_by_key.insert(key.clone(), idx);
                groups.push((key, vec![item]));
            }
        }

        let mut out: Vec<SystemNotification> = Vec::with_capacity(groups.len());
        for (key, members) in groups {
            if members.len() <= 1 {
                if let Some(mut single) = members.into_iter().next() {
                    single.repeat_count = 1;
                    single.grouped_ids = vec![single.id];
                    single.stack_role = NotificationRowRole::Single;
                    out.push(single);
                }
                continue;
            }
            let is_expanded = expanded_keys.contains(&key);
            let mut header = members[0].clone();
            header.repeat_count = members.len();
            header.grouped_ids = members.iter().map(|m| m.id).collect();
            header.read = members.iter().all(|m| m.read);
            if header.otp_code.is_none() {
                header.otp_code = members.iter().find_map(|m| m.otp_code.clone());
            }
            header.stack_role = if is_expanded {
                NotificationRowRole::ExpandedGroupHeader
            } else {
                NotificationRowRole::CollapsedGroup
            };
            out.push(header);
            if is_expanded {
                for mut child in members {
                    child.repeat_count = 1;
                    child.grouped_ids = vec![child.id];
                    child.stack_role = NotificationRowRole::ExpandedGroupChild;
                    out.push(child);
                }
            }
        }
        out
    }

    pub fn unread_count(&self) -> usize {
        self.items.iter().filter(|n| !n.read).count()
    }

    pub fn mark_read(&mut self, id: i64) -> bool {
        self.read_ids.insert(id);
        if let Some(item) = self.items.iter_mut().find(|n| n.id == id) {
            if !item.read {
                item.read = true;
                return true;
            }
        }
        false
    }

    pub fn mark_read_ids(&mut self, ids: &[i64]) -> bool {
        let mut changed = false;
        for &id in ids {
            if self.mark_read(id) {
                changed = true;
            }
        }
        changed
    }

    pub fn mark_all_read(&mut self) -> bool {
        let mut changed = false;
        for item in &mut self.items {
            self.read_ids.insert(item.id);
            if !item.read {
                item.read = true;
                changed = true;
            }
        }
        changed
    }

    pub fn dismiss(&mut self, id: i64) -> bool {
        self.dismissed_ids.insert(id);
        let before = self.items.len();
        self.items.retain(|n| n.id != id);
        self.items.len() != before
    }

    pub fn dismiss_ids(&mut self, ids: &[i64]) -> bool {
        if ids.is_empty() {
            return false;
        }
        let mut removed = false;
        for &id in ids {
            self.dismissed_ids.insert(id);
            let before = self.items.len();
            self.items.retain(|n| n.id != id);
            if self.items.len() != before {
                removed = true;
            }
        }
        removed
    }

    pub fn clear_all(&mut self) -> bool {
        if self.items.is_empty() {
            return false;
        }
        for item in &self.items {
            self.dismissed_ids.insert(item.id);
        }
        self.items.clear();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn parses_toast_xml_entities_cdata_and_attribution() {
        let xml = r#"<toast>
            <header id="ws" title="产品研发群" />
            <visual>
                <binding template="ToastGeneric">
                    <text>张三 &amp; 李四</text>
                    <text><![CDATA[你的登录验证码是 482916，5分钟内有效]]></text>
                    <text placement="attribution">来自微信</text>
                </binding>
            </visual>
        </toast>"#;
        let (title, body, attr) = parse_toast_xml(xml);
        assert_eq!(title, "张三 & 李四");
        assert_eq!(body, "你的登录验证码是 482916，5分钟内有效");
        assert_eq!(attr.as_deref(), Some("产品研发群"));
        assert_eq!(extract_otp_code(&title, &body).as_deref(), Some("482916"));
    }

    #[test]
    fn otp_extractor_ignores_plain_dates_and_non_verification_numbers() {
        assert_eq!(extract_otp_code("会议提醒", "2026-12-28 14:30 开会"), None);
        assert_eq!(
            extract_otp_code("GitHub", "Your security code is 904271."),
            Some("904271".to_string())
        );
    }

    #[test]
    fn reads_simulated_wpndatabase_and_tracks_new_arrivals() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("wpndatabase.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE NotificationHandler (RecordId INTEGER PRIMARY KEY, PrimaryId TEXT);
             CREATE TABLE HandlerAssets (HandlerId INTEGER, AssetKey TEXT, AssetValue TEXT);
             CREATE TABLE Notification (
                 Id INTEGER PRIMARY KEY,
                 HandlerId INTEGER,
                 Type TEXT,
                 Payload BLOB,
                 ArrivalTime INTEGER
             );
             INSERT INTO NotificationHandler VALUES (1, 'Tencent.WeChat');
             INSERT INTO NotificationHandler VALUES (2, 'Microsoft.Windows.SecHealthUI');
             INSERT INTO HandlerAssets VALUES (1, 'DisplayName', '微信');
             INSERT INTO Notification VALUES (
                 10, 1, 'toast',
                 '<toast><visual><binding><text>小明</text><text>晚上一起吃饭吗？</text></binding></visual></toast>',
                 134100000000000000
             );
             INSERT INTO Notification VALUES (
                 11, 2, 'tile',
                 '<tile><visual><binding><text>ignore tile</text></binding></visual></tile>',
                 134100000010000000
             );",
        )
        .unwrap();

        let snap1 = read_wpn_notifications(&db_path, 50).unwrap();
        assert_eq!(snap1.len(), 1);
        assert_eq!(snap1[0].app_name, "微信");
        assert_eq!(snap1[0].title, "小明");
        assert_eq!(snap1[0].body, "晚上一起吃饭吗？");
        assert!(snap1[0].arrived_at_ms > 0);

        let mut feed = NotificationFeed::new(50);
        // Initial hydration loads quietly without triggering live banners
        let arrived1 = feed.ingest_wpn_snapshot(snap1);
        assert!(arrived1.is_empty());
        assert_eq!(feed.items().len(), 1);
        assert_eq!(feed.unread_count(), 0);

        // Insert a fresh toast notification and ingest again
        conn.execute(
            "INSERT INTO Notification VALUES (
                12, 1, 'toast',
                '<toast><visual><binding><text>银行短信</text><text>您的验证码为 739204，请勿泄露</text></binding></visual></toast>',
                134100000020000000
            )",
            [],
        )
        .unwrap();
        let snap2 = read_wpn_notifications(&db_path, 50).unwrap();
        let arrived2 = feed.ingest_wpn_snapshot(snap2);
        assert_eq!(arrived2.len(), 1);
        assert_eq!(arrived2[0].id, 12);
        assert_eq!(arrived2[0].otp_code.as_deref(), Some("739204"));
        assert_eq!(feed.unread_count(), 1);

        // Dismissing keeps it gone on subsequent syncs
        assert!(feed.dismiss(12));
        let snap3 = read_wpn_notifications(&db_path, 50).unwrap();
        assert!(feed.ingest_wpn_snapshot(snap3).is_empty());
        assert_eq!(feed.items().len(), 1);
    }

    #[test]
    fn collapses_repetitive_notifications_and_dismisses_group() {
        let mut feed = NotificationFeed::new(60);
        feed.push_local("微信", "工作群", "收到 1", 1_000);
        feed.push_local("微信", "工作群", "收到 2", 2_000);
        feed.push_local("微信", "工作群", "最新消息 3", 3_000);
        feed.push_local("飞书", "项目通知", "构建成功", 2_500);

        // Ungrouped preserves all 4 items
        assert_eq!(feed.filtered_grouped(false, "", false).len(), 4);

        // Grouped collapses the 3 WeChat "工作群" notifications into 1 stacked card
        let grouped = feed.filtered_grouped(false, "", true);
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0].app_name, "微信");
        assert_eq!(grouped[0].body, "最新消息 3");
        assert_eq!(grouped[0].repeat_count, 3);
        assert_eq!(grouped[0].grouped_ids.len(), 3);
        assert!(!grouped[0].read);

        // Marking the grouped card read marks all 3 underlying notifications read
        assert!(feed.mark_read_ids(&grouped[0].grouped_ids));
        assert_eq!(feed.unread_count(), 1);

        // Dismissing the grouped card removes all 3 underlying notifications
        assert!(feed.dismiss_ids(&grouped[0].grouped_ids));
        assert_eq!(feed.items().len(), 1);
        assert_eq!(feed.items()[0].app_name, "飞书");
    }

    #[test]
    fn expands_and_collapses_grouped_notifications_and_dismisses_single_child() {
        let mut feed = NotificationFeed::new(60);
        feed.push_local("Antigravity", "", "Agent finished: task 1", 1_000);
        feed.push_local("Antigravity", "", "Agent finished: task 2", 2_000);
        feed.push_local("Antigravity", "任务完成", "读一下 介绍", 3_000);
        feed.push_local("Antigravity", "任务完成", "帮我整理个制作思路", 4_000);
        feed.push_local("Antigravity", "任务完成", "UI 还要再优化一下", 5_000);
        feed.push_local("飞书", "项目通知", "构建成功", 3_500);

        let collapsed = feed.filtered_grouped(false, "", true);
        assert_eq!(collapsed[0].stack_role, NotificationRowRole::CollapsedGroup);
        assert_eq!(collapsed[0].repeat_count, 3);
        let group_key = collapsed[0].dedup_key();

        let mut expanded = HashSet::new();
        expanded.insert(group_key.clone());
        let rows = feed.filtered_grouped_with_expanded(false, "", true, &expanded);
        assert_eq!(rows[0].stack_role, NotificationRowRole::ExpandedGroupHeader);
        assert_eq!(rows[0].repeat_count, 3);
        assert_eq!(rows[1].stack_role, NotificationRowRole::ExpandedGroupChild);
        assert_eq!(rows[1].body, "UI 还要再优化一下");
        assert_eq!(rows[1].grouped_ids.len(), 1);
        assert_eq!(rows[2].stack_role, NotificationRowRole::ExpandedGroupChild);
        assert_eq!(rows[2].body, "帮我整理个制作思路");
        assert_eq!(rows[3].stack_role, NotificationRowRole::ExpandedGroupChild);
        assert_eq!(rows[3].body, "读一下 介绍");

        // Marking a single child read only marks that one child read
        assert!(feed.mark_read_ids(&rows[1].effective_ids()));
        let rows_after_read = feed.filtered_grouped_with_expanded(false, "", true, &expanded);
        assert!(rows_after_read[1].read);
        assert!(!rows_after_read[2].read);
        assert!(!rows_after_read[0].read, "header stays unread while sibling children are unread");

        // Dismissing a single child shrinks group from 3 -> 2
        assert!(feed.dismiss_ids(&rows[1].effective_ids()));
        let rows_two = feed.filtered_grouped_with_expanded(false, "", true, &expanded);
        assert_eq!(rows_two[0].stack_role, NotificationRowRole::ExpandedGroupHeader);
        assert_eq!(rows_two[0].repeat_count, 2);

        // Dismissing one more leaves a standalone Single item (no redundant group header)
        assert!(feed.dismiss_ids(&rows_two[1].effective_ids()));
        let rows_one = feed.filtered_grouped_with_expanded(false, "", true, &expanded);
        let remaining = rows_one.iter().find(|r| r.title == "任务完成").unwrap();
        assert_eq!(remaining.stack_role, NotificationRowRole::Single);
        assert_eq!(remaining.repeat_count, 1);
    }
}
