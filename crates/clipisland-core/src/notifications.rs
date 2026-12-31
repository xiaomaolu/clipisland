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

/// Delivery channel through which a notification entered ClipIsland.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotificationChannel {
    /// Persisted Windows Notification Center record (`wpndatabase.db`).
    #[default]
    WpnToast,
    /// Real-time ephemeral Toast / alert popup captured via WinEvent + UI Automation.
    LiveToast,
    /// Native Win32 `HSHELL_FLASH` taskbar attention request (e.g. WeChat PC, QQ, desktop IMs).
    ShellAttention,
    /// Synthetic in-app test notification.
    LocalTest,
}

/// One captured Windows system notification, live toast banner, or IM taskbar attention alert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemNotification {
    /// Positive IDs come from Windows `wpndatabase.db` (`Notification.Id`).
    /// Negative IDs are assigned to live UIA toasts, shell attention alerts, and local test items.
    pub id: i64,
    /// Raw Windows AUMID, executable path, or handler primary ID.
    pub app_id: String,
    /// Friendly display name resolved from `HandlerAssets`, process path, or AUMID heuristics.
    pub app_name: String,
    /// Primary notification headline (first `<text>` node or conversation summary).
    pub title: String,
    /// Secondary notification body (remaining `<text>` nodes or action prompt).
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
    /// Stacking role for UI rendering and click behavior (expand/collapse vs copy/activate).
    pub stack_role: NotificationRowRole,
    /// Ingestion channel (`WpnToast`, `LiveToast`, `ShellAttention`, `LocalTest`).
    pub channel: NotificationChannel,
    /// Optional Win32 `HWND` (`isize`) of the flashing/alerting source window for 1-click activation.
    pub source_hwnd: isize,
    /// Optional Win32 process ID of the source application.
    pub source_pid: u32,
    /// Optional full executable path of the source application.
    pub source_exe: Option<String>,
}

impl SystemNotification {
    /// True when this notification originates from desktop WeChat (`WeChat.exe` / `Weixin.exe`),
    /// excluding Enterprise WeCom (`WXWork`).
    pub fn is_wechat_family(&self) -> bool {
        if self.app_name == "微信" {
            return true;
        }
        let check = |s: &str| {
            let l = s.to_ascii_lowercase();
            !l.contains("wxwork")
                && !l.contains("wecom")
                && (l.contains("weixin") || l.contains("wechat"))
        };
        check(&self.app_id) || self.source_exe.as_deref().is_some_and(check)
    }

    /// True when clicking this notification (when no OTP is being copied) should activate/open
    /// the originating desktop application window instead of copying placeholder text.
    pub fn can_activate_source(&self) -> bool {
        self.channel == NotificationChannel::ShellAttention
            || self.source_hwnd != 0
            || self.is_wechat_family()
    }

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

    /// Text placed on the clipboard when the user explicitly copies the notification.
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
        if self.channel == NotificationChannel::ShellAttention {
            let body = flatten_whitespace(&self.body);
            if !body.is_empty() {
                return body;
            }
            return format!("点击直接打开{}", self.app_name);
        }
        let body = flatten_whitespace(&self.body);
        if !body.is_empty() {
            body
        } else if let Some(ref attr) = self.attribution {
            attr.clone()
        } else if self.can_activate_source() {
            format!("点击打开{}", self.app_name)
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
    pub shell_hook_active: bool,
    pub live_uia_active: bool,
    pub total_synced: usize,
    pub last_error: Option<String>,
}

impl NotificationListenerStatus {
    /// Human-readable one-line status for Island empty states and Settings.
    pub fn summary(&self) -> String {
        if !self.watching && !self.shell_hook_active && !self.live_uia_active {
            if let Some(ref err) = self.last_error {
                return format!("监听异常：{err}");
            }
            return "监听未启动（可在设置中开启）".to_string();
        }
        let mut channels = Vec::with_capacity(3);
        if self.watching && self.db_found {
            channels.push("通知中心");
        }
        if self.live_uia_active {
            channels.push("实时横幅");
        }
        if self.shell_hook_active {
            channels.push("微信/IM提醒");
        }
        let ch_str = if channels.is_empty() {
            "等待通知源初始化…".to_string()
        } else {
            format!("多渠道监听中（{}）", channels.join(" + "))
        };
        if self.total_synced > 0 {
            format!("{ch_str} · 已同步 {} 条", self.total_synced)
        } else if let Some(ref err) = self.last_error {
            format!("{ch_str} · {err}")
        } else {
            ch_str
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

/// Maps a raw Windows AUMID, executable path, or `NotificationHandler.PrimaryId`
/// (and optional `HandlerAssets` name) to a clean human-readable app label.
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
    // Match specific enterprise variants before generic substring matches (e.g. wxwork before weixin).
    let known: &[(&str, &str)] = &[
        ("wxwork", "企业微信"),
        ("wecom", "企业微信"),
        ("wechat", "微信"),
        ("weixin", "微信"),
        ("qqnt", "QQ"),
        ("tencent.qq", "QQ"),
        ("qq.exe", "QQ"),
        ("\\qq\\", "QQ"),
        ("tim.exe", "TIM"),
        ("feishu", "飞书"),
        ("lark", "飞书"),
        ("dingtalk", "钉钉"),
        ("aliim", "阿里旺旺"),
        ("qianniu", "千牛"),
        ("telegram", "Telegram"),
        ("whatsapp", "WhatsApp"),
        ("discord", "Discord"),
        ("slack", "Slack"),
        ("msteams", "Teams"),
        ("teams", "Teams"),
        ("foxmail", "Foxmail"),
        ("thunderbird", "Thunderbird"),
        ("outlook", "Outlook"),
        ("windowscommunicationsapps", "邮件与日历"),
        ("msedge", "Edge"),
        ("chrome", "Chrome"),
        ("firefox", "Firefox"),
        ("cursor.exe", "Cursor"),
        ("windsurf", "Windsurf"),
        ("antigravity", "Antigravity"),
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

/// Returns true for OS shell chrome / self processes whose taskbar flashes should not be surfaced
/// as user notifications.
pub fn should_ignore_shell_flash_exe(exe_or_id: &str) -> bool {
    let leaf = exe_or_id
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(exe_or_id)
        .trim()
        .to_ascii_lowercase();
    matches!(
        leaf.as_str(),
        ""
            | "explorer.exe"
            | "shellexperiencehost.exe"
            | "searchhost.exe"
            | "startmenuexperiencehost.exe"
            | "textinputhost.exe"
            | "lockapp.exe"
            | "dwm.exe"
            | "taskmgr.exe"
            | "clipisland.exe"
    )
}

/// Extracts a clean `(headline, body)` pair from a flashing application's window title.
///
/// Handles apps like WeChat (`"微信"` -> generic reminder) as well as apps that embed conversation
/// names or unread counts in their title bar (e.g. `"产品研发群 (3) - 企业微信"`, `"Telegram (5)"`).
pub fn parse_window_attention_summary(app_name: &str, window_title: &str) -> (String, String) {
    let t = flatten_whitespace(window_title);
    let lower = t.to_ascii_lowercase();
    let is_internal_chrome = t.is_empty()
        || t.eq_ignore_ascii_case(app_name)
        || matches!(
            lower.as_str(),
            "wechat"
                | "weixin"
                | "qq"
                | "msctfime ui"
                | "default ime"
                | "trayicon"
                | "gdi+ window"
        );
    let open_hint = format!("点击直接打开{}", app_name);
    if is_internal_chrome {
        return ("收到新消息提醒".to_string(), open_hint);
    }

    // Strip redundant trailing " - AppName" or " — AppName"
    let mut cleaned = t.as_str();
    for sep in [" - ", " — ", " – ", " | "] {
        let suffix = format!("{sep}{app_name}");
        if cleaned.len() > suffix.len() {
            let cut = cleaned.len() - suffix.len();
            // Window titles are arbitrary UTF-8 (Explorer can include U+200B). Never slice by
            // byte length without first proving the cut is on a character boundary.
            if cleaned.is_char_boundary(cut) && cleaned[cut..].eq_ignore_ascii_case(&suffix) {
                cleaned = cleaned[..cut].trim();
                break;
            }
        }
    }
    // Also strip leading app name if remaining is pure unread badge like "Telegram (5)" -> "(5)"
    if let Some(rest) = cleaned.strip_prefix(app_name) {
        let rest = rest.trim();
        if rest.starts_with('(') || rest.starts_with('（') || rest.starts_with('[') {
            return (format!("收到新消息 {rest}"), open_hint);
        }
    }
    if cleaned.is_empty() || cleaned.eq_ignore_ascii_case(app_name) {
        ("收到新消息提醒".to_string(), open_hint)
    } else {
        (cleaned.to_string(), open_hint)
    }
}

/// Decodes a `wpndatabase.db` `Payload` column supporting UTF-8, UTF-8 BOM, UTF-16LE (with or
/// without BOM), and UTF-16BE BOM.
pub fn decode_payload_bytes(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest)
            .trim_matches('\0')
            .to_string();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units)
            .trim_matches('\0')
            .to_string();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units)
            .trim_matches('\0')
            .to_string();
    }
    // Heuristic BOM-less UTF-16LE XML (e.g. `<\0t\0o\0a\0s\0t\0`)
    if bytes.len() >= 8
        && bytes.len() % 2 == 0
        && bytes[1] == 0
        && bytes[3] == 0
        && matches!(bytes[0], b'<' | b' ' | b'\t' | b'\r' | b'\n')
    {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units)
            .trim_matches('\0')
            .to_string();
    }
    String::from_utf8_lossy(bytes)
        .trim_matches('\0')
        .to_string()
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
               WHERE LOWER(COALESCE(n.Type, '')) IN ('toast', 'toastnotification') \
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
                rusqlite::types::ValueRef::Text(bytes) => decode_payload_bytes(bytes),
                rusqlite::types::ValueRef::Blob(bytes) => decode_payload_bytes(bytes),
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
            channel: NotificationChannel::WpnToast,
            source_hwnd: 0,
            source_pid: 0,
            source_exe: None,
        });
    }
    Ok(out)
}

fn content_matches_cross_channel(a: &SystemNotification, b: &SystemNotification) -> bool {
    if (a.arrived_at_ms - b.arrived_at_ms).abs() > 45_000 {
        return false;
    }
    let at = flatten_whitespace(&a.title);
    let bt = flatten_whitespace(&b.title);
    let ab = flatten_whitespace(&a.body);
    let bb = flatten_whitespace(&b.body);
    if at == bt && ab == bb && !at.is_empty() {
        return a.app_name.eq_ignore_ascii_case(&b.app_name)
            || a.app_name == "系统通知"
            || b.app_name == "系统通知";
    }
    // Live UIA toast may include app header as first text line: `[app, title, body]` vs WPN `(title, body)`.
    let a_joined = flatten_whitespace(&format!("{} {}", a.title, a.body));
    let b_joined = flatten_whitespace(&format!("{} {}", b.title, b.body));
    !a_joined.is_empty()
        && a_joined == b_joined
        && (a.app_name.eq_ignore_ascii_case(&b.app_name)
            || a.app_name == "系统通知"
            || b.app_name == "系统通知")
}

/// Stateful in-memory notification feed supporting multi-channel fusion (`wpndatabase.db`,
/// live ephemeral UIA toast popups, and Win32 `HSHELL_FLASH` IM attention alerts), read/dismiss
/// tracking, foreground auto-read, and duplicate stacking.
#[derive(Debug, Default)]
pub struct NotificationFeed {
    items: Vec<SystemNotification>,
    /// Tracks `(id, arrived_at_ms)` of rows currently/previously observed in `wpndatabase.db`
    /// so row-ID reuse after clearing Windows Action Center never suppresses new notifications.
    seen_wpn: HashMap<i64, i64>,
    read_ids: HashSet<i64>,
    dismissed_wpn: HashMap<i64, i64>,
    high_water_id: i64,
    high_water_arrival_ms: i64,
    next_local_id: i64,
    initialized: bool,
    max_items: usize,
    /// Distinct friendly app names seen across all notification channels (even if currently muted),
    /// ordered most-recently-seen first so Settings always lets the user toggle any discovered app.
    seen_apps: Vec<String>,
}

impl NotificationFeed {
    pub fn new(max_items: usize) -> Self {
        Self {
            items: Vec::new(),
            seen_wpn: HashMap::new(),
            read_ids: HashSet::new(),
            dismissed_wpn: HashMap::new(),
            high_water_id: 0,
            high_water_arrival_ms: 0,
            next_local_id: -1,
            initialized: false,
            max_items: max_items.clamp(20, 200),
            seen_apps: Vec::new(),
        }
    }

    /// Records a discovered app name so it appears in the per-app Settings filter even when muted.
    pub fn record_seen_app(&mut self, app_name: &str) -> bool {
        let t = app_name.trim();
        if t.is_empty() || t == "布吉岛" || t == "布吉岛 · 日历复盘" {
            return false;
        }
        if let Some(pos) = self
            .seen_apps
            .iter()
            .position(|a| a.eq_ignore_ascii_case(t))
        {
            if pos > 0 {
                let existing = self.seen_apps.remove(pos);
                self.seen_apps.insert(0, existing);
                return true;
            }
            return false;
        }
        self.seen_apps.insert(0, t.to_string());
        if self.seen_apps.len() > 48 {
            self.seen_apps.truncate(48);
        }
        true
    }

    pub fn seen_apps(&self) -> &[String] {
        &self.seen_apps
    }

    /// Removes existing feed entries belonging to apps disallowed by the updated filter.
    /// Returns true if any item was removed.
    pub fn prune_disallowed_apps(&mut self, is_allowed: impl Fn(&str) -> bool) -> bool {
        let before = self.items.len();
        self.items.retain(|n| is_allowed(&n.app_name));
        self.items.len() != before
    }

    pub fn set_max_items(&mut self, max_items: usize) {
        self.max_items = max_items.clamp(20, 200);
        if self.items.len() > self.max_items {
            self.items.truncate(self.max_items);
        }
    }

    fn sort_and_trim(&mut self) {
        self.items
            .sort_by(|a, b| b.arrived_at_ms.cmp(&a.arrived_at_ms).then_with(|| b.id.cmp(&a.id)));
        if self.items.len() > self.max_items {
            self.items.truncate(self.max_items);
        }
    }

    /// Reconciles a fresh snapshot from `wpndatabase.db` and returns genuinely newly arrived
    /// notifications (empty on the very first hydration so startup never floods banners).
    pub fn ingest_wpn_snapshot(&mut self, snapshot: Vec<SystemNotification>) -> Vec<SystemNotification> {
        let mut newly_arrived = Vec::new();
        let initial_pass = !self.initialized;

        // Detect if Windows Action Center was cleared (snapshot is empty or its max ID dropped).
        let snap_max_id = snapshot.iter().map(|i| i.id).max().unwrap_or(0);
        if !initial_pass && snap_max_id < self.high_water_id {
            let live_ids: HashSet<i64> = snapshot.iter().map(|i| i.id).collect();
            self.seen_wpn.retain(|id, _| live_ids.contains(id));
            self.high_water_id = snap_max_id;
        }

        for mut item in snapshot {
            if item.id <= 0 {
                continue;
            }
            item.channel = NotificationChannel::WpnToast;

            // Only treat as dismissed if the exact same `(id, arrived_at_ms)` was dismissed
            // (so a reused row ID with a newer ArrivalTime is never mistakenly dropped).
            if let Some(&dismissed_ts) = self.dismissed_wpn.get(&item.id) {
                if dismissed_ts == item.arrived_at_ms || item.arrived_at_ms == 0 {
                    self.seen_wpn.insert(item.id, item.arrived_at_ms);
                    self.high_water_id = self.high_water_id.max(item.id);
                    self.high_water_arrival_ms = self.high_water_arrival_ms.max(item.arrived_at_ms);
                    continue;
                }
                self.dismissed_wpn.remove(&item.id);
                self.read_ids.remove(&item.id);
            }

            let previously_seen_same = self
                .seen_wpn
                .get(&item.id)
                .is_some_and(|&prev_ts| prev_ts == item.arrived_at_ms);
            let is_new = !previously_seen_same
                && (item.id > self.high_water_id
                    || (item.arrived_at_ms > 0 && item.arrived_at_ms > self.high_water_arrival_ms));
            self.seen_wpn.insert(item.id, item.arrived_at_ms);

            if initial_pass {
                item.read = true;
                self.read_ids.insert(item.id);
            } else if previously_seen_same {
                item.read = self.read_ids.contains(&item.id);
            } else {
                // Brand new or reused ID with newer timestamp starts unread
                self.read_ids.remove(&item.id);
                item.read = false;
            }

            if let Some(existing) = self.items.iter_mut().find(|n| n.id == item.id) {
                let was_read = if previously_seen_same {
                    existing.read || self.read_ids.contains(&existing.id)
                } else {
                    false
                };
                *existing = item.clone();
                existing.read = was_read;
                if !initial_pass && is_new {
                    newly_arrived.push(item);
                }
                continue;
            }

            // Cross-channel fusion 1: if LiveToast already captured this exact toast within 45s,
            // upgrade it in-place to the canonical WPN row without popping a second banner!
            if let Some(live_slot) = self.items.iter_mut().find(|prev| {
                prev.channel == NotificationChannel::LiveToast
                    && content_matches_cross_channel(prev, &item)
            }) {
                let was_read = live_slot.read;
                let prev_hwnd = live_slot.source_hwnd;
                let prev_pid = live_slot.source_pid;
                let prev_exe = live_slot.source_exe.take();
                if was_read {
                    self.read_ids.insert(item.id);
                }
                item.read = was_read;
                item.source_hwnd = prev_hwnd;
                item.source_pid = prev_pid;
                item.source_exe = prev_exe;
                *live_slot = item;
                continue;
            }

            // Cross-channel fusion 2: if a generic ShellAttention flash from the same app arrived
            // within 4s right before this rich WPN toast, replace the generic flash row with rich text!
            if let Some(flash_idx) = self.items.iter().position(|prev| {
                prev.channel == NotificationChannel::ShellAttention
                    && prev.app_name.eq_ignore_ascii_case(&item.app_name)
                    && (item.arrived_at_ms - prev.arrived_at_ms).abs() <= 4_000
            }) {
                let prev = &self.items[flash_idx];
                item.source_hwnd = prev.source_hwnd;
                item.source_pid = prev.source_pid;
                item.source_exe = prev.source_exe.clone();
                self.items.remove(flash_idx);
            }

            if !initial_pass && is_new {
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

        for n in &self.items {
            if n.id > 0 {
                self.high_water_id = self.high_water_id.max(n.id);
                self.high_water_arrival_ms = self.high_water_arrival_ms.max(n.arrived_at_ms);
            }
        }
        self.initialized = true;

        self.sort_and_trim();
        newly_arrived
            .sort_by(|a, b| a.arrived_at_ms.cmp(&b.arrived_at_ms).then_with(|| a.id.cmp(&b.id)));
        newly_arrived
    }

    /// Ingests an ephemeral live Toast / alert popup captured via WinEvent + UI Automation.
    /// Returns `Some(item)` when genuinely new (not already ingested via `wpndatabase.db` or UIA).
    #[allow(clippy::too_many_arguments)]
    pub fn ingest_live_toast(
        &mut self,
        app_id: impl Into<String>,
        app_name: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
        attribution: Option<String>,
        arrived_at_ms: i64,
        source_hwnd: isize,
        source_pid: u32,
        source_exe: Option<String>,
    ) -> Option<SystemNotification> {
        let title_s = flatten_whitespace(&title.into());
        let body_s = flatten_whitespace(&body.into());
        if title_s.is_empty() && body_s.is_empty() {
            return None;
        }
        let app_name_s = app_name.into();
        let otp_code = extract_otp_code(&title_s, &body_s);
        let id = self.next_local_id;
        let mut candidate = SystemNotification {
            id,
            app_id: app_id.into(),
            app_name: app_name_s,
            title: title_s,
            body: body_s,
            attribution,
            otp_code,
            arrived_at_ms,
            read: false,
            repeat_count: 1,
            grouped_ids: vec![id],
            stack_role: NotificationRowRole::Single,
            channel: NotificationChannel::LiveToast,
            source_hwnd,
            source_pid,
            source_exe,
        };

        if let Some(existing) = self
            .items
            .iter_mut()
            .find(|prev| content_matches_cross_channel(prev, &candidate))
        {
            if existing.source_hwnd == 0 && candidate.source_hwnd != 0 {
                existing.source_hwnd = candidate.source_hwnd;
                existing.source_pid = candidate.source_pid;
                existing.source_exe = candidate.source_exe;
            }
            return None;
        }

        // Upgrade any concurrent generic taskbar flash from the same app within 4s
        if let Some(flash_idx) = self.items.iter().position(|prev| {
            prev.channel == NotificationChannel::ShellAttention
                && prev.app_name.eq_ignore_ascii_case(&candidate.app_name)
                && (candidate.arrived_at_ms - prev.arrived_at_ms).abs() <= 4_000
        }) {
            let prev = &self.items[flash_idx];
            if candidate.source_hwnd == 0 {
                candidate.source_hwnd = prev.source_hwnd;
                candidate.source_pid = prev.source_pid;
                candidate.source_exe = prev.source_exe.clone();
            }
            self.items.remove(flash_idx);
        }

        self.next_local_id -= 1;
        self.items.insert(0, candidate.clone());
        self.sort_and_trim();
        Some(candidate)
    }

    /// Ingests a Win32 `HSHELL_FLASH` taskbar attention request (e.g. WeChat PC, QQ, Telegram).
    ///
    /// Coalesces multi-pulse `FlashWindowEx` bursts within 8 seconds, suppresses redundant
    /// flashes if a rich Toast from the same app just arrived, and refreshes an existing unread
    /// attention card in-place when a later message arrives after the 8s window.
    pub fn ingest_shell_flash(
        &mut self,
        exe_or_id: &str,
        window_title: &str,
        arrived_at_ms: i64,
        source_hwnd: isize,
        source_pid: u32,
    ) -> Option<SystemNotification> {
        if should_ignore_shell_flash_exe(exe_or_id) {
            return None;
        }
        let app_name = resolve_app_display_name(exe_or_id, None);
        // If a rich WPN or LiveToast notification from this app arrived within the last 4s,
        // skip the generic flash card so the rich text notification stands alone.
        let has_recent_rich_toast = self.items.iter().any(|prev| {
            matches!(
                prev.channel,
                NotificationChannel::WpnToast | NotificationChannel::LiveToast
            ) && prev.app_name.eq_ignore_ascii_case(&app_name)
                && (arrived_at_ms - prev.arrived_at_ms).abs() <= 4_000
        });
        if has_recent_rich_toast {
            return None;
        }

        let (headline, body) = parse_window_attention_summary(&app_name, window_title);

        // Check for an existing unread ShellAttention card from the same HWND or PID
        if let Some(existing) = self.items.iter_mut().find(|prev| {
            prev.channel == NotificationChannel::ShellAttention
                && !prev.read
                && ((source_hwnd != 0 && prev.source_hwnd == source_hwnd)
                    || (source_pid != 0 && prev.source_pid == source_pid))
        }) {
            let dt = (arrived_at_ms - existing.arrived_at_ms).abs();
            if dt < 8_000 && existing.title == headline {
                // Multi-pulse FlashWindowEx burst for the same incoming message -> coalesce quietly.
                return None;
            }
            existing.title = headline;
            existing.body = body;
            existing.arrived_at_ms = arrived_at_ms;
            if source_hwnd != 0 {
                existing.source_hwnd = source_hwnd;
            }
            let updated = existing.clone();
            self.sort_and_trim();
            return Some(updated);
        }

        let id = self.next_local_id;
        self.next_local_id -= 1;
        let item = SystemNotification {
            id,
            app_id: exe_or_id.to_string(),
            app_name,
            title: headline,
            body,
            attribution: None,
            otp_code: extract_otp_code("", window_title),
            arrived_at_ms,
            read: false,
            repeat_count: 1,
            grouped_ids: vec![id],
            stack_role: NotificationRowRole::Single,
            channel: NotificationChannel::ShellAttention,
            source_hwnd,
            source_pid,
            source_exe: if exe_or_id.is_empty() {
                None
            } else {
                Some(exe_or_id.to_string())
            },
        };
        self.items.insert(0, item.clone());
        self.sort_and_trim();
        Some(item)
    }

    /// Marks unread `ShellAttention` alerts as read when the user brings the target app window
    /// to the foreground (`HSHELL_WINDOWACTIVATED`) or activates it from ClipIsland.
    pub fn mark_shell_attention_read_for_window(
        &mut self,
        hwnd_raw: isize,
        pid: u32,
        app_name_hint: Option<&str>,
    ) -> bool {
        let mut changed = false;
        for item in &mut self.items {
            if item.channel != NotificationChannel::ShellAttention || item.read {
                continue;
            }
            let matches_win = (hwnd_raw != 0 && item.source_hwnd == hwnd_raw)
                || (pid != 0 && item.source_pid == pid)
                || app_name_hint.is_some_and(|name| {
                    !name.is_empty() && item.app_name.eq_ignore_ascii_case(name)
                });
            if matches_win {
                item.read = true;
                self.read_ids.insert(item.id);
                changed = true;
            }
        }
        changed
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
            channel: NotificationChannel::LocalTest,
            source_hwnd: 0,
            source_pid: 0,
            source_exe: None,
        };
        self.items.insert(0, item.clone());
        self.sort_and_trim();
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
        if let Some(existing) = self.items.iter().find(|n| n.id == id) {
            if id > 0 {
                self.dismissed_wpn.insert(id, existing.arrived_at_ms);
            }
        } else if id > 0 {
            let ts = self.seen_wpn.get(&id).copied().unwrap_or(0);
            self.dismissed_wpn.insert(id, ts);
        }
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
            if self.dismiss(id) {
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
            if item.id > 0 {
                self.dismissed_wpn.insert(item.id, item.arrived_at_ms);
            }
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

    #[test]
    fn clearing_action_center_and_reusing_lower_ids_still_triggers_new_arrivals() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("wpndatabase.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE NotificationHandler (RecordId INTEGER PRIMARY KEY, PrimaryId TEXT);
             CREATE TABLE Notification (
                 Id INTEGER PRIMARY KEY,
                 HandlerId INTEGER,
                 Type TEXT,
                 Payload BLOB,
                 ArrivalTime INTEGER
             );
             INSERT INTO NotificationHandler VALUES (1, 'Chrome');
             INSERT INTO Notification VALUES (
                 50, 1, 'toast',
                 '<toast><visual><binding><text>旧通知</text><text>初始历史</text></binding></visual></toast>',
                 134100000000000000
             );",
        )
        .unwrap();

        let mut feed = NotificationFeed::new(50);
        let init = read_wpn_notifications(&db_path, 50).unwrap();
        assert!(feed.ingest_wpn_snapshot(init).is_empty());

        // User clears Windows Action Center, then a new notification gets reused Id = 1 (< 50)!
        conn.execute("DELETE FROM Notification", []).unwrap();
        conn.execute(
            "INSERT INTO Notification VALUES (
                1, 1, 'toast',
                '<toast><visual><binding><text>新通知</text><text>清空中心后的验证码 618204</text></binding></visual></toast>',
                134100000090000000
            )",
            [],
        )
        .unwrap();
        let after_clear = read_wpn_notifications(&db_path, 50).unwrap();
        let newly = feed.ingest_wpn_snapshot(after_clear);
        assert_eq!(newly.len(), 1, "lower reused row ID after Action Center clear must still fire");
        assert_eq!(newly[0].id, 1);
        assert_eq!(newly[0].otp_code.as_deref(), Some("618204"));
        assert!(!newly[0].read);
    }

    #[test]
    fn wechat_shell_flash_coalesces_bursts_refreshes_after_cooldown_and_clears_on_activate() {
        let mut feed = NotificationFeed::new(50);
        let wechat_exe = r"D:\Program Files\Tencent\Weixin\Weixin.exe";

        // Explorer / self shell flashes are ignored
        assert!(feed
            .ingest_shell_flash(r"C:\Windows\explorer.exe", "", 1_000, 0x100, 400)
            .is_none());

        // First WeChat taskbar flash produces a clean unread WeChat reminder
        let n1 = feed
            .ingest_shell_flash(wechat_exe, "微信", 10_000, 0x2001, 8888)
            .expect("first WeChat flash should trigger");
        assert_eq!(n1.app_name, "微信");
        assert_eq!(n1.title, "收到新消息提醒");
        assert!(n1.is_wechat_family());
        assert!(n1.can_activate_source());
        assert_eq!(feed.unread_count(), 1);

        // Multi-pulse FlashWindowEx burst 1.5s later is coalesced (no duplicate banner/row)
        assert!(feed
            .ingest_shell_flash(wechat_exe, "微信", 11_500, 0x2001, 8888)
            .is_none());
        assert_eq!(feed.items().len(), 1);

        // Another message arriving 12s later refreshes the existing unread card & re-triggers banner
        let n2 = feed
            .ingest_shell_flash(wechat_exe, "微信", 22_000, 0x2001, 8888)
            .expect("later WeChat message after 8s cooldown should re-alert");
        assert_eq!(n2.arrived_at_ms, 22_000);
        assert_eq!(feed.items().len(), 1);

        // Activating WeChat foreground window marks the reminder read automatically
        assert!(feed.mark_shell_attention_read_for_window(0x2001, 8888, Some("微信")));
        assert_eq!(feed.unread_count(), 0);
    }

    #[test]
    fn cross_channel_fusion_dedups_live_toast_upgrades_flash_and_decodes_utf16_payload() {
        let mut feed = NotificationFeed::new(50);
        let _ = feed.ingest_wpn_snapshot(Vec::new()); // mark initialized

        // 1) App flashes taskbar first, then 400ms later its rich LiveToast arrives -> upgrades in place!
        let _ = feed.ingest_shell_flash(r"C:\Apps\Feishu\Feishu.exe", "飞书", 50_000, 0x333, 777);
        let live = feed
            .ingest_live_toast(
                "Feishu",
                "飞书",
                "王五",
                "设计稿已更新",
                None,
                50_400,
                0,
                0,
                None,
            )
            .expect("rich live toast should emit");
        assert_eq!(feed.items().len(), 1, "generic flash upgraded into rich toast");
        assert_eq!(feed.items()[0].title, "王五");
        assert_eq!(feed.items()[0].source_hwnd, 0x333, "preserved window handle from flash");
        assert_eq!(live.channel, NotificationChannel::LiveToast);

        // 2) 500ms later wpndatabase.db syncs the same toast -> fuses without firing a second banner!
        let mut wpn_item = live.clone();
        wpn_item.id = 99;
        wpn_item.channel = NotificationChannel::WpnToast;
        wpn_item.arrived_at_ms = 50_900;
        let dup = feed.ingest_wpn_snapshot(vec![wpn_item]);
        assert!(dup.is_empty(), "WPN sync of already-captured LiveToast must not double-banner");
        assert_eq!(feed.items().len(), 1);
        assert_eq!(feed.items()[0].id, 99);

        // 3) UTF-16LE XML payload decoding
        let xml = "<toast><visual><binding><text>UTF16</text><text>测试</text></binding></visual></toast>";
        let mut utf16_bytes = vec![0xFFu8, 0xFEu8];
        for u in xml.encode_utf16() {
            utf16_bytes.extend_from_slice(&u.to_le_bytes());
        }
        let decoded = decode_payload_bytes(&utf16_bytes);
        let (t, b, _) = parse_toast_xml(&decoded);
        assert_eq!(t, "UTF16");
        assert_eq!(b, "测试");
    }

    #[test]
    fn seen_apps_and_prune_disallowed_apps_work_cleanly() {
        let mut feed = NotificationFeed::new(30);
        assert!(feed.record_seen_app("微信"));
        assert!(!feed.record_seen_app(" 微信 "));
        assert!(feed.record_seen_app("Chrome"));
        assert!(!feed.record_seen_app("chrome"));
        assert!(!feed.record_seen_app("布吉岛"));
        assert_eq!(feed.seen_apps(), &["Chrome".to_string(), "微信".to_string()]);

        feed.ingest_live_toast("wx", "微信", "张三", "你好", None, 10_000, 0, 0, None);
        feed.ingest_live_toast("ch", "Chrome", "GitHub", "CI passed", None, 10_500, 0, 0, None);
        assert_eq!(feed.items().len(), 2);

        let pruned = feed.prune_disallowed_apps(|app| !app.eq_ignore_ascii_case("chrome"));
        assert!(pruned);
        assert_eq!(feed.items().len(), 1);
        assert_eq!(feed.items()[0].app_name, "微信");
        assert!(!feed.prune_disallowed_apps(|app| !app.eq_ignore_ascii_case("chrome")));
    }

    #[test]
    fn window_attention_summary_is_utf8_safe_with_zero_width_space() {
        // Regression: a shell-attention window title can contain a zero-width space. The old
        // byte-length suffix check sliced at byte 86, inside the 3-byte U+200B character.
        let title = format!("{}\u{200b}{}", "a".repeat(85), "a".repeat(4));
        let (headline, body) = parse_window_attention_summary("App", &title);
        assert_eq!(headline, title);
        assert!(body.contains("App"));

        let (headline, _) = parse_window_attention_summary("App", "Hello - App");
        assert_eq!(headline, "Hello");
    }
}
