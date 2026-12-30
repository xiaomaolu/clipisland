//! Single canonical registry for all custom Win32 `WM_APP` message IDs across ClipIsland.
//!
//! Keeping every custom window message in one module prevents accidental ID collisions
//! between background workers, popups, and child views.

use windows::Win32::UI::WindowsAndMessaging::WM_APP;

// System tray & edge trigger
pub const WM_TRAY_ICON: u32 = WM_APP + 10;
pub const WM_EDGE_CURSOR: u32 = WM_APP + 20;
pub const WM_CAPTURE_READY: u32 = WM_APP + 21;
pub const WM_OCR_READY: u32 = WM_APP + 22;
pub const WM_PREVIEW_BMP_READY: u32 = WM_APP + 23;
pub const WM_UPDATE_EVENT: u32 = WM_APP + 24;
pub const WM_NOTIFICATIONS_UPDATED: u32 = WM_APP + 25;
pub const WM_DESKTOP_ZONES_UPDATED: u32 = WM_APP + 27;
pub const WM_FS_STATE_CHANGED: u32 = WM_APP + 28;
pub const WM_ANIM_VSYNC: u32 = WM_APP + 29;

// Settings window -> main island owner IPC
pub const WM_SETTINGS_APPLIED: u32 = WM_APP + 30;
pub const WM_SETTINGS_ACTION_REBUILD_FTS: u32 = WM_APP + 31;
pub const WM_SETTINGS_ACTION_CLEAR_THUMBS: u32 = WM_APP + 32;
pub const WM_SETTINGS_ACTION_EXPORT_CSV: u32 = WM_APP + 33;
pub const WM_SETTINGS_ACTION_CHECK_UPDATE: u32 = WM_APP + 34;
pub const WM_SETTINGS_ACTION_APPLY_UPDATE: u32 = WM_APP + 35;
pub const WM_SETTINGS_ACTION_OPEN_RELEASES: u32 = WM_APP + 36;
pub const WM_SETTINGS_ACTION_OPEN_TRIGGER_OVERLAY: u32 = WM_APP + 37;
pub const WM_SETTINGS_HOTKEY_RECORDING: u32 = WM_APP + 38;
pub const WM_SETTINGS_ACTION_TEST_NOTIFICATION: u32 = WM_APP + 39;
pub const WM_SETTINGS_ACTION_RESET_ZONES: u32 = WM_APP + 41;
pub const WM_SETTINGS_ACTION_RESTORE_DESKTOP_ICONS: u32 = WM_APP + 42;
pub const WM_SETTINGS_ACTION_CLEAR_PREVIEW: u32 = WM_APP + 43;
pub const WM_SETTINGS_ACTION_CLEAR_EXECUTE: u32 = WM_APP + 44;
pub const WM_SETTINGS_ACTION_PICK_POPUP: u32 = WM_APP + 57;
pub const WM_SETTINGS_ACTION_NOTES: u32 = WM_APP + 60;
pub const WM_SETTINGS_ACTION_FILE_SEARCH: u32 = WM_APP + 62;

// Overlays, shell icons, and telemetry workers
pub const WM_TRIGGER_OVERLAY_CHANGED: u32 = WM_APP + 45;
pub const WM_TRIGGER_OVERLAY_CLOSED: u32 = WM_APP + 46;
pub const WM_SHELL_ICON_READY: u32 = WM_APP + 47;
pub const WM_WIDGET_NET_SAMPLE: u32 = WM_APP + 50;
pub const WM_WIDGET_DETAIL_ACTION: u32 = WM_APP + 52;
pub const WM_SYS_SAMPLE: u32 = WM_APP + 53;
pub const WM_WEATHER_UPDATED: u32 = WM_APP + 54;
pub const WM_PERF_STATS_READY: u32 = WM_APP + 55;
pub const WM_ZONE_EDITOR_ACTION: u32 = WM_APP + 56;
pub const WM_POPUP_BLOCKED: u32 = WM_APP + 58;
pub const WM_POPUP_PICKED: u32 = WM_APP + 59;
pub const WM_FILE_SEARCH_READY: u32 = WM_APP + 61;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn all_custom_window_messages_are_unique() {
        let all = [
            WM_TRAY_ICON,
            WM_EDGE_CURSOR,
            WM_CAPTURE_READY,
            WM_OCR_READY,
            WM_PREVIEW_BMP_READY,
            WM_UPDATE_EVENT,
            WM_NOTIFICATIONS_UPDATED,
            WM_DESKTOP_ZONES_UPDATED,
            WM_FS_STATE_CHANGED,
            WM_ANIM_VSYNC,
            WM_SETTINGS_APPLIED,
            WM_SETTINGS_ACTION_REBUILD_FTS,
            WM_SETTINGS_ACTION_CLEAR_THUMBS,
            WM_SETTINGS_ACTION_EXPORT_CSV,
            WM_SETTINGS_ACTION_CHECK_UPDATE,
            WM_SETTINGS_ACTION_APPLY_UPDATE,
            WM_SETTINGS_ACTION_OPEN_RELEASES,
            WM_SETTINGS_ACTION_OPEN_TRIGGER_OVERLAY,
            WM_SETTINGS_HOTKEY_RECORDING,
            WM_SETTINGS_ACTION_TEST_NOTIFICATION,
            WM_SETTINGS_ACTION_RESET_ZONES,
            WM_SETTINGS_ACTION_RESTORE_DESKTOP_ICONS,
            WM_SETTINGS_ACTION_CLEAR_PREVIEW,
            WM_SETTINGS_ACTION_CLEAR_EXECUTE,
            WM_SETTINGS_ACTION_PICK_POPUP,
            WM_SETTINGS_ACTION_NOTES,
            WM_SETTINGS_ACTION_FILE_SEARCH,
            WM_TRIGGER_OVERLAY_CHANGED,
            WM_TRIGGER_OVERLAY_CLOSED,
            WM_SHELL_ICON_READY,
            WM_WIDGET_NET_SAMPLE,
            WM_WIDGET_DETAIL_ACTION,
            WM_SYS_SAMPLE,
            WM_WEATHER_UPDATED,
            WM_PERF_STATS_READY,
            WM_ZONE_EDITOR_ACTION,
            WM_POPUP_BLOCKED,
            WM_POPUP_PICKED,
            WM_FILE_SEARCH_READY,
        ];
        let set: HashSet<u32> = all.into_iter().collect();
        assert_eq!(set.len(), all.len(), "duplicate WM_APP message ID detected");
    }
}
