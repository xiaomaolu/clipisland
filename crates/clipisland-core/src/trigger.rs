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
        }
    }

    pub fn update_config(&mut self, config: TriggerConfig) {
        self.config = config;
    }

    pub fn visibility(&self) -> IslandVisibility {
        self.visibility
    }

    pub fn set_visibility(&mut self, visibility: IslandVisibility) {
        self.visibility = visibility;
        self.entered_hotzone_at_ms = None;
        self.left_island_at_ms = None;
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

    /// Processes a cursor move relative to the active monitor's top edge (`rel_y >= 0`).
    pub fn on_cursor_move(
        &mut self,
        monitor_x: i32,
        rel_y: i32,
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

        // Auto-hide tracking when expanded
        if self.visibility == IslandVisibility::Expanded {
            if inside_island_bounds || rel_y <= self.config.edge_height_px {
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

        let in_hotzone = rel_y >= 0 && rel_y <= self.config.edge_height_px;
        if in_hotzone {
            // Fast upward flick triggers immediately without waiting for dwell
            if self.config.flick_enabled && velocity_up >= self.config.flick_velocity_px_per_sec {
                self.visibility = IslandVisibility::Expanded;
                self.entered_hotzone_at_ms = None;
                return TriggerAction::Expand { monitor_x };
            }

            if let Some(entered) = self.entered_hotzone_at_ms {
                if now_ms.saturating_sub(entered) >= self.config.dwell_ms {
                    self.visibility = IslandVisibility::Expanded;
                    self.entered_hotzone_at_ms = None;
                    return TriggerAction::Expand { monitor_x };
                }
                TriggerAction::None
            } else {
                self.entered_hotzone_at_ms = Some(now_ms);
                if self.config.dwell_ms == 0 {
                    self.visibility = IslandVisibility::Expanded;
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
                        self.entered_hotzone_at_ms = None;
                        return TriggerAction::Expand { monitor_x };
                    }
                }
            }
        } else if let Some(left_at) = self.left_island_at_ms {
            if !self.preview_pinned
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
        assert_eq!(sm.on_cursor_move(500, 3, false, 100), TriggerAction::ShowMicroCue);
        assert_eq!(sm.on_tick(500, 200), TriggerAction::None);
        assert_eq!(sm.on_tick(500, 260), TriggerAction::Expand { monitor_x: 500 });

        // Leaving island starts auto-hide; pinned prevents collapse
        sm.set_interaction_locks(true, false);
        assert_eq!(sm.on_cursor_move(500, 300, false, 300), TriggerAction::None);
        assert_eq!(sm.on_tick(500, 900), TriggerAction::None);

        // Unpinning collapses after 350ms
        sm.set_interaction_locks(false, false);
        sm.on_cursor_move(500, 300, false, 1000);
        assert_eq!(sm.on_tick(500, 1350), TriggerAction::CollapseToPill);

        // Fullscreen disables edge trigger
        sm.set_environment(true, false);
        assert_eq!(sm.on_cursor_move(500, 2, false, 1400), TriggerAction::None);

        // Exiting fullscreen allows fast upward flick
        sm.set_environment(false, false);
        sm.on_cursor_move(500, 120, false, 1500);
        assert_eq!(
            sm.on_cursor_move(500, 2, false, 1540),
            TriggerAction::Expand { monitor_x: 500 }
        );
    }
}
