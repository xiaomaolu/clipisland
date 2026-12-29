//! Zero-cost, compile-time checked internationalization (Zh-CN / En-US) with ultra-concise copy.
//!
//! Design principle: strip internal engineering jargon and redundant filler subtitles (>50% copy
//! reduction) while keeping every action, state, and safety cue unmistakably clear.

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Locale {
    #[default]
    ZhCn,
    EnUs,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub struct UiStrings {
    pub app_name: &'static str,
    // Settings tabs
    pub tab_appearance: &'static str,
    pub tab_trigger: &'static str,
    pub tab_shortcuts: &'static str,
    pub tab_widgets: &'static str,
    pub tab_zones: &'static str,
    pub tab_notifications: &'static str,
    pub tab_storage: &'static str,
    pub tab_privacy: &'static str,
    pub tab_perf: &'static str,
    pub tab_about: &'static str,
    // Sidebar groups
    pub grp_basic: &'static str,
    pub grp_desktop: &'static str,
    pub grp_system: &'static str,
    // Storage & Clear History
    pub storage_limit: &'static str,
    pub storage_rich: &'static str,
    pub storage_export_csv: &'static str,
    pub storage_rebuild_idx: &'static str,
    pub act_export: &'static str,
    pub act_rebuild: &'static str,
    pub clear_title: &'static str,
    pub clear_reset: &'static str,
    pub clear_time: &'static str,
    pub clear_type: &'static str,
    pub clear_source: &'static str,
    pub clear_all_apps: &'static str,
    pub clear_unknown_app: &'static str,
    pub clear_protect: &'static str,
    pub clear_protect_warn: &'static str,
    pub clear_empty: &'static str,
    pub clear_btn: &'static str,
    pub clear_confirm_all: &'static str,
    // Privacy
    pub priv_mask: &'static str,
    pub priv_encrypt: &'static str,
    pub priv_secure_del: &'static str,
    pub priv_excluded: &'static str,
    pub priv_active: &'static str,
    // Performance
    pub perf_memory: &'static str,
    pub perf_items_handles: &'static str,
    pub perf_latency: &'static str,
    pub perf_disk: &'static str,
    pub perf_clear_thumbs: &'static str,
    pub act_clear_now: &'static str,
    // About
    pub about_auto_check: &'static str,
    pub about_safe_update: &'static str,
    pub about_safe_tag: &'static str,
    pub about_repo: &'static str,
    pub about_changelog: &'static str,
    pub about_check: &'static str,
    pub about_update_now: &'static str,
    pub about_releases: &'static str,
    // Preview lightbox
    pub preview_copy: &'static str,
    pub preview_copy_text: &'static str,
    pub preview_copy_ocr: &'static str,
    pub preview_save_png: &'static str,
    pub preview_open_url: &'static str,
    pub preview_copy_path: &'static str,
    pub preview_convert_color: &'static str,
    pub preview_reveal: &'static str,
    pub preview_sensitive_hint: &'static str,
    // Island quick labels
    pub search_placeholder: &'static str,
    pub shelf_title: &'static str,
    pub shelf_drag_all: &'static str,
    pub notif_all_read: &'static str,
    pub act_clear: &'static str,
}

pub const ZH: UiStrings = UiStrings {
    app_name: "布吉岛",
    tab_appearance: "外观",
    tab_trigger: "触发",
    tab_shortcuts: "快捷键",
    tab_widgets: "桌面卡",
    tab_zones: "桌面整理",
    tab_notifications: "通知",
    tab_storage: "存储",
    tab_privacy: "隐私",
    tab_perf: "性能",
    tab_about: "关于",
    grp_basic: "基础",
    grp_desktop: "桌面",
    grp_system: "系统",
    storage_limit: "历史上限",
    storage_rich: "保留富文本",
    storage_export_csv: "导出 CSV",
    storage_rebuild_idx: "重建搜索索引",
    act_export: "导出",
    act_rebuild: "重建",
    clear_title: "清理历史",
    clear_reset: "重置",
    clear_time: "时间",
    clear_type: "类型",
    clear_source: "来源",
    clear_all_apps: "全部应用",
    clear_unknown_app: "未知来源",
    clear_protect: "保留置顶与收藏",
    clear_protect_warn: "将一并删除",
    clear_empty: "无待清理项",
    clear_btn: "清除",
    clear_confirm_all: "确认清空？",
    priv_mask: "敏感脱敏",
    priv_encrypt: "加密存储",
    priv_secure_del: "安全覆写",
    priv_excluded: "排除应用",
    priv_active: "生效中",
    perf_memory: "内存占用",
    perf_items_handles: "句柄与条目",
    perf_latency: "响应耗时",
    perf_disk: "磁盘占用",
    perf_clear_thumbs: "缩略图缓存",
    act_clear_now: "清理",
    about_auto_check: "自动检查更新",
    about_safe_update: "升级保护",
    about_safe_tag: "自动备份",
    about_repo: "开源仓库",
    about_changelog: "更新日志",
    about_check: "检查更新",
    about_update_now: "立即更新",
    about_releases: "发布页",
    preview_copy: "复制",
    preview_copy_text: "纯文本",
    preview_copy_ocr: "复制文字",
    preview_save_png: "另存 PNG",
    preview_open_url: "打开",
    preview_copy_path: "复制路径",
    preview_convert_color: "切换色值",
    preview_reveal: "显示明文",
    preview_sensitive_hint: "敏感内容已隐藏",
    search_placeholder: "搜索…",
    shelf_title: "中转站",
    shelf_drag_all: "全部拖出",
    notif_all_read: "全部已读",
    act_clear: "清空",
};

#[allow(dead_code)]
pub const EN: UiStrings = UiStrings {
    app_name: "ClipIsland",
    tab_appearance: "Appearance",
    tab_trigger: "Trigger",
    tab_shortcuts: "Shortcuts",
    tab_widgets: "Widgets",
    tab_zones: "Zones",
    tab_notifications: "Alerts",
    tab_storage: "Storage",
    tab_privacy: "Privacy",
    tab_perf: "Metrics",
    tab_about: "About",
    grp_basic: "General",
    grp_desktop: "Desktop",
    grp_system: "System",
    storage_limit: "History Limit",
    storage_rich: "Rich Text",
    storage_export_csv: "Export CSV",
    storage_rebuild_idx: "Rebuild Index",
    act_export: "Export",
    act_rebuild: "Rebuild",
    clear_title: "Clean History",
    clear_reset: "Reset",
    clear_time: "Time",
    clear_type: "Type",
    clear_source: "Source",
    clear_all_apps: "All Apps",
    clear_unknown_app: "Unknown",
    clear_protect: "Keep Pinned & Favorites",
    clear_protect_warn: "Included",
    clear_empty: "Nothing to clean",
    clear_btn: "Clean",
    clear_confirm_all: "Wipe all?",
    priv_mask: "Mask Secrets",
    priv_encrypt: "Encrypt Blobs",
    priv_secure_del: "Secure Erase",
    priv_excluded: "Excluded Apps",
    priv_active: "Active",
    perf_memory: "Memory",
    perf_items_handles: "Handles & Items",
    perf_latency: "Latency",
    perf_disk: "Disk Usage",
    perf_clear_thumbs: "Thumbnail Cache",
    act_clear_now: "Clear",
    about_auto_check: "Auto Check Updates",
    about_safe_update: "Safe Upgrade",
    about_safe_tag: "Auto Backup",
    about_repo: "Repository",
    about_changelog: "Changelog",
    about_check: "Check Updates",
    about_update_now: "Update Now",
    about_releases: "Releases",
    preview_copy: "Copy",
    preview_copy_text: "Plain Text",
    preview_copy_ocr: "Copy OCR",
    preview_save_png: "Save PNG",
    preview_open_url: "Open",
    preview_copy_path: "Copy Path",
    preview_convert_color: "Convert",
    preview_reveal: "Reveal",
    preview_sensitive_hint: "Sensitive content hidden",
    search_placeholder: "Search…",
    shelf_title: "Drop Shelf",
    shelf_drag_all: "Drag All",
    notif_all_read: "Mark Read",
    act_clear: "Clear",
};

#[inline]
#[allow(dead_code)]
pub const fn strings(locale: Locale) -> &'static UiStrings {
    match locale {
        Locale::ZhCn => &ZH,
        Locale::EnUs => &EN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zh_and_en_strings_are_non_empty_and_concise() {
        for s in [&ZH, &EN] {
            assert!(!s.app_name.is_empty());
            assert!(!s.clear_title.is_empty());
            assert!(!s.preview_copy.is_empty());
            assert!(s.storage_limit.chars().count() <= 16);
            assert!(s.perf_memory.chars().count() <= 16);
        }
    }
}
