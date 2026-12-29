use crate::config::TriggerConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IslandVisibility {
    Pill,
    Expanded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerAction {
    None,
    ShowMicroCue,
    HideMicroCue,
    Expand { monitor_x: i32 },
    CollapseToPill,
}

/// Pure, deterministic state machine for PRD Section 5.1:
/// - Top hot-zone dwell timer (default 160ms)
/// - Upward flick velocity threshold (skip dwell when flicking rapidly into top edge)
/// - Fullscreen / RDP anti-mis-trigger mute
/// - Auto-hide delay when cursor leaves island & preview (unless pinned or searching)
pub struct EdgeTriggerStateMachine {
    config: TriggerConfig,
    visibility: IslandVisibility,
    entered_hotzone_at_ms: Option<u64>,
    left_island_at_ms: Option<u64>,
    last_y: Option<i32>,
    last_ts_ms: Option<u64>,
    fullscreen_active: bool,
    rdp_active: bool,
    preview_pinned: bool,
    search_focused: bool,
    /// True when expanded explicitly (global hotkey, tray click, or pill click) rather than
    /// via top-edge hover; suppresses cursor-leave auto-collapse so moving the mouse toward the
    /// newly opened panel never closes it unexpectedly.
    explicit_open: bool,
}

impl EdgeTriggerStateMachine {
    pub fn new(config: TriggerConfig) -> Self {
        Self {
            config,
            visibility: IslandVisibility::Pill,
            entered_hotzone_at_ms: None,
            left_island_at_ms: None,
            last_y: None,
            last_ts_ms: None,
            fullscreen_active: false,
            rdp_active: false,
            preview_pinned: false,
            search_focused: false,
            explicit_open: false,
        }
    }

    pub fn update_config(&mut self, config: TriggerConfig) {
        self.config = config;
        self.reset_pointer();
    }

    pub fn reset_pointer(&mut self) {
        self.entered_hotzone_at_ms = None;
        self.left_island_at_ms = None;
        self.last_y = None;
        self.last_ts_ms = None;
    }

    pub fn visibility(&self) -> IslandVisibility {
        self.visibility
    }

    pub fn is_explicit_open(&self) -> bool {
        self.visibility == IslandVisibility::Expanded && self.explicit_open
    }

    pub fn set_visibility(&mut self, visibility: IslandVisibility) {
        self.visibility = visibility;
        self.entered_hotzone_at_ms = None;
        self.left_island_at_ms = None;
        self.explicit_open = false;
    }

    /// Transitions to Expanded while recording whether the open was explicit (hotkey / click)
    /// or hover-driven (top edge dwell / flick).
    pub fn set_expanded_explicit(&mut self, explicit: bool) {
        self.visibility = IslandVisibility::Expanded;
        self.entered_hotzone_at_ms = None;
        self.left_island_at_ms = None;
        self.explicit_open = explicit;
    }

    pub fn set_environment(&mut self, fullscreen_active: bool, rdp_active: bool) {
        self.fullscreen_active = fullscreen_active;
        self.rdp_active = rdp_active;
        if self.is_edge_muted() {
            self.entered_hotzone_at_ms = None;
        }
    }

    pub fn set_interaction_locks(&mut self, preview_pinned: bool, search_focused: bool) {
        self.preview_pinned = preview_pinned;
        self.search_focused = search_focused;
        if preview_pinned || search_focused {
            self.left_island_at_ms = None;
        }
    }

    pub fn is_edge_muted(&self) -> bool {
        !self.config.enabled
            || (self.config.disable_in_fullscreen && self.fullscreen_active)
            || (self.config.disable_in_rdp && self.rdp_active)
    }

    /// Returns `0.0..=1.0` dwell progress while hovering in the top hot-zone before expansion.
    pub fn dwell_progress(&self, now_ms: u64) -> f32 {
        if self.visibility != IslandVisibility::Pill || self.is_edge_muted() {
            return 0.0;
        }
        let Some(entered) = self.entered_hotzone_at_ms else {
            return 0.0;
        };
        if self.config.dwell_ms == 0 {
            return 1.0;
        }
        (now_ms.saturating_sub(entered) as f32 / self.config.dwell_ms as f32).clamp(0.0, 1.0)
    }

    /// Processes a cursor move relative to the active monitor's top edge (`rel_y >= 0`).
    pub fn on_cursor_move(
        &mut self,
        monitor_x: i32,
        rel_y: i32,
        monitor_width: i32,
        inside_island_bounds: bool,
        now_ms: u64,
    ) -> TriggerAction {
        let velocity_up = match (self.last_y, self.last_ts_ms) {
            (Some(py), Some(pt)) if now_ms > pt => {
                let dy = (py - rel_y) as f32; // positive = moving upward
                let dt = (now_ms - pt) as f32 / 1000.0;
                if dt > 0.0 { dy / dt } else { 0.0 }
            }
            _ => 0.0,
        };
        self.last_y = Some(rel_y);
        self.last_ts_ms = Some(now_ms);

        let edge = self.config.edge_contains(monitor_x, rel_y, monitor_width);
        // Auto-hide tracking when expanded
        if self.visibility == IslandVisibility::Expanded {
            if self.explicit_open || inside_island_bounds || (self.config.enabled && edge) {
                self.left_island_at_ms = None;
            } else if !self.preview_pinned && !self.search_focused {
                let left_at = *self.left_island_at_ms.get_or_insert(now_ms);
                if now_ms.saturating_sub(left_at) >= self.config.auto_hide_ms {
                    self.visibility = IslandVisibility::Pill;
                    self.left_island_at_ms = None;
                    return TriggerAction::CollapseToPill;
                }
            }
            return TriggerAction::None;
        }

        // Edge trigger check when collapsed
        if self.is_edge_muted() {
            return TriggerAction::None;
        }

        // Once the cursor enters the top hot-zone, keep a small vertical exit hysteresis
        // (+8px) matching the rendered edge bar height (including taller/wider customized bars)
        // so 1-4px vertical jitter while hovering the bar never causes rapid flickering.
        let in_edge_with_hysteresis = if edge {
            true
        } else if self.entered_hotzone_at_ms.is_some()
            && self.config.enabled
            && !(self.config.show_icon && self.config.icon_only)
        {
            let (left, width) = self.config.edge_bounds(monitor_width);
            let max_y = self
                .config
                .edge_height_px
                .max(if !self.config.show_icon && self.config.show_edge_bar {
                    self.config.edge_bar_height_px + 2
                } else {
                    0
                })
                + 8;
            let in_zone_x = monitor_x >= left && monitor_x < left + width;
            let in_bar_x = if !self.config.show_icon && self.config.show_edge_bar {
                let (bl, bw) = self.config.edge_bar_bounds(monitor_width);
                monitor_x >= bl && monitor_x < bl + bw
            } else {
                false
            };
            rel_y >= 0 && rel_y <= max_y && (in_zone_x || in_bar_x)
        } else {
            false
        };

        let in_hotzone = in_edge_with_hysteresis || (self.config.show_icon && inside_island_bounds);
        if in_hotzone {
            // Fast upward flick triggers immediately without waiting for dwell
            if edge && self.config.flick_enabled && velocity_up >= self.config.flick_velocity_px_per_sec {
                self.visibility = IslandVisibility::Expanded;
                self.explicit_open = false;
                self.entered_hotzone_at_ms = None;
                return TriggerAction::Expand { monitor_x };
            }

            if let Some(entered) = self.entered_hotzone_at_ms {
                if now_ms.saturating_sub(entered) >= self.config.dwell_ms {
                    self.visibility = IslandVisibility::Expanded;
                    self.explicit_open = false;
                    self.entered_hotzone_at_ms = None;
                    return TriggerAction::Expand { monitor_x };
                }
                TriggerAction::None
            } else {
                self.entered_hotzone_at_ms = Some(now_ms);
                if self.config.dwell_ms == 0 {
                    self.visibility = IslandVisibility::Expanded;
                    self.explicit_open = false;
                    self.entered_hotzone_at_ms = None;
                    TriggerAction::Expand { monitor_x }
                } else {
                    TriggerAction::ShowMicroCue
                }
            }
        } else if self.entered_hotzone_at_ms.is_some() {
            self.entered_hotzone_at_ms = None;
            TriggerAction::HideMicroCue
        } else {
            TriggerAction::None
        }
    }

    /// Periodic lightweight tick (only needed while dwelling or auto-hiding).
    pub fn on_tick(&mut self, monitor_x: i32, now_ms: u64) -> TriggerAction {
        if self.visibility == IslandVisibility::Pill {
            if !self.is_edge_muted() {
                if let Some(entered) = self.entered_hotzone_at_ms {
                    if now_ms.saturating_sub(entered) >= self.config.dwell_ms {
                        self.visibility = IslandVisibility::Expanded;
                        self.explicit_open = false;
                        self.entered_hotzone_at_ms = None;
                        return TriggerAction::Expand { monitor_x };
                    }
                }
            }
        } else if let Some(left_at) = self.left_island_at_ms {
            if !self.explicit_open
                && !self.preview_pinned
                && !self.search_focused
                && now_ms.saturating_sub(left_at) >= self.config.auto_hide_ms
            {
                self.visibility = IslandVisibility::Pill;
                self.left_island_at_ms = None;
                return TriggerAction::CollapseToPill;
            }
        }
        TriggerAction::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dwell_and_flick_and_fullscreen_mute_work() {
        let mut sm = EdgeTriggerStateMachine::new(TriggerConfig::default());

        // Casual slow entry shows micro cue, then expands after 160ms
        assert_eq!(sm.on_cursor_move(500, 3, 1920, false, 100), TriggerAction::ShowMicroCue);
        assert_eq!(sm.on_tick(500, 200), TriggerAction::None);
        assert_eq!(sm.on_tick(500, 260), TriggerAction::Expand { monitor_x: 500 });

        // Leaving island starts auto-hide; pinned prevents collapse
        sm.set_interaction_locks(true, false);
        assert_eq!(sm.on_cursor_move(500, 300, 1920, false, 300), TriggerAction::None);
        assert_eq!(sm.on_tick(500, 900), TriggerAction::None);

        // Unpinning collapses after 350ms
        sm.set_interaction_locks(false, false);
        sm.on_cursor_move(500, 300, 1920, false, 1000);
        assert_eq!(sm.on_tick(500, 1350), TriggerAction::CollapseToPill);

        // Fullscreen disables edge trigger
        sm.set_environment(true, false);
        assert_eq!(sm.on_cursor_move(500, 2, 1920, false, 1400), TriggerAction::None);

        // Exiting fullscreen allows fast upward flick
        sm.set_environment(false, false);
        sm.on_cursor_move(500, 120, 1920, false, 1500);
        assert_eq!(
            sm.on_cursor_move(500, 2, 1920, false, 1540),
            TriggerAction::Expand { monitor_x: 500 }
        );
    }

    #[test]
    fn hidden_icon_respects_zone_and_mode_changes_cancel_dwell() {
        let mut cfg = TriggerConfig { show_icon: false, anchor_percent: 25,
            edge_width_px: 160, flick_enabled: false, ..Default::default() };
        let mut sm = EdgeTriggerStateMachine::new(cfg.clone());
        assert_eq!(sm.on_cursor_move(500, 0, 1000, false, 0), TriggerAction::None);
        assert_eq!(sm.on_cursor_move(250, 22, 1000, true, 1), TriggerAction::None);
        assert_eq!(sm.on_cursor_move(250, 0, 1000, false, 10), TriggerAction::ShowMicroCue);
        cfg.enabled = false;
        cfg.show_icon = true;
        sm.update_config(cfg.clone());
        assert_eq!(sm.on_tick(250, 500), TriggerAction::None);
        assert_eq!(sm.on_cursor_move(250, 0, 1000, true, 501), TriggerAction::None);
        cfg.enabled = true;
        sm.update_config(cfg);
        assert_eq!(sm.on_cursor_move(250, 24, 1000, true, 600), TriggerAction::ShowMicroCue);
        assert_eq!(sm.on_tick(250, 760), TriggerAction::Expand { monitor_x: 250 });
    }

    #[test]
    fn old_configs_keep_full_width_and_clamp_zone_at_monitor_edges() {
        let mut cfg: TriggerConfig = serde_json::from_str(r#"{"enabled":false,"dwell_ms":280}"#).unwrap();
        assert!(cfg.show_icon && !cfg.enabled);
        assert_eq!(cfg.dwell_ms, 280);
        assert!(cfg.edge_contains(0, 5, 1920) && cfg.edge_contains(1919, 0, 1920));
        cfg.anchor_percent = 100;
        cfg.edge_width_px = 80;
        assert!(cfg.edge_contains(920, 5, 1000));
        assert!(!cfg.edge_contains(919, 0, 1000));
        assert!(!cfg.edge_contains(920, 6, 1000));
        assert!(cfg.edge_contains(0, 0, 60));
    }

    #[test]
    fn icon_only_disables_edge_even_for_fast_flicks_but_never_strands_hidden_mode() {
        let mut cfg = TriggerConfig { icon_only: true, dwell_ms: 0, ..Default::default() };
        let mut sm = EdgeTriggerStateMachine::new(cfg.clone());
        sm.on_cursor_move(320, 100, 640, false, 0);
        assert_eq!(sm.on_cursor_move(320, 0, 640, false, 5), TriggerAction::None);
        assert_eq!(sm.on_cursor_move(320, 24, 640, true, 10), TriggerAction::Expand { monitor_x: 320 });
        cfg.show_icon = false;
        sm.set_visibility(IslandVisibility::Pill);
        sm.update_config(cfg);
        assert_eq!(sm.on_cursor_move(320, 0, 640, false, 15), TriggerAction::Expand { monitor_x: 320 });
    }

    #[test]
    fn show_edge_bar_defaults_true_and_dwell_progress_advances() {
        let cfg: TriggerConfig = serde_json::from_str(r#"{"show_icon":false,"dwell_ms":200}"#).unwrap();
        assert!(cfg.show_edge_bar);
        assert!(cfg.has_visible_collapsed_surface());
        assert_eq!(cfg.edge_bounds(1920), (0, 1920));

        let custom = TriggerConfig {
            show_icon: false,
            show_edge_bar: true,
            anchor_percent: 25,
            edge_width_px: 200,
            dwell_ms: 200,
            flick_enabled: false,
            ..Default::default()
        };
        assert_eq!(custom.edge_bounds(1000), (150, 200));

        let mut sm = EdgeTriggerStateMachine::new(custom);
        assert_eq!(sm.dwell_progress(100), 0.0);
        assert_eq!(sm.on_cursor_move(250, 2, 1000, false, 100), TriggerAction::ShowMicroCue);
        assert!((sm.dwell_progress(150) - 0.25).abs() < 0.01);
        assert!((sm.dwell_progress(200) - 0.50).abs() < 0.01);
        assert_eq!(sm.on_cursor_move(250, 80, 1000, false, 220), TriggerAction::HideMicroCue);
        assert_eq!(sm.dwell_progress(220), 0.0);
    }

    #[test]
    fn edge_hover_hysteresis_prevents_micro_jitter_flicker() {
        let cfg = TriggerConfig {
            show_icon: false,
            show_edge_bar: true,
            edge_height_px: 4,
            dwell_ms: 200,
            flick_enabled: false,
            ..Default::default()
        };
        let mut sm = EdgeTriggerStateMachine::new(cfg);
        assert_eq!(sm.on_cursor_move(500, 2, 1920, false, 100), TriggerAction::ShowMicroCue);
        // Micro-jitter down to y=8 (still visually over the blue bar) must NOT flicker-cancel
        assert_eq!(sm.on_cursor_move(500, 8, 1920, false, 140), TriggerAction::None);
        assert!(sm.dwell_progress(140) > 0.15);
        // Moving clearly away (y=24) cleanly hides micro-cue
        assert_eq!(sm.on_cursor_move(500, 24, 1920, false, 160), TriggerAction::HideMicroCue);
        assert_eq!(sm.dwell_progress(160), 0.0);
    }

    #[test]
    fn explicit_hotkey_expand_does_not_collapse_on_cursor_move_outside() {
        let mut sm = EdgeTriggerStateMachine::new(TriggerConfig::default());
        sm.set_expanded_explicit(true);
        assert!(sm.is_explicit_open());

        // Moving mouse anywhere outside island bounds must NOT start auto-hide or collapse
        assert_eq!(sm.on_cursor_move(900, 600, 1920, false, 100), TriggerAction::None);
        assert_eq!(sm.on_cursor_move(910, 580, 1920, false, 600), TriggerAction::None);
        assert_eq!(sm.on_tick(910, 2_000), TriggerAction::None);
        assert_eq!(sm.visibility(), IslandVisibility::Expanded);

        // Collapsing resets explicit_open so subsequent edge hovers still auto-hide normally
        sm.set_visibility(IslandVisibility::Pill);
        assert!(!sm.is_explicit_open());
        sm.set_expanded_explicit(false);
        assert_eq!(sm.on_cursor_move(900, 600, 1920, false, 2_100), TriggerAction::None);
        assert_eq!(sm.on_tick(900, 2_600), TriggerAction::CollapseToPill);
    }
}
