//! Native user-mode Windows Popup Blocker ("弹窗拦截") rules engine and configuration.
//!
//! Designed as a lightweight, zero-driver, zero-polling replacement for standalone popup blockers:
//! - Strictly protects Windows shell, IME, UAC, and ClipIsland itself via a hardcoded whitelist.
//! - Ships curated, conservative built-in signatures targeting dedicated desktop ad/news popup
//!   processes (never main editor/chat/browser windows).
//! - Supports user-captured rules via an interactive crosshair window picker (process + class +
//!   optional title keyword) with one-click allow/rollback from the intercept log.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const MAX_POPUP_RULES: usize = 128;
pub const MAX_POPUP_LOG_ENTRIES: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PopupBlockRule {
    pub id: String,
    pub name: String,
    /// Lowercase executable leaf name (e.g. `"wpscenter.exe"`).
    pub process_name: String,
    /// Optional Win32 window class name (case-insensitive exact match when non-empty).
    pub window_class: String,
    /// Optional title substring (case-insensitive match when non-empty).
    pub title_keyword: String,
    pub enabled: bool,
    pub builtin: bool,
    pub hit_count: u64,
    pub created_at_ms: i64,
}

impl Default for PopupBlockRule {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name: String::new(),
            process_name: String::new(),
            window_class: String::new(),
            title_keyword: String::new(),
            enabled: true,
            builtin: false,
            hit_count: 0,
            created_at_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PopupBlockerConfig {
    pub enabled: bool,
    pub use_builtin_rules: bool,
    pub notify_on_block: bool,
    pub rules: Vec<PopupBlockRule>,
    pub disabled_builtin_ids: Vec<String>,
    pub total_blocked: u64,
}

impl Default for PopupBlockerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            use_builtin_rules: true,
            notify_on_block: true,
            rules: Vec::new(),
            disabled_builtin_ids: Vec::new(),
            total_blocked: 0,
        }
    }
}

/// Snapshot of a newly shown or picker-hovered Win32 top-level window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PopupWindowSnapshot {
    pub process_name: String,
    pub window_class: String,
    pub title: String,
    pub width: i32,
    pub height: i32,
    pub is_topmost: bool,
    pub is_toolwindow: bool,
    pub is_popup_style: bool,
}

/// Result of matching a window against active popup blocker rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopupMatch {
    pub rule_id: String,
    pub rule_name: String,
    pub builtin: bool,
}

/// Recent intercepted popup log entry (stored in memory; never stores sensitive clipboard data).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopupBlockEvent {
    pub timestamp_ms: i64,
    pub process_name: String,
    pub window_class: String,
    pub title: String,
    pub rule_id: String,
    pub rule_name: String,
    pub builtin: bool,
}

/// Normalizes an executable path or name to a lowercase leaf `.exe` string.
pub fn normalize_process_leaf(raw: &str) -> String {
    raw.trim()
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(raw)
        .trim()
        .to_ascii_lowercase()
}

/// Hardcoded safety whitelist: Windows shell, UAC, IME, desktop hosts, and ClipIsland itself
/// can NEVER be intercepted even if a user accidentally clicks them.
pub fn is_protected_system_window(process_name: &str, window_class: &str) -> bool {
    let proc_leaf = normalize_process_leaf(process_name);
    if proc_leaf.is_empty() {
        return true;
    }
    const PROTECTED_PROCS: &[&str] = &[
        "clipisland.exe",
        "explorer.exe",
        "shellexperiencehost.exe",
        "startmenuexperiencehost.exe",
        "searchhost.exe",
        "searchapp.exe",
        "textinputhost.exe",
        "lockapp.exe",
        "dwm.exe",
        "consent.exe",
        "taskmgr.exe",
        "csrss.exe",
        "winlogon.exe",
        "wininit.exe",
        "ctfmon.exe",
        "applicationframehost.exe",
        "systemsettings.exe",
        "runtimebroker.exe",
        "sihost.exe",
        "lsass.exe",
        "svchost.exe",
    ];
    if PROTECTED_PROCS.contains(&proc_leaf.as_str()) {
        return true;
    }

    let cls = window_class.trim().to_ascii_lowercase();
    const PROTECTED_CLASSES: &[&str] = &[
        "shell_traywnd",
        "shell_secondarytraywnd",
        "progman",
        "workerw",
        "notifyiconoverflowwindow",
        "tooltips_class32",
        "#32768", // Standard Win32 popup menus
        "windows.ui.core.corewindow",
        "ime",
        "msctfime ui",
        "clipislandclass",
        "clipislandsettingsclass",
        "clipislandwidgetclass",
        "clipislandzoneclass",
        "clipislandmenuclass",
        "clipislandpopuppickerclass",
    ];
    PROTECTED_CLASSES.contains(&cls.as_str())
}

/// Curated conservative built-in rules targeting dedicated desktop ad/news popup processes.
/// Never targets primary document editors, browsers, or chat windows.
pub fn builtin_popup_rules() -> Vec<PopupBlockRule> {
    builtin_rules_static().to_vec()
}

/// Built-in rules constructed once per process (hot paths borrow instead of re-allocating).
fn builtin_rules_static() -> &'static [PopupBlockRule] {
    static RULES: std::sync::OnceLock<Vec<PopupBlockRule>> = std::sync::OnceLock::new();
    RULES.get_or_init(build_builtin_popup_rules)
}

fn build_builtin_popup_rules() -> Vec<PopupBlockRule> {
    let specs: &[(&str, &str, &str, &str, &str)] = &[
        ("builtin-wps-center", "WPS 热点弹窗", "wpscenter.exe", "", ""),
        ("builtin-wps-notify", "WPS 推广通知", "wpsnotify.exe", "", ""),
        ("builtin-wps-misc", "WPS 资讯弹窗", "ksomisc.exe", "", ""),
        ("builtin-sogou-cloud", "搜狗云弹窗", "sogoucloud.exe", "", ""),
        ("builtin-sogou-face", "搜狗表情推广", "sgpicface.exe", "", ""),
        ("builtin-sogou-tool", "搜狗助手弹窗", "sgtool.exe", "", ""),
        ("builtin-qq-mini", "腾讯网迷你页", "qqnews.exe", "", ""),
        ("builtin-qq-minibrowser", "腾讯资讯弹窗", "txplatform.exe", "TXMiniBrowser", ""),
        ("builtin-thunder-news", "迅雷资讯弹窗", "thundernews.exe", "", ""),
        ("builtin-thunder-live", "迅雷推广弹窗", "xlliveud.exe", "", ""),
        ("builtin-2345-news", "2345 资讯弹窗", "2345picnews.exe", "", ""),
        ("builtin-2345-mini", "2345 迷你页", "2345mininews.exe", "", ""),
        ("builtin-360-news", "360 今日热点", "360news.exe", "", ""),
        ("builtin-360-daypop", "360 每日弹窗", "360daypop.exe", "", ""),
        ("builtin-kingsoft-news", "金山热点弹窗", "knews.exe", "", ""),
        ("builtin-driver-pop", "驱动精灵弹窗", "drivergeniuspop.exe", "", ""),
        ("builtin-ludashi-pop", "鲁大师弹窗", "ludashipop.exe", "", ""),
        ("builtin-iqiyi-news", "爱奇艺资讯弹窗", "qynews.exe", "", ""),
        ("builtin-youku-news", "优酷资讯弹窗", "youkunews.exe", "", ""),
    ];
    specs
        .iter()
        .map(|(id, name, proc_name, cls, kw)| PopupBlockRule {
            id: (*id).to_string(),
            name: (*name).to_string(),
            process_name: (*proc_name).to_string(),
            window_class: (*cls).to_string(),
            title_keyword: (*kw).to_string(),
            enabled: true,
            builtin: true,
            hit_count: 0,
            created_at_ms: 0,
        })
        .collect()
}

fn rule_matches(rule: &PopupBlockRule, snap: &PopupWindowSnapshot, proc_leaf: &str) -> bool {
    if !rule.enabled {
        return false;
    }
    let rule_proc = normalize_process_leaf(&rule.process_name);
    if rule_proc.is_empty() || rule_proc != proc_leaf {
        return false;
    }
    let rule_cls = rule.window_class.trim();
    if !rule_cls.is_empty() && !snap.window_class.trim().eq_ignore_ascii_case(rule_cls) {
        return false;
    }
    let rule_kw = rule.title_keyword.trim();
    if !rule_kw.is_empty()
        && !snap
            .title
            .to_ascii_lowercase()
            .contains(&rule_kw.to_ascii_lowercase())
    {
        return false;
    }
    // Safety guard: never auto-close huge full-sized primary windows unless an explicit custom
    // rule matches both exact process + window class.
    let is_huge_main = snap.width >= 1150 && snap.height >= 720;
    if is_huge_main && (rule.builtin || rule_cls.is_empty()) {
        return false;
    }
    true
}

impl PopupBlockerConfig {
    pub fn normalize(&mut self) {
        for r in &mut self.rules {
            r.process_name = normalize_process_leaf(&r.process_name);
            r.window_class = r.window_class.trim().chars().take(120).collect();
            r.title_keyword = r.title_keyword.trim().chars().take(80).collect();
            r.name = r.name.trim().chars().take(64).collect();
            if r.id.trim().is_empty() {
                r.id = uuid::Uuid::new_v4().to_string();
            }
            if r.name.is_empty() {
                r.name = r.process_name.clone();
            }
            r.builtin = false;
        }
        self.rules.retain(|r| {
            !r.process_name.is_empty()
                && !is_protected_system_window(&r.process_name, &r.window_class)
        });
        if self.rules.len() > MAX_POPUP_RULES {
            self.rules.truncate(MAX_POPUP_RULES);
        }
        let mut seen_disabled = HashSet::new();
        self.disabled_builtin_ids
            .retain(|id| !id.trim().is_empty() && seen_disabled.insert(id.clone()));
    }

    pub fn active_builtin_count(&self) -> usize {
        if !self.use_builtin_rules {
            return 0;
        }
        let disabled: HashSet<&str> = self
            .disabled_builtin_ids
            .iter()
            .map(String::as_str)
            .collect();
        builtin_rules_static()
            .iter()
            .filter(|r| !disabled.contains(r.id.as_str()))
            .count()
    }

    /// Evaluates whether `snap` should be intercepted by the popup blocker.
    pub fn evaluate(&self, snap: &PopupWindowSnapshot) -> Option<PopupMatch> {
        if !self.enabled {
            return None;
        }
        let proc_leaf = normalize_process_leaf(&snap.process_name);
        if is_protected_system_window(&proc_leaf, &snap.window_class) {
            return None;
        }

        // 1. Custom user rules take precedence.
        for rule in &self.rules {
            if rule_matches(rule, snap, &proc_leaf) {
                return Some(PopupMatch {
                    rule_id: rule.id.clone(),
                    rule_name: rule.name.clone(),
                    builtin: false,
                });
            }
        }

        // 2. Curated built-in ad-popup rules.
        if self.use_builtin_rules {
            let disabled: HashSet<&str> = self
                .disabled_builtin_ids
                .iter()
                .map(String::as_str)
                .collect();
            for rule in builtin_rules_static() {
                if !disabled.contains(rule.id.as_str()) && rule_matches(rule, snap, &proc_leaf) {
                    return Some(PopupMatch {
                        rule_id: rule.id.clone(),
                        rule_name: rule.name.clone(),
                        builtin: true,
                    });
                }
            }
        }

        None
    }

    /// Creates (or re-enables) a custom intercept rule from a window captured by the crosshair picker.
    pub fn add_rule_from_snapshot(
        &mut self,
        snap: &PopupWindowSnapshot,
        now_ms: i64,
    ) -> Option<PopupBlockRule> {
        let proc_leaf = normalize_process_leaf(&snap.process_name);
        let cls = snap.window_class.trim().to_string();
        if is_protected_system_window(&proc_leaf, &cls) {
            return None;
        }

        // Reuse existing rule if same process + class already exists.
        if let Some(existing) = self.rules.iter_mut().find(|r| {
            normalize_process_leaf(&r.process_name) == proc_leaf
                && r.window_class.eq_ignore_ascii_case(&cls)
        }) {
            existing.enabled = true;
            self.enabled = true;
            return Some(existing.clone());
        }

        let title_clean = snap.title.trim();
        let display_name = if !title_clean.is_empty() {
            let short_title: String = title_clean.chars().take(18).collect();
            format!("{} ({short_title})", proc_leaf.trim_end_matches(".exe"))
        } else {
            proc_leaf.clone()
        };
        let rule = PopupBlockRule {
            id: uuid::Uuid::new_v4().to_string(),
            name: display_name,
            process_name: proc_leaf,
            window_class: cls,
            title_keyword: String::new(),
            enabled: true,
            builtin: false,
            hit_count: 1,
            created_at_ms: now_ms,
        };
        self.rules.insert(0, rule.clone());
        self.enabled = true;
        self.total_blocked = self.total_blocked.saturating_add(1);
        self.normalize();
        Some(rule)
    }

    /// Records a blocked popup hit (increments total + custom rule hit counter).
    pub fn record_block_hit(&mut self, rule_id: &str) {
        self.total_blocked = self.total_blocked.saturating_add(1);
        if let Some(rule) = self.rules.iter_mut().find(|r| r.id == rule_id) {
            rule.hit_count = rule.hit_count.saturating_add(1);
        }
    }

    /// One-click "放行" (allow) from intercept log: disables a built-in rule or disables a custom rule.
    pub fn allow_rule(&mut self, rule_id: &str) -> bool {
        if let Some(rule) = self.rules.iter_mut().find(|r| r.id == rule_id) {
            if rule.enabled {
                rule.enabled = false;
                return true;
            }
            return false;
        }
        if builtin_rules_static().iter().any(|r| r.id == rule_id) {
            if !self.disabled_builtin_ids.iter().any(|id| id == rule_id) {
                self.disabled_builtin_ids.push(rule_id.to_string());
                return true;
            }
        }
        false
    }

    /// Precompiles this config into a per-process lookup table for the system-wide hook.
    pub fn compile(&self) -> CompiledPopupMatcher {
        CompiledPopupMatcher::compile(self)
    }
}

#[derive(Debug, Clone)]
struct CompiledRule {
    rule_id: String,
    rule_name: String,
    builtin: bool,
    window_class: String,
    title_keyword_lc: String,
}

/// Precompiled, allocation-free-on-miss popup rule matcher.
///
/// Every rule is keyed by a normalized process leaf, so the system-wide `EVENT_OBJECT_SHOW` hook
/// can reject the vast majority of windows with one hash lookup *before* querying window class or
/// title (`GetWindowTextW` is a cross-process call that can block on hung windows).
/// Evaluation order and semantics are identical to [`PopupBlockerConfig::evaluate`].
#[derive(Debug, Clone, Default)]
pub struct CompiledPopupMatcher {
    by_process: std::collections::HashMap<String, Vec<CompiledRule>>,
}

impl CompiledPopupMatcher {
    pub fn compile(cfg: &PopupBlockerConfig) -> Self {
        let mut by_process: std::collections::HashMap<String, Vec<CompiledRule>> =
            std::collections::HashMap::new();
        if !cfg.enabled {
            return Self { by_process };
        }
        let mut push = |rule: &PopupBlockRule| {
            if !rule.enabled {
                return;
            }
            let proc_leaf = normalize_process_leaf(&rule.process_name);
            if proc_leaf.is_empty() {
                return;
            }
            by_process.entry(proc_leaf).or_default().push(CompiledRule {
                rule_id: rule.id.clone(),
                rule_name: rule.name.clone(),
                builtin: rule.builtin,
                window_class: rule.window_class.trim().to_string(),
                title_keyword_lc: rule.title_keyword.trim().to_ascii_lowercase(),
            });
        };
        // Custom rules first, then built-ins: matches `evaluate` precedence.
        for rule in &cfg.rules {
            push(rule);
        }
        if cfg.use_builtin_rules {
            let disabled: HashSet<&str> = cfg
                .disabled_builtin_ids
                .iter()
                .map(String::as_str)
                .collect();
            for rule in builtin_rules_static() {
                if !disabled.contains(rule.id.as_str()) {
                    push(rule);
                }
            }
        }
        Self { by_process }
    }

    /// `true` when no rule can ever match (blocker disabled or no enabled rules).
    pub fn is_empty(&self) -> bool {
        self.by_process.is_empty()
    }

    /// `true` when at least one rule targets this normalized process leaf.
    pub fn watches_process(&self, proc_leaf: &str) -> bool {
        self.by_process.contains_key(proc_leaf)
    }

    /// `true` when a rule for this process needs the window title to decide.
    pub fn needs_title(&self, proc_leaf: &str) -> bool {
        self.by_process
            .get(proc_leaf)
            .is_some_and(|rules| rules.iter().any(|r| !r.title_keyword_lc.is_empty()))
    }

    /// Evaluates `snap` (with `process_name` already a normalized leaf or full path).
    pub fn evaluate(&self, snap: &PopupWindowSnapshot) -> Option<PopupMatch> {
        let proc_leaf = normalize_process_leaf(&snap.process_name);
        let rules = self.by_process.get(&proc_leaf)?;
        if is_protected_system_window(&proc_leaf, &snap.window_class) {
            return None;
        }
        let snap_cls = snap.window_class.trim();
        let is_huge_main = snap.width >= 1150 && snap.height >= 720;
        let mut title_lc: Option<String> = None;
        for rule in rules {
            if !rule.window_class.is_empty() && !snap_cls.eq_ignore_ascii_case(&rule.window_class) {
                continue;
            }
            if !rule.title_keyword_lc.is_empty() {
                let t = title_lc.get_or_insert_with(|| snap.title.to_ascii_lowercase());
                if !t.contains(&rule.title_keyword_lc) {
                    continue;
                }
            }
            if is_huge_main && (rule.builtin || rule.window_class.is_empty()) {
                continue;
            }
            return Some(PopupMatch {
                rule_id: rule.rule_id.clone(),
                rule_name: rule.rule_name.clone(),
                builtin: rule.builtin,
            });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_system_windows_are_never_blocked_or_added() {
        let mut cfg = PopupBlockerConfig::default();
        let explorer = PopupWindowSnapshot {
            process_name: r"C:\Windows\explorer.exe".into(),
            window_class: "CabinetWClass".into(),
            title: "文件资源管理器".into(),
            width: 600,
            height: 400,
            ..Default::default()
        };
        assert!(cfg.add_rule_from_snapshot(&explorer, 1000).is_none());
        assert!(cfg.evaluate(&explorer).is_none());

        let self_win = PopupWindowSnapshot {
            process_name: "ClipIsland.exe".into(),
            window_class: "ClipIslandClass".into(),
            title: "布吉岛".into(),
            width: 440,
            height: 560,
            ..Default::default()
        };
        assert!(cfg.add_rule_from_snapshot(&self_win, 1000).is_none());
        assert!(cfg.evaluate(&self_win).is_none());
    }

    #[test]
    fn builtin_rules_match_ad_popups_and_allow_rollback_disables_them() {
        let mut cfg = PopupBlockerConfig::default();
        let wps_ad = PopupWindowSnapshot {
            process_name: r"C:\Users\me\AppData\Local\Kingsoft\WPS Office\wpscenter.exe".into(),
            window_class: "Qt5QWindowIcon".into(),
            title: "WPS 热点".into(),
            width: 360,
            height: 260,
            is_popup_style: true,
            ..Default::default()
        };
        let m = cfg.evaluate(&wps_ad).expect("wps ad popup should match");
        assert!(m.builtin);
        assert_eq!(m.rule_id, "builtin-wps-center");

        // One-click allow disables that built-in rule without affecting other built-in rules
        assert!(cfg.allow_rule(&m.rule_id));
        assert!(cfg.evaluate(&wps_ad).is_none());
    }

    #[test]
    fn custom_picker_rule_captures_dedups_and_guards_huge_windows() {
        let mut cfg = PopupBlockerConfig::default();
        let snap = PopupWindowSnapshot {
            process_name: r"D:\Tools\AnnoyingApp\adpop.exe".into(),
            window_class: "AdPopupWnd".into(),
            title: "双11特惠".into(),
            width: 320,
            height: 240,
            is_topmost: true,
            is_popup_style: true,
            ..Default::default()
        };
        let r1 = cfg.add_rule_from_snapshot(&snap, 5000).unwrap();
        assert_eq!(cfg.rules.len(), 1);
        assert_eq!(r1.process_name, "adpop.exe");
        assert_eq!(r1.window_class, "AdPopupWnd");

        // Duplicate capture reuses existing rule rather than duplicating
        let r2 = cfg.add_rule_from_snapshot(&snap, 6000).unwrap();
        assert_eq!(r1.id, r2.id);
        assert_eq!(cfg.rules.len(), 1);

        let m = cfg.evaluate(&snap).expect("custom rule matches");
        assert_eq!(m.rule_id, r1.id);
        assert!(!m.builtin);

        // Rule without class does NOT close huge full-size main windows
        cfg.rules[0].window_class.clear();
        let huge = PopupWindowSnapshot {
            width: 1400,
            height: 900,
            ..snap.clone()
        };
        assert!(cfg.evaluate(&huge).is_none());
    }

    #[test]
    fn compiled_matcher_matches_config_evaluate() {
        let mut cfg = PopupBlockerConfig::default();
        let custom = PopupWindowSnapshot {
            process_name: r"D:\Tools\adpop.exe".into(),
            window_class: "AdPopupWnd".into(),
            title: "限时特惠".into(),
            width: 320,
            height: 240,
            is_popup_style: true,
            ..Default::default()
        };
        cfg.add_rule_from_snapshot(&custom, 1).unwrap();
        cfg.rules.push(PopupBlockRule {
            id: "kw".into(),
            name: "kw".into(),
            process_name: "kwpop.exe".into(),
            title_keyword: "AD".into(),
            ..Default::default()
        });
        let wps = PopupWindowSnapshot {
            process_name: "wpscenter.exe".into(),
            window_class: "Qt5QWindowIcon".into(),
            width: 360,
            height: 260,
            ..Default::default()
        };
        let kw_hit = PopupWindowSnapshot {
            process_name: "KwPop.exe".into(),
            title: "big ad here".into(),
            width: 300,
            height: 200,
            ..Default::default()
        };
        let kw_miss = PopupWindowSnapshot {
            title: "settings".into(),
            ..kw_hit.clone()
        };
        let huge_wps = PopupWindowSnapshot {
            width: 1400,
            height: 900,
            ..wps.clone()
        };
        let unrelated = PopupWindowSnapshot {
            process_name: "notepad.exe".into(),
            window_class: "Notepad".into(),
            width: 400,
            height: 300,
            ..Default::default()
        };
        let snaps = [&custom, &wps, &kw_hit, &kw_miss, &huge_wps, &unrelated];

        let m = cfg.compile();
        assert!(!m.is_empty());
        assert!(m.watches_process("wpscenter.exe"));
        assert!(!m.watches_process("notepad.exe"));
        assert!(m.needs_title("kwpop.exe"));
        assert!(!m.needs_title("adpop.exe"));
        for s in snaps {
            assert_eq!(m.evaluate(s), cfg.evaluate(s), "{s:?}");
        }
        assert!(m.evaluate(&kw_hit).is_some());

        cfg.allow_rule("builtin-wps-center");
        let m = cfg.compile();
        assert!(!m.watches_process("wpscenter.exe"));
        for s in snaps {
            assert_eq!(m.evaluate(s), cfg.evaluate(s), "{s:?}");
        }

        cfg.enabled = false;
        assert!(cfg.compile().is_empty());
    }
}
