#![cfg_attr(not(windows), allow(dead_code))]

use clipisland_core::calendar::{
    format_day_key, local_day_bounds_ms, local_day_part_bounds_ms, local_hour_bounds_ms,
    shift_day, shift_month, today_local_ymd, CalendarDaySummary, DayContextDigest, DayPart,
};
use clipisland_core::config::LayoutMode;
use clipisland_core::file_search::{FileSearchHit, FileSearchStatus};
use clipisland_core::model::{ClipboardItem, ItemType, ListQuery, SortOrder};
use clipisland_core::notifications::SystemNotification;
use clipisland_core::shelf::ShelfItem;
use clipisland_core::trigger::IslandVisibility;
use std::collections::{HashMap, HashSet};

/// Unified concentric corner-radius design tokens (logical DIPs) shared across
/// the Dynamic Island panel, preview popover, settings window, and trigger HUD.
///
/// Follows the concentric nesting rule (`inner = max(outer - padding, min)`)
/// so desktop surfaces stay crisp and structured instead of bloated:
/// - `PANEL` (`14px`): expanded main panel, preview popover, floating HUD, widget default
/// - `CARD` (`10px`): horizontal cards, preview media canvas, settings cards & dropdown menus
/// - `ITEM` (`8px`): vertical list selection/hover rows, widget list rows, card swatches
/// - `CONTROL` (`6px`): filter tabs, buttons, icon hover pills, OTP chips, segmented tracks, sidebar tabs
/// - `CONTROL_INNER` (`4px`): segmented active thumb (`CONTROL - 2px`), list thumbnails, image badges
/// - `pill(height)`: full capsule (`height / 2`) reserved for collapsed Dynamic Island / notification pills & switches
pub struct UiRadius;

impl UiRadius {
    pub const PANEL: f32 = 14.0;
    pub const PANEL_INNER_HL: f32 = Self::PANEL - 1.0;
    pub const CARD: f32 = 10.0;
    pub const ITEM: f32 = 8.0;
    pub const CONTROL: f32 = 6.0;
    pub const CONTROL_INNER: f32 = 4.0;

    #[inline]
    pub const fn pill(height: f32) -> f32 {
        height * 0.5
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IslandView {
    #[default]
    Clipboard,
    Calendar,
    Notifications,
    Shelf,
    Files,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotifFilter {
    #[default]
    All,
    Unread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterTab {
    All,
    Text,
    Image,
    Link,
    File,
    Favorite,
}

impl FilterTab {
    pub const ALL: [FilterTab; 6] = [
        FilterTab::All,
        FilterTab::Text,
        FilterTab::Image,
        FilterTab::Link,
        FilterTab::File,
        FilterTab::Favorite,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            FilterTab::All => "全部",
            FilterTab::Text => "文本",
            FilterTab::Image => "图片",
            FilterTab::Link => "链接",
            FilterTab::File => "文件",
            FilterTab::Favorite => "收藏",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowAction {
    Preview,
    Pin,
    Favorite,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HoverTarget {
    #[default]
    None,
    HeaderClipboard,
    HeaderCalendar,
    HeaderShelf,
    HeaderFiles,
    HeaderNotifications,
    FilesEnableBtn,
    FilesRebuildBtn,
    FilesRow(usize),
    FileSearchHistory(usize),
    HeaderPause,
    HeaderBatch,
    HeaderClear,
    HeaderSettings,
    HeaderCollapse,
    SearchClear,
    SearchAll,
    UnifiedTab(usize),
    UnifiedRow(usize),
    FilterTab(usize),
    SortBtn,
    CalPrevDay,
    CalNextDay,
    CalToday,
    CalToggleGrid,
    CalTagAdd,
    CalNightlyDigest,
    CalDayPart(usize),
    CalHourBar(u8),
    CalGridPrevMonth,
    CalGridNextMonth,
    CalGridCell(usize),
    NotifFilter(usize),
    NotifMarkAllRead,
    NotifClearAll,
    NotifRow(usize),
    NotifDismiss(usize),
    NotifCopyOtp(usize),
    ShelfDragAll,
    ShelfClearAll,
    ShelfRow(usize),
    ShelfRemove(usize),
    Row(usize),
    RowAction(usize, RowAction),
    PreviewClose,
    PreviewCopyPrimary,
    PreviewCopySecondary,
    PreviewReveal,
    PreviewBody,
    BannerUndo,
}

impl HoverTarget {
    pub fn is_preview(self) -> bool {
        matches!(
            self,
            HoverTarget::PreviewClose
                | HoverTarget::PreviewCopyPrimary
                | HoverTarget::PreviewCopySecondary
                | HoverTarget::PreviewReveal
                | HoverTarget::PreviewBody
        )
    }
}

/// macOS Dynamic Island obsidian palette (default) + optional Light theme.
/// Concentric radii: 26px outer island -> 14px list rows -> 8px buttons/thumbs.
#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub island_bg: [f32; 4],
    pub island_border: [f32; 4],
    pub island_inner_hl: [f32; 4],
    pub row_hover: [f32; 4],
    pub row_selected: [f32; 4],
    pub btn_hover: [f32; 4],
    pub ink_primary: [f32; 4],
    pub ink_secondary: [f32; 4],
    pub ink_muted: [f32; 4],
    pub hairline: [f32; 4],
    pub accent: [f32; 4],
    pub accent_soft: [f32; 4],
    pub status_ok: [f32; 4],
    pub status_warn: [f32; 4],
    pub status_danger: [f32; 4],
}

impl ThemePalette {
    /// macOS Dynamic Island Obsidian black — crisp on both light and dark wallpapers.
    pub const OBSIDIAN: Self = Self {
        island_bg: [0.047, 0.051, 0.063, 1.0],
        island_border: [1.0, 1.0, 1.0, 0.14],
        island_inner_hl: [1.0, 1.0, 1.0, 0.07],
        row_hover: [1.0, 1.0, 1.0, 0.065],
        row_selected: [1.0, 1.0, 1.0, 0.115],
        btn_hover: [1.0, 1.0, 1.0, 0.12],
        ink_primary: [0.965, 0.972, 0.985, 1.0],
        ink_secondary: [0.920, 0.935, 0.960, 0.72],
        ink_muted: [0.870, 0.895, 0.930, 0.48],
        hairline: [1.0, 1.0, 1.0, 0.085],
        accent: [0.239, 0.569, 1.0, 1.0],
        accent_soft: [0.239, 0.569, 1.0, 0.18],
        status_ok: [0.204, 0.827, 0.600, 1.0],
        status_warn: [0.984, 0.749, 0.141, 1.0],
        status_danger: [1.0, 0.376, 0.376, 1.0],
    };

    /// Keep alias for Settings window compatibility.
    pub const DARK: Self = Self::OBSIDIAN;

    pub const LIGHT: Self = Self {
        island_bg: [1.0, 1.0, 1.0, 1.0],
        island_border: [0.059, 0.090, 0.165, 0.12],
        island_inner_hl: [1.0, 1.0, 1.0, 0.96],
        row_hover: [0.059, 0.090, 0.165, 0.045],
        row_selected: [0.059, 0.090, 0.165, 0.082],
        btn_hover: [0.059, 0.090, 0.165, 0.075],
        ink_primary: [0.075, 0.086, 0.110, 1.0],
        ink_secondary: [0.075, 0.086, 0.110, 0.66],
        ink_muted: [0.075, 0.086, 0.110, 0.48],
        hairline: [0.059, 0.090, 0.165, 0.08],
        accent: [0.114, 0.392, 0.847, 1.0],
        accent_soft: [0.114, 0.392, 0.847, 0.12],
        status_ok: [0.020, 0.588, 0.412, 1.0],
        status_warn: [0.851, 0.467, 0.024, 1.0],
        status_danger: [0.863, 0.149, 0.149, 1.0],
    };
}

/// Interruptible, momentum-preserving spring physics animation state for macOS Dynamic Island:
/// - `expand_t` + `expand_vel`: critically-damped / slightly underdamped spring (subtle 1.2% bounce on expand, crisp damped on collapse)
/// - `toast_t` + `toast_vel`: compact icon pill <-> Live-Activity toast pill
/// - `notif_banner_t` + `notif_banner_vel`: Live-Activity Windows notification banner pill
/// - `pill_hover_t` + `pill_hover_vel`: subtle breathing enlargement on icon pill hover
/// - `preview_t` + `preview_vel`: side/bottom preview popover slide + fade
/// - `cue_t`: top hot-zone dwell accent feedback
/// - `sel_y` / `sel_x` / `scroll_visual`: silky exponential glide for vertical/horizontal selection and pixel-smooth scrolling
/// - `refill_from_idx` / `refill_offset`: smooth slide-in refill when a card or row is deleted
/// - `preview_w_vis` / `preview_h_vis` / `preview_zoom_vis`: damped lightbox aspect-ratio morph & wheel zoom
#[derive(Debug, Clone)]
pub struct IslandAnimState {
    pub expand_t: f32,
    pub expand_vel: f32,
    pub expand_target: f32,
    pub toast_t: f32,
    pub toast_vel: f32,
    pub toast_target: f32,
    pub notif_banner_t: f32,
    pub notif_banner_vel: f32,
    pub notif_banner_target: f32,
    pub pill_hover_t: f32,
    pub pill_hover_vel: f32,
    pub pill_hover_target: f32,
    pub preview_t: f32,
    pub preview_vel: f32,
    pub preview_target: f32,
    pub cue_t: f32,
    pub cue_target: f32,
    pub dwell_progress: f32,
    pub sel_y: f32,
    pub sel_y_initialized: bool,
    pub sel_x: f32,
    pub sel_x_initialized: bool,
    pub scroll_visual: f32,
    pub scroll_visual_initialized: bool,
    pub refill_from_idx: Option<usize>,
    pub refill_offset: f32,
    pub preview_w_vis: f32,
    pub preview_h_vis: f32,
    pub preview_size_initialized: bool,
    pub preview_zoom_vis: f32,
    pub preview_pan_x_vis: f32,
    pub preview_pan_y_vis: f32,
}

impl Default for IslandAnimState {
    fn default() -> Self {
        Self {
            expand_t: 0.0,
            expand_vel: 0.0,
            expand_target: 0.0,
            toast_t: 0.0,
            toast_vel: 0.0,
            toast_target: 0.0,
            notif_banner_t: 0.0,
            notif_banner_vel: 0.0,
            notif_banner_target: 0.0,
            pill_hover_t: 0.0,
            pill_hover_vel: 0.0,
            pill_hover_target: 0.0,
            preview_t: 0.0,
            preview_vel: 0.0,
            preview_target: 0.0,
            cue_t: 0.0,
            cue_target: 0.0,
            dwell_progress: 0.0,
            sel_y: 0.0,
            sel_y_initialized: false,
            sel_x: 0.0,
            sel_x_initialized: false,
            scroll_visual: 0.0,
            scroll_visual_initialized: false,
            refill_from_idx: None,
            refill_offset: 0.0,
            preview_w_vis: 0.0,
            preview_h_vis: 0.0,
            preview_size_initialized: false,
            preview_zoom_vis: 1.0,
            preview_pan_x_vis: 0.0,
            preview_pan_y_vis: 0.0,
        }
    }
}

impl IslandAnimState {
    /// Triggers a smooth 1-slot refill slide-in for all items at or after `from_idx`.
    #[inline]
    pub fn trigger_refill(&mut self, from_idx: usize) {
        self.refill_from_idx = Some(from_idx);
        self.refill_offset = 1.0;
    }

    #[inline]
    pub fn clear_refill(&mut self) {
        self.refill_from_idx = None;
        self.refill_offset = 0.0;
    }

    #[inline]
    pub fn reset_preview_motion(&mut self) {
        self.preview_size_initialized = false;
        self.preview_zoom_vis = 1.0;
        self.preview_pan_x_vis = 0.0;
        self.preview_pan_y_vis = 0.0;
    }

    /// Advances spring physics & glide animations by `dt_secs`. Returns `true` if another frame is needed.
    #[cfg(test)]
    pub fn step(&mut self, dt_secs: f32, sel_target_y: Option<f32>, instant: bool) -> bool {
        self.step_with_scroll(dt_secs, sel_target_y, None, instant)
    }

    /// Advances spring physics, selection highlight, and smooth pixel scroll offset.
    pub fn step_with_scroll(
        &mut self,
        dt_secs: f32,
        sel_target_y: Option<f32>,
        scroll_target: Option<f32>,
        instant: bool,
    ) -> bool {
        if instant {
            self.expand_t = self.expand_target;
            self.expand_vel = 0.0;
            self.toast_t = self.toast_target;
            self.toast_vel = 0.0;
            self.notif_banner_t = self.notif_banner_target;
            self.notif_banner_vel = 0.0;
            self.pill_hover_t = self.pill_hover_target;
            self.pill_hover_vel = 0.0;
            self.preview_t = self.preview_target;
            self.preview_vel = 0.0;
            self.cue_t = self.cue_target;
            if self.cue_target <= 0.001 {
                self.dwell_progress = 0.0;
            }
            if let Some(y) = sel_target_y {
                self.sel_y = y;
                self.sel_y_initialized = true;
            }
            if let Some(sc) = scroll_target {
                self.scroll_visual = sc;
                self.scroll_visual_initialized = true;
            }
            return false;
        }

        let dt = dt_secs.clamp(0.001, 0.05);
        let mut active = false;

        active |= self.advance_expansion(dt);

        // Live-Activity transient toast pill spring
        let (toast_k, toast_d) = if self.toast_target > 0.5 {
            (380.0, 39.0)
        } else {
            (480.0, 43.8)
        };
        active |= step_spring(
            &mut self.toast_t,
            &mut self.toast_vel,
            self.toast_target,
            dt,
            toast_k,
            toast_d,
            0.0,
            1.0,
        );

        // Live-Activity Windows notification banner pill spring
        let (notif_k, notif_d) = if self.notif_banner_target > 0.5 {
            (360.0, 38.0)
        } else {
            (460.0, 42.9)
        };
        active |= step_spring(
            &mut self.notif_banner_t,
            &mut self.notif_banner_vel,
            self.notif_banner_target,
            dt,
            notif_k,
            notif_d,
            0.0,
            1.0,
        );

        // Freeze pill hover & cue while actively expanding so the collapsed base width never
        // pulls backwards mid-morph; silently reset them once expansion finishes.
        if self.expand_target > 0.5 {
            if self.expand_t >= 0.995 {
                self.pill_hover_t = 0.0;
                self.pill_hover_vel = 0.0;
                self.pill_hover_target = 0.0;
                self.cue_t = 0.0;
                self.cue_target = 0.0;
                self.dwell_progress = 0.0;
            }
        } else {
            // Single unified critically-damped hover/cue breathing spring on collapsed pill
            active |= step_spring(
                &mut self.pill_hover_t,
                &mut self.pill_hover_vel,
                self.pill_hover_target,
                dt,
                400.0,
                40.0,
                0.0,
                1.0,
            );

            // Top hot-zone dwell glow cue (hidden blue bar & inner pill dwell rim)
            let cue_speed = if self.cue_target > self.cue_t {
                1.0 / 0.13
            } else {
                1.0 / 0.16
            };
            active |= move_towards(&mut self.cue_t, self.cue_target, cue_speed * dt);
            if self.cue_target <= 0.001 && self.dwell_progress > 0.001 {
                active |= move_towards(&mut self.dwell_progress, 0.0, (1.0 / 0.14) * dt);
            }
        }

        // Preview popover slide + fade spring
        let (prev_k, prev_d) = if self.preview_target > 0.5 {
            (380.0, 39.0)
        } else {
            (500.0, 44.8)
        };
        active |= step_spring(
            &mut self.preview_t,
            &mut self.preview_vel,
            self.preview_target,
            dt,
            prev_k,
            prev_d,
            0.0,
            1.0,
        );

        // Selection highlight glide
        if let Some(target_y) = sel_target_y {
            if !self.sel_y_initialized {
                self.sel_y = target_y;
                self.sel_y_initialized = true;
            } else {
                let diff = target_y - self.sel_y;
                if diff.abs() < 0.35 {
                    self.sel_y = target_y;
                } else {
                    let factor = 1.0 - (-26.0 * dt).exp();
                    self.sel_y += diff * factor;
                    active = true;
                }
            }
        }

        // Smooth pixel scroll interpolation
        if let Some(target_sc) = scroll_target {
            if !self.scroll_visual_initialized {
                self.scroll_visual = target_sc;
                self.scroll_visual_initialized = true;
            } else {
                let diff = target_sc - self.scroll_visual;
                if diff.abs() < 0.004 {
                    self.scroll_visual = target_sc;
                } else {
                    let factor = 1.0 - (-24.0 * dt).exp();
                    self.scroll_visual += diff * factor;
                    active = true;
                }
            }
        }

        active
    }

    #[cfg(test)]
    pub fn is_animating(&self, sel_target_y: Option<f32>) -> bool {
        self.is_animating_with_scroll(sel_target_y, None)
    }

    pub fn is_animating_with_scroll(
        &self,
        sel_target_y: Option<f32>,
        scroll_target: Option<f32>,
    ) -> bool {
        let sel_moving = match sel_target_y {
            Some(y) if self.sel_y_initialized => (y - self.sel_y).abs() >= 0.35,
            _ => false,
        };
        let scroll_moving = match scroll_target {
            Some(sc) if self.scroll_visual_initialized => (sc - self.scroll_visual).abs() >= 0.004,
            _ => false,
        };
        let pill_active = self.expand_target <= 0.5
            && (spring_active(self.pill_hover_t, self.pill_hover_vel, self.pill_hover_target)
                || (self.cue_t - self.cue_target).abs() > 0.001
                || (self.cue_target <= 0.001 && self.dwell_progress > 0.001));
        spring_active(self.expand_t, self.expand_vel, self.expand_target)
            || spring_active(self.toast_t, self.toast_vel, self.toast_target)
            || spring_active(
                self.notif_banner_t,
                self.notif_banner_vel,
                self.notif_banner_target,
            )
            || pill_active
            || spring_active(self.preview_t, self.preview_vel, self.preview_target)
            || sel_moving
            || scroll_moving
    }

    /// Exact critically damped motion. Stop carrying outward velocity into a reversal.
    fn advance_expansion(&mut self, dt: f32) -> bool {
        let target = self.expand_target;
        let offset = self.expand_t - target;
        let omega = if target > 0.5 { 25.0 } else { 30.0 };
        let velocity = if offset * self.expand_vel > 0.0 { 0.0 } else { self.expand_vel };
        let slope = velocity + omega * offset;
        let decay = (-omega * dt).exp();
        self.expand_t = (target + (offset + slope * dt) * decay).clamp(0.0, 1.0);
        self.expand_vel = (velocity - omega * slope * dt) * decay;
        if !spring_active(self.expand_t, self.expand_vel, target) {
            self.expand_t = target;
            self.expand_vel = 0.0;
            return false;
        }
        true
    }

    pub fn eased_expand(&self) -> f32 {
        self.expand_t.clamp(0.0, 1.0)
    }

    pub fn eased_toast(&self) -> f32 {
        self.toast_t.clamp(0.0, 1.0)
    }

    pub fn eased_notif_banner(&self) -> f32 {
        self.notif_banner_t.clamp(0.0, 1.0)
    }

    pub fn eased_pill_hover(&self) -> f32 {
        self.pill_hover_t.clamp(0.0, 1.0)
    }

    pub fn eased_cue(&self) -> f32 {
        ease_out_cubic(self.cue_t)
    }

    pub fn eased_preview(&self) -> f32 {
        self.preview_t.clamp(0.0, 1.0)
    }

    /// Collapsed pill content opacity (`0.0` once `expand >= 0.22`) — never overlaps expanded panel content.
    pub fn collapsed_content_alpha(&self) -> f32 {
        let e = self.eased_expand();
        if e >= 0.22 {
            0.0
        } else {
            1.0 - e / 0.22
        }
    }

    /// Expanded panel content opacity (`0.0` until `expand > 0.22`) — strictly after collapsed content fades out.
    pub fn expanded_content_alpha(&self) -> f32 {
        let e = self.eased_expand();
        if e <= 0.22 {
            0.0
        } else {
            ease_out_cubic(((e - 0.22) / 0.60).clamp(0.0, 1.0))
        }
    }

    /// Hidden-mode top blue edge bar opacity (dissolves cleanly before the emerging island panel takes over).
    pub fn edge_bar_alpha(&self) -> f32 {
        let m = self.eased_expand().max(self.eased_notif_banner());
        if m >= 0.14 {
            0.0
        } else {
            let t = (1.0 - m / 0.14).clamp(0.0, 1.0);
            t * t
        }
    }

    /// Hidden-mode island surface fade-in (emerges smoothly out of the top edge bar without overlap).
    pub fn hidden_panel_alpha(&self) -> f32 {
        let m = self.eased_expand().max(self.eased_notif_banner());
        if m <= 0.08 {
            0.0
        } else {
            ease_out_cubic(((m - 0.08) / 0.34).clamp(0.0, 1.0))
        }
    }

    /// Live telemetry text opacity inside the collapsed pill — strictly disjoint from transient toast text.
    pub fn pill_live_alpha(&self) -> f32 {
        let t = self.eased_toast();
        if t >= 0.35 {
            0.0
        } else {
            let k = (1.0 - t / 0.35).clamp(0.0, 1.0);
            k * k
        }
    }

    /// Transient toast label opacity inside the collapsed pill — fades in strictly after live telemetry clears.
    pub fn pill_toast_alpha(&self) -> f32 {
        let t = self.eased_toast();
        if t <= 0.40 {
            0.0
        } else {
            ease_out_cubic(((t - 0.40) / 0.45).clamp(0.0, 1.0))
        }
    }
}

#[inline]
fn spring_active(pos: f32, vel: f32, target: f32) -> bool {
    (target - pos).abs() > 0.0015 || vel.abs() > 0.012
}

/// Unconditionally stable substepped semi-implicit Euler damped spring.
#[allow(clippy::too_many_arguments)]
fn step_spring(
    pos: &mut f32,
    vel: &mut f32,
    target: f32,
    dt: f32,
    stiffness: f32,
    damping: f32,
    min_val: f32,
    max_val: f32,
) -> bool {
    if !spring_active(*pos, *vel, target) {
        *pos = target;
        *vel = 0.0;
        return false;
    }
    let steps = if dt > 0.012 { 2 } else { 1 };
    let h = dt / steps as f32;
    for _ in 0..steps {
        let acc = stiffness * (target - *pos) - damping * *vel;
        *vel += acc * h;
        *pos = (*pos + *vel * h).clamp(min_val, max_val);
    }
    if !spring_active(*pos, *vel, target) {
        *pos = target;
        *vel = 0.0;
        false
    } else {
        true
    }
}

fn move_towards(val: &mut f32, target: f32, max_delta: f32) -> bool {
    let diff = target - *val;
    if diff.abs() <= max_delta {
        *val = target;
        false
    } else {
        *val += diff.signum() * max_delta;
        true
    }
}

#[inline]
pub fn ease_out_cubic(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    1.0 - (1.0 - x).powi(3)
}

#[inline]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub fn format_bytes(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub fn format_relative_time(created_at_ms: i64, now_ms: i64) -> String {
    let diff_secs = ((now_ms - created_at_ms) / 1000).max(0);
    if diff_secs < 45 {
        "刚刚".to_string()
    } else if diff_secs < 3600 {
        format!("{} 分钟前", diff_secs / 60)
    } else if diff_secs < 86_400 {
        format!("{} 小时前", diff_secs / 3600)
    } else if diff_secs < 172_800 {
        "昨天".to_string()
    } else {
        format!("{} 天前", diff_secs / 86_400)
    }
}

/// Maps a raw Windows process executable name (e.g. `chrome.exe`, `WeChat.exe`)
/// to a clean human-readable display name without `.exe` noise.
pub fn friendly_app_name(source_app: Option<&str>) -> String {
    let Some(raw) = source_app.map(str::trim).filter(|s| !s.is_empty()) else {
        return "未知来源".to_string();
    };
    let lower = raw.to_ascii_lowercase();
    match lower.as_str() {
        "chrome.exe" => "Chrome".to_string(),
        "msedge.exe" => "Edge".to_string(),
        "firefox.exe" => "Firefox".to_string(),
        "brave.exe" => "Brave".to_string(),
        "arc.exe" => "Arc".to_string(),
        "wechat.exe" | "weixin.exe" => "微信".to_string(),
        "qq.exe" => "QQ".to_string(),
        "tim.exe" => "TIM".to_string(),
        "feishu.exe" | "lark.exe" => "飞书".to_string(),
        "dingtalk.exe" => "钉钉".to_string(),
        "wework.exe" | "wxwork.exe" => "企业微信".to_string(),
        "code.exe" => "VS Code".to_string(),
        "cursor.exe" => "Cursor".to_string(),
        "figma.exe" => "Figma".to_string(),
        "explorer.exe" => "资源管理器".to_string(),
        "windowsterminal.exe" | "wt.exe" => "终端".to_string(),
        "powershell.exe" | "pwsh.exe" => "PowerShell".to_string(),
        "cmd.exe" => "命令提示符".to_string(),
        "notepad.exe" => "记事本".to_string(),
        "winword.exe" => "Word".to_string(),
        "excel.exe" => "Excel".to_string(),
        "powerpnt.exe" => "PowerPoint".to_string(),
        "wps.exe" => "WPS".to_string(),
        "notion.exe" => "Notion".to_string(),
        "obsidian.exe" => "Obsidian".to_string(),
        "slack.exe" => "Slack".to_string(),
        "discord.exe" => "Discord".to_string(),
        "telegram.exe" => "Telegram".to_string(),
        "snippingtool.exe" => "截图工具".to_string(),
        "pixpin.exe" => "PixPin".to_string(),
        "snipaste.exe" => "Snipaste".to_string(),
        "applicationframehost.exe" => "系统应用".to_string(),
        "clipisland.exe" => "布吉岛".to_string(),
        _ => {
            let stem = if lower.ends_with(".exe") && raw.len() > 4 {
                &raw[..raw.len() - 4]
            } else {
                raw
            };
            let mut chars = stem.chars();
            match chars.next() {
                Some(first) if first.is_ascii_lowercase() => {
                    format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
                }
                _ => stem.to_string(),
            }
        }
    }
}

/// Returns Unix timestamp (milliseconds) of today's local midnight `00:00:00`.
pub fn local_today_midnight_ms() -> i64 {
    use chrono::{Local, TimeZone};
    let now = Local::now();
    let date = now.date_naive();
    if let Some(naive_mid) = date.and_hms_opt(0, 0, 0) {
        if let Some(dt) = Local.from_local_datetime(&naive_mid).earliest() {
            return dt.timestamp_millis();
        }
    }
    now.timestamp_millis().saturating_sub(86_400_000)
}

/// Cross-platform layout & interaction state for the ClipIsland macOS-style Dynamic Island UI.
pub struct IslandUiModel {
    pub visibility: IslandVisibility,
    pub active_view: IslandView,
    pub layout_mode: LayoutMode,
    pub anim: IslandAnimState,
    pub hover: HoverTarget,
    pub active_filter: FilterTab,
    pub notif_filter: NotifFilter,
    pub sort_order: SortOrder,
    pub search_query: String,
    pub search_cursor: usize,
    pub search_select_all: bool,
    pub active_tooltip: Option<HoverTarget>,
    pub wheel_accum: i32,
    pub items: Vec<ClipboardItem>,
    pub total_items: usize,
    pub selected_index: usize,
    pub scroll_offset: usize,
    pub notifications: Vec<SystemNotification>,
    pub expanded_notif_groups: HashSet<String>,
    pub unread_notifications: usize,
    pub notif_selected_index: usize,
    pub notif_scroll_offset: usize,
    pub active_banner: Option<SystemNotification>,
    pub shelf_items: Vec<ShelfItem>,
    pub shelf_selected_index: usize,
    // A keyboard focus row is distinct from explicit Ctrl/Shift selection.
    pub shelf_marked: HashSet<std::path::PathBuf>,
    shelf_anchor: Option<usize>,
    pub shelf_scroll_offset: usize,
    pub file_search_hits: Vec<FileSearchHit>,
    pub file_search_selected_index: usize,
    pub file_search_scroll_offset: usize,
    pub file_search_seq: u64,
    pub file_search_elapsed_ms: u32,
    pub file_search_status: FileSearchStatus,
    pub drop_hover_active: bool,
    pub cal_year: i32,
    pub cal_month: u32,
    pub cal_day: u32,
    pub cal_grid_year: i32,
    pub cal_grid_month: u32,
    pub cal_day_part: DayPart,
    pub cal_selected_hour: Option<u8>,
    pub cal_show_month_grid: bool,
    pub cal_month_summaries: HashMap<String, CalendarDaySummary>,
    pub cal_day_digest: Option<DayContextDigest>,
    pub preview_open: bool,
    pub preview_left: bool,
    pub preview_pinned: bool,
    pub preview_override_idx: Option<usize>,
    pub preview_img_dims: Option<(u32, u32)>,
    pub preview_text: Option<String>,
    pub preview_zoom: f32,
    pub preview_pan_x: f32,
    pub preview_pan_y: f32,
    pub preview_panning: bool,
    pub preview_rotation: u32,
    /// Current monitor work area in logical DIPs (0.0 means default desktop fallback).
    pub monitor_work_w: f32,
    pub monitor_work_h: f32,
    pub revealed_sensitive: HashSet<String>,
    pub batch_mode: bool,
    pub batch_selected: Vec<String>,
    pub undo_banner_active: bool,
    pub toast_message: Option<String>,
    /// Live dynamic telemetry text displayed inside the collapsed island pill (e.g. CPU/RAM, NetSpeed, Weather).
    pub pill_live_text: Option<String>,
    pub pill_live_width: f32,
    /// Minimum collapsed envelope width/height reserved for wide/tall customized hidden-mode edge bars.
    pub edge_bar_envelope_w: f32,
    pub edge_bar_envelope_h: f32,
    pub caret_visible: bool,
    pub dark_mode: bool,
    pub bg_opacity_percent: u8,
    pub low_power: bool,
}

impl Default for IslandUiModel {
    fn default() -> Self {
        let (ty, tm, td) = today_local_ymd();
        Self {
            visibility: IslandVisibility::Pill,
            active_view: IslandView::Clipboard,
            layout_mode: LayoutMode::Vertical,
            anim: IslandAnimState::default(),
            hover: HoverTarget::None,
            active_filter: FilterTab::All,
            notif_filter: NotifFilter::All,
            sort_order: SortOrder::Newest,
            search_query: String::new(),
            search_cursor: 0,
            search_select_all: false,
            active_tooltip: None,
            wheel_accum: 0,
            items: Vec::new(),
            total_items: 0,
            selected_index: 0,
            scroll_offset: 0,
            notifications: Vec::new(),
            expanded_notif_groups: HashSet::new(),
            unread_notifications: 0,
            notif_selected_index: 0,
            notif_scroll_offset: 0,
            active_banner: None,
            shelf_items: Vec::new(),
            shelf_selected_index: 0,
            shelf_marked: HashSet::new(),
            shelf_anchor: None,
            shelf_scroll_offset: 0,
            file_search_hits: Vec::new(),
            file_search_selected_index: 0,
            file_search_scroll_offset: 0,
            file_search_seq: 0,
            file_search_elapsed_ms: 0,
            file_search_status: FileSearchStatus::default(),
            drop_hover_active: false,
            cal_year: ty,
            cal_month: tm,
            cal_day: td,
            cal_grid_year: ty,
            cal_grid_month: tm,
            cal_day_part: DayPart::All,
            cal_selected_hour: None,
            cal_show_month_grid: false,
            cal_month_summaries: HashMap::new(),
            cal_day_digest: None,
            preview_open: false,
            preview_left: false,
            preview_pinned: false,
            preview_override_idx: None,
            preview_img_dims: None,
            preview_text: None,
            preview_zoom: 1.0,
            preview_pan_x: 0.0,
            preview_pan_y: 0.0,
            preview_panning: false,
            preview_rotation: 0,
            monitor_work_w: 0.0,
            monitor_work_h: 0.0,
            revealed_sensitive: HashSet::new(),
            batch_mode: false,
            batch_selected: Vec::new(),
            undo_banner_active: false,
            toast_message: None,
            pill_live_text: None,
            pill_live_width: Self::PILL_ICON_WIDTH as f32,
            edge_bar_envelope_w: 0.0,
            edge_bar_envelope_h: 0.0,
            caret_visible: true,
            dark_mode: false,
            bg_opacity_percent: 100,
            low_power: false,
        }
    }
}

impl IslandUiModel {
    /// Generous shadow margins so true Gaussian shadows (sigma 11-13px, offset_y 9px) never clip.
    pub const SHADOW_PAD_X: i32 = 34;
    pub const SHADOW_PAD_TOP: i32 = 14;
    pub const SHADOW_PAD_BOTTOM: i32 = 44;

    /// Compact icon-only collapsed Dynamic Island pill (64x32px) — no distracting text sentence!
    pub const PILL_ICON_WIDTH: i32 = 64;
    pub const PILL_HOVER_WIDTH: i32 = 76;
    pub const PILL_TOAST_WIDTH: i32 = 156;
    pub const PILL_HEIGHT: i32 = 32;
    /// Live-Activity Windows notification banner pill dimensions.
    pub const PILL_NOTIF_WIDTH: i32 = 316;
    pub const PILL_NOTIF_HEIGHT: i32 = 48;

    /// Vertical list island geometry
    pub const EXPANDED_WIDTH: i32 = 424;
    pub const EXPANDED_HEIGHT: i32 = 560;
    pub const PREVIEW_WIDTH: i32 = 392;
    pub const PREVIEW_GAP: i32 = 10;

    /// Horizontal panoramic card-shelf island geometry (4 rich cards side-by-side)
    pub const HORIZ_EXPANDED_WIDTH: i32 = 900;
    pub const HORIZ_EXPANDED_HEIGHT: i32 = 310;
    pub const HORIZ_VISIBLE_CARDS: usize = 4;
    pub const HORIZ_CARD_PAD_X: f32 = 15.0;
    pub const HORIZ_CARD_GAP: f32 = 10.0;
    pub const HORIZ_CARD_WIDTH: f32 = 210.0;
    pub const HORIZ_PREVIEW_WIDTH: i32 = 560;
    pub const HORIZ_PREVIEW_HEIGHT: i32 = 340;

    pub const HEADER_HEIGHT: f32 = 44.0;
    pub const BANNER_HEIGHT: f32 = 32.0;
    pub const TOOLBAR_HEIGHT: f32 = 40.0;
    pub const FILTER_HEIGHT: f32 = 34.0;
    pub const FOOTER_HEIGHT: f32 = 36.0;
    pub const ROW_HEIGHT: f32 = 62.0;

    /// Calendar timeline sub-strip heights & horizontal sidebar width.
    pub const CAL_DATE_BAR_H: f32 = 36.0;
    pub const CAL_HOUR_BAR_H: f32 = 46.0;
    pub const CAL_MONTH_GRID_H: f32 = 192.0;
    pub const CAL_HORIZ_SIDEBAR_W: f32 = 248.0;
    pub const CAL_HORIZ_ROW_H: f32 = 52.0;

    #[inline]
    pub fn is_horizontal(&self) -> bool {
        self.layout_mode == LayoutMode::Horizontal
    }

    #[inline]
    pub fn is_calendar_view(&self) -> bool {
        self.active_view == IslandView::Calendar
    }

    #[inline]
    pub fn is_notifications_view(&self) -> bool {
        self.active_view == IslandView::Notifications
    }

    #[inline]
    pub fn is_shelf_view(&self) -> bool {
        self.active_view == IslandView::Shelf
    }

    #[inline]
    pub fn is_files_view(&self) -> bool {
        self.active_view == IslandView::Files
    }

    pub fn cal_day_key(&self) -> String {
        format_day_key(self.cal_year, self.cal_month, self.cal_day)
    }

    pub fn set_calendar_date(&mut self, year: i32, month: u32, day: u32) {
        self.cal_year = year;
        self.cal_month = month;
        self.cal_day = day;
        self.cal_grid_year = year;
        self.cal_grid_month = month;
        self.cal_selected_hour = None;
        self.cal_day_part = DayPart::All;
    }

    pub fn shift_calendar_day(&mut self, delta_days: i64) {
        let (y, m, d) = shift_day(self.cal_year, self.cal_month, self.cal_day, delta_days);
        self.set_calendar_date(y, m, d);
    }

    pub fn shift_calendar_grid_month(&mut self, delta_months: i32) {
        let (y, m) = shift_month(self.cal_grid_year, self.cal_grid_month, delta_months);
        self.cal_grid_year = y;
        self.cal_grid_month = m;
    }

    #[inline]
    pub fn has_active_notif_banner(&self) -> bool {
        self.active_banner.is_some()
            && (self.anim.notif_banner_t > 0.005 || self.anim.notif_banner_target > 0.005)
    }

    /// Compact padding & single-row footer height for the minimal image lightbox.
    pub const PREVIEW_IMG_PAD: f32 = 8.0;
    pub const PREVIEW_IMG_FOOTER_H: f32 = 38.0;

    /// Extracts `(width, height)` stored by `DefaultNormalizer` in an image item's `metadata_json`.
    pub fn extract_image_dims(meta_json: &str) -> Option<(u32, u32)> {
        let v: serde_json::Value = serde_json::from_str(meta_json).ok()?;
        let w = v.get("width")?.as_u64()? as u32;
        let h = v.get("height")?.as_u64()? as u32;
        if w > 0 && h > 0 { Some((w, h)) } else { None }
    }

    /// Computes a tight aspect-ratio lightbox frame `(w, h)` around an image so small, tall,
    /// and ultrawide screenshots never sit inside awkward dead-space boxes.
    pub fn adaptive_image_preview_size(
        img_w: u32,
        img_h: u32,
        rotation_deg: u32,
        max_w: f32,
        max_h: f32,
    ) -> (f32, f32) {
        let swapped = (rotation_deg / 90) % 2 == 1;
        let (rw, rh) = if swapped {
            (img_h.max(1) as f32, img_w.max(1) as f32)
        } else {
            (img_w.max(1) as f32, img_h.max(1) as f32)
        };
        let pad2 = Self::PREVIEW_IMG_PAD * 2.0;
        let avail_w = (max_w - pad2).max(200.0);
        let avail_h = (max_h - pad2 - Self::PREVIEW_IMG_FOOTER_H).max(120.0);
        let scale = (avail_w / rw).min(avail_h / rh).min(1.0);
        let disp_w = (rw * scale).round();
        let disp_h = (rh * scale).round();
        let frame_w = (disp_w + pad2).clamp(240.0, max_w.max(240.0));
        let frame_h = (disp_h + pad2 + Self::PREVIEW_IMG_FOOTER_H).clamp(160.0, max_h.max(160.0));
        (frame_w, frame_h)
    }

    pub fn expanded_size(&self) -> (f32, f32) {
        if self.is_horizontal() {
            let max_w = if self.monitor_work_w > 0.0 {
                (self.monitor_work_w - 64.0).clamp(540.0, Self::HORIZ_EXPANDED_WIDTH as f32)
            } else {
                Self::HORIZ_EXPANDED_WIDTH as f32
            };
            let max_h = if self.monitor_work_h > 0.0 {
                (self.monitor_work_h - 120.0).clamp(220.0, Self::HORIZ_EXPANDED_HEIGHT as f32)
            } else {
                Self::HORIZ_EXPANDED_HEIGHT as f32
            };
            (max_w, max_h)
        } else {
            let max_w = if self.monitor_work_w > 0.0 {
                (self.monitor_work_w - 64.0).clamp(360.0, Self::EXPANDED_WIDTH as f32)
            } else {
                Self::EXPANDED_WIDTH as f32
            };
            let max_h = if self.monitor_work_h > 0.0 {
                (self.monitor_work_h - 80.0).clamp(360.0, Self::EXPANDED_HEIGHT as f32)
            } else {
                Self::EXPANDED_HEIGHT as f32
            };
            (max_w, max_h)
        }
    }

    pub const PREVIEW_ZOOM_MIN: f32 = 0.5;
    pub const PREVIEW_ZOOM_MAX: f32 = 5.0;

    #[inline]
    pub fn reset_zoom_and_pan(&mut self) {
        self.preview_zoom = 1.0;
        self.preview_pan_x = 0.0;
        self.preview_pan_y = 0.0;
        self.preview_panning = false;
    }

    #[inline]
    pub fn reset_preview_transform(&mut self) {
        self.reset_zoom_and_pan();
        self.preview_rotation = 0;
    }

    /// Clamps `(preview_pan_x, preview_pan_y)` so the zoomed image can reach every corner without
    /// drifting off-canvas (and glides back to `(0, 0)` whenever the zoomed image fits inside the frame).
    pub fn clamp_preview_pan(
        &mut self,
        img_box_w: f32,
        img_box_h: f32,
        eff_bmp_w: f32,
        eff_bmp_h: f32,
    ) {
        let ew = eff_bmp_w.max(1.0);
        let eh = eff_bmp_h.max(1.0);
        let bw = img_box_w.max(1.0);
        let bh = img_box_h.max(1.0);
        let base_fit = (bw / ew).min(bh / eh).min(1.0);
        let z = self
            .preview_zoom
            .clamp(Self::PREVIEW_ZOOM_MIN, Self::PREVIEW_ZOOM_MAX);
        let disp_w = ew * base_fit * z;
        let disp_h = eh * base_fit * z;
        let max_x = ((disp_w - bw) * 0.5).max(0.0);
        let max_y = ((disp_h - bh) * 0.5).max(0.0);
        self.preview_pan_x = self.preview_pan_x.clamp(-max_x, max_x);
        self.preview_pan_y = self.preview_pan_y.clamp(-max_y, max_y);
    }

    /// Zooms the image preview around a cursor point `(rel_x, rel_y)` expressed relative to the
    /// image viewport center, keeping the pixel under the cursor stationary.
    pub fn zoom_preview_around(
        &mut self,
        rel_x: f32,
        rel_y: f32,
        next_zoom: f32,
        img_box_w: f32,
        img_box_h: f32,
        eff_bmp_w: f32,
        eff_bmp_h: f32,
    ) {
        let old_z = self
            .preview_zoom
            .clamp(Self::PREVIEW_ZOOM_MIN, Self::PREVIEW_ZOOM_MAX);
        let new_z = next_zoom.clamp(Self::PREVIEW_ZOOM_MIN, Self::PREVIEW_ZOOM_MAX);
        if (new_z - old_z).abs() < 0.001 {
            return;
        }
        let ratio = new_z / old_z;
        self.preview_pan_x = rel_x - (rel_x - self.preview_pan_x) * ratio;
        self.preview_pan_y = rel_y - (rel_y - self.preview_pan_y) * ratio;
        self.preview_zoom = new_z;
        self.clamp_preview_pan(img_box_w, img_box_h, eff_bmp_w, eff_bmp_h);
    }

    /// Adaptive preview dimensions `(pw, ph)` shared by layout, painting, hit-testing, and HWND sizing.
    pub fn preview_panel_size(&self) -> (f32, f32) {
        let (ew, eh) = self.expanded_size();
        let is_img = !self.is_notifications_view()
            && !self.is_files_view()
            && self
                .preview_item()
                .is_some_and(|it| it.item_type == ItemType::Image);
        if is_img {
            let dims = self
                .preview_img_dims
                .or_else(|| {
                    self.preview_item()
                        .and_then(|it| Self::extract_image_dims(&it.metadata_json))
                })
                .unwrap_or((480, 320));
            if self.is_horizontal() {
                let max_w = ew.min(720.0);
                let max_h = if self.monitor_work_h > 0.0 {
                    (self.monitor_work_h - eh - 84.0).clamp(220.0, 560.0)
                } else {
                    520.0
                };
                return Self::adaptive_image_preview_size(
                    dims.0,
                    dims.1,
                    self.preview_rotation,
                    max_w,
                    max_h,
                );
            } else {
                let max_w = if self.monitor_work_w > 0.0 {
                    ((self.monitor_work_w - ew) * 0.5 - 44.0).clamp(280.0, 620.0)
                } else {
                    540.0
                };
                let max_h = if self.monitor_work_h > 0.0 {
                    (self.monitor_work_h - 84.0).clamp(eh, 680.0)
                } else {
                    eh.max(580.0)
                };
                return Self::adaptive_image_preview_size(
                    dims.0,
                    dims.1,
                    self.preview_rotation,
                    max_w,
                    max_h,
                );
            }
        }
        if self.is_horizontal() {
            (
                (Self::HORIZ_PREVIEW_WIDTH as f32).min(ew),
                Self::HORIZ_PREVIEW_HEIGHT as f32,
            )
        } else {
            (Self::PREVIEW_WIDTH as f32, eh)
        }
    }

    /// Current interpolated visual dimensions `(pw, ph)` of the preview lightbox during aspect-ratio transitions.
    pub fn visual_preview_panel_size(&self) -> (f32, f32) {
        if self.anim.preview_size_initialized
            && self.anim.preview_w_vis > 1.0
            && self.anim.preview_h_vis > 1.0
        {
            (self.anim.preview_w_vis, self.anim.preview_h_vis)
        } else {
            self.preview_panel_size()
        }
    }

    /// Extra space to the left of the main panel, shared by painting and hit testing.
    pub fn panel_inset(&self) -> f32 {
        if self.preview_left
            && !self.is_horizontal()
            && self.has_preview_target()
            && (self.preview_open || self.anim.preview_t > 0.001)
        {
            let target_w = self.preview_panel_size().0;
            let vis_w = self.visual_preview_panel_size().0;
            target_w.max(vis_w) + Self::PREVIEW_GAP as f32
        } else {
            0.0
        }
    }

    /// Target preview popover logical rectangle `(x, y, w, h)` relative to `(ox, oy)`.
    #[cfg(test)]
    pub fn preview_rect_logical(&self) -> (f32, f32, f32, f32) {
        let (ew, eh) = self.expanded_size();
        let (pw, ph) = self.preview_panel_size();
        if self.is_horizontal() {
            let px = (ew - pw) * 0.5;
            let py = eh + Self::PREVIEW_GAP as f32;
            (px, py, pw, ph)
        } else {
            let px = if self.preview_left {
                -(pw + Self::PREVIEW_GAP as f32)
            } else {
                ew + Self::PREVIEW_GAP as f32
            };
            (px, 0.0, pw, ph)
        }
    }

    /// Smoothly damped live visual preview rectangle `(x, y, w, h)` relative to `(ox, oy)` for
    /// silky aspect-ratio morphing when switching between landscape and portrait images.
    pub fn visual_preview_rect_logical(&self) -> (f32, f32, f32, f32) {
        let (ew, eh) = self.expanded_size();
        let (pw, ph) = self.visual_preview_panel_size();
        if self.is_horizontal() {
            let px = (ew - pw) * 0.5;
            let py = eh + Self::PREVIEW_GAP as f32;
            (px, py, pw, ph)
        } else {
            let px = if self.preview_left {
                -(pw + Self::PREVIEW_GAP as f32)
            } else {
                ew + Self::PREVIEW_GAP as f32
            };
            (px, 0.0, pw, ph)
        }
    }

    pub fn palette(&self) -> ThemePalette {
        let mut pal = if self.dark_mode {
            ThemePalette::OBSIDIAN
        } else {
            ThemePalette::LIGHT
        };
        pal.island_bg[3] = (self.bg_opacity_percent.clamp(40, 100) as f32) / 100.0;
        pal
    }

    pub fn has_status_banner(&self, paused: bool, fullscreen: bool) -> bool {
        self.undo_banner_active || paused || fullscreen || self.batch_mode
    }

    /// Top Y of the view-specific toolbar (Vertical Row 2: search + contextual tools).
    pub fn toolbar_top_y(&self, paused: bool, fullscreen: bool) -> f32 {
        let banner = if self.has_status_banner(paused, fullscreen) {
            Self::BANNER_HEIGHT
        } else {
            0.0
        };
        Self::HEADER_HEIGHT + banner
    }

    /// Top Y of the filter strip (Vertical Row 3 for Clipboard/Notifications; Horizontal Row 2 for all views).
    pub fn filter_top_y(&self, paused: bool, fullscreen: bool) -> f32 {
        let base = self.toolbar_top_y(paused, fullscreen);
        if self.is_horizontal() {
            base
        } else {
            base + Self::TOOLBAR_HEIGHT
        }
    }

    #[inline]
    pub fn active_row_height(&self) -> f32 {
        if self.is_horizontal() && self.is_calendar_view() {
            Self::CAL_HORIZ_ROW_H
        } else {
            Self::ROW_HEIGHT
        }
    }

    pub fn list_top_y(&self, paused: bool, fullscreen: bool) -> f32 {
        let base = self.toolbar_top_y(paused, fullscreen);
        if self.is_calendar_view() {
            if self.is_horizontal() {
                // Horizontal Calendar: 36px date/tag strip + 26px right-pane 24h mini bar
                base + Self::CAL_DATE_BAR_H + 26.0
            } else {
                let grid_h = if self.cal_show_month_grid {
                    Self::CAL_MONTH_GRID_H
                } else {
                    0.0
                };
                base + Self::CAL_DATE_BAR_H + Self::CAL_HOUR_BAR_H + grid_h
            }
        } else if self.is_horizontal() {
            base + Self::FILTER_HEIGHT
        } else if self.is_shelf_view() || self.is_files_view() {
            // Shelf and Files views show their toolbar/search bar and need no filter strip.
            base + Self::TOOLBAR_HEIGHT
        } else {
            base + Self::TOOLBAR_HEIGHT + Self::FILTER_HEIGHT
        }
    }

    pub fn visible_rows_with_state(&self, paused: bool, fullscreen: bool) -> usize {
        if self.is_horizontal() && !self.is_calendar_view() {
            return Self::HORIZ_VISIBLE_CARDS;
        }
        let rh = self.active_row_height();
        let panel_h = self.expanded_size().1;
        let list_h = (panel_h - self.list_top_y(paused, fullscreen) - Self::FOOTER_HEIGHT).max(rh);
        (list_h / rh).floor().max(1.0) as usize
    }

    pub fn visible_rows(&self) -> usize {
        self.visible_rows_with_state(false, false)
    }

    pub fn selected_row_target_y(&self, paused: bool, fullscreen: bool) -> Option<f32> {
        if self.is_horizontal() && !self.is_calendar_view() {
            return None;
        }
        let (len, sel, off) = match self.active_view {
            IslandView::Notifications => (
                self.notifications.len(),
                self.notif_selected_index,
                self.notif_scroll_offset,
            ),
            IslandView::Shelf => (
                self.shelf_items.len(),
                self.shelf_selected_index,
                self.shelf_scroll_offset,
            ),
            IslandView::Files => (
                self.file_search_hits.len(),
                self.file_search_selected_index,
                self.file_search_scroll_offset,
            ),
            IslandView::Clipboard | IslandView::Calendar => {
                (self.items.len(), self.selected_index, self.scroll_offset)
            }
        };
        if len == 0 || sel < off {
            return None;
        }
        let rel = sel - off;
        if rel >= self.visible_rows_with_state(paused, fullscreen) {
            return None;
        }
        Some(self.list_top_y(paused, fullscreen) + rel as f32 * self.active_row_height())
    }

    /// Target horizontal card X offset (relative to `ox`) for smooth horizontal selection frame glide.
    pub fn selected_card_target_x(&self) -> Option<f32> {
        if !self.is_horizontal() || self.is_calendar_view() {
            return None;
        }
        let (len, sel) = match self.active_view {
            IslandView::Notifications => (self.notifications.len(), self.notif_selected_index),
            IslandView::Shelf => (self.shelf_items.len(), self.shelf_selected_index),
            IslandView::Files => (self.file_search_hits.len(), self.file_search_selected_index),
            IslandView::Clipboard | IslandView::Calendar => (self.items.len(), self.selected_index),
        };
        if len == 0 || sel >= len {
            return None;
        }
        let max_vis = self.active_max_scroll_offset() as f32;
        let vis_scroll = if self.anim.scroll_visual_initialized {
            self.anim.scroll_visual.clamp(0.0, max_vis)
        } else {
            (self.active_scroll_offset() as f32).clamp(0.0, max_vis)
        };
        let stride = Self::HORIZ_CARD_WIDTH + Self::HORIZ_CARD_GAP;
        let shift = self.refill_slot_shift(sel);
        Some(Self::HORIZ_CARD_PAD_X + (sel as f32 - vis_scroll + shift) * stride)
    }

    /// Returns the smooth `[0.0 .. 1.0]` slot offset for cards/rows sliding left/up after a single deletion.
    #[inline]
    pub fn refill_slot_shift(&self, item_idx: usize) -> f32 {
        match self.anim.refill_from_idx {
            Some(from) if item_idx >= from && self.anim.refill_offset > 0.002 => {
                self.anim.refill_offset
            }
            _ => 0.0,
        }
    }

    /// Updates live telemetry text displayed on the collapsed island pill and computes its stable
    /// quantized width so 1-second numeric fluctuations never jitter the pill horizontally.
    pub fn set_pill_live_text(&mut self, text: Option<String>) -> bool {
        let normalized = text.filter(|s| !s.trim().is_empty());
        if self.pill_live_text == normalized {
            return false;
        }
        self.pill_live_width = match &normalized {
            Some(s) => {
                let visual_units: f32 = s
                    .chars()
                    .map(|c| if c.is_ascii() { 1.0 } else { 1.75 })
                    .sum();
                let raw = (52.0 + visual_units * 6.8).clamp(132.0, 224.0);
                // Quantize into clean 24px width tiers so e.g. "CPU 9%" -> "CPU 12%" stays rock-steady.
                if raw <= 144.0 {
                    144.0
                } else if raw <= 168.0 {
                    168.0
                } else if raw <= 196.0 {
                    196.0
                } else {
                    224.0
                }
            }
            None => Self::PILL_ICON_WIDTH as f32,
        };
        self.pill_live_text = normalized;
        true
    }

    fn collapsed_height(&self) -> f32 {
        let base = Self::PILL_HEIGHT as f32 + 2.0 * self.anim.eased_pill_hover();
        lerp(base, Self::PILL_NOTIF_HEIGHT as f32, self.anim.eased_notif_banner())
    }

    pub fn island_radius(&self) -> f32 {
        // Interpolate the endpoints, never half of the already expanding panel.
        lerp(UiRadius::pill(self.collapsed_height()), UiRadius::PANEL, self.anim.eased_expand())
    }

    /// Current morphed logical dimensions of the primary island panel (excluding shadow margin).
    pub fn current_island_size(&self) -> (f32, f32) {
        let e = self.anim.eased_expand();
        let has_live = self.pill_live_text.is_some();
        let base_w = if has_live {
            self.pill_live_width.clamp(132.0, 224.0)
        } else {
            Self::PILL_ICON_WIDTH as f32
        };
        let hover_target_w = if has_live {
            base_w + 8.0
        } else {
            Self::PILL_HOVER_WIDTH as f32
        };
        let hover_e = self.anim.eased_pill_hover();
        let hover_w = lerp(base_w, hover_target_w, hover_e);
        let toast_target_w = (Self::PILL_TOAST_WIDTH as f32).max(base_w);
        let toast_w = lerp(hover_w, toast_target_w, self.anim.eased_toast());
        let notif_e = self.anim.eased_notif_banner();
        let collapsed_w = lerp(toast_w, Self::PILL_NOTIF_WIDTH as f32, notif_e);
        let collapsed_h = self.collapsed_height();

        let (ew, eh) = self.expanded_size();
        let w = lerp(collapsed_w, ew, e);
        let h = lerp(collapsed_h, eh, e);
        (w, h)
    }

    /// Stable envelope logical size for the layered HWND canvas: locks immediately to the full
    /// target bounding envelope on frame 1 of any expand/toast/banner/hover transition and only
    /// shrinks back once the collapse settles completely (`<= 0.002`), eliminating per-frame DWM
    /// composition surface reallocations and 1px integer-rounding horizontal shimmer.
    pub fn envelope_island_size(&self) -> (f32, f32) {
        if self.anim.expand_target > 0.5 || self.anim.expand_t > 0.002 {
            return self.expanded_size();
        }
        let has_live = self.pill_live_text.is_some();
        let base_w = if has_live {
            self.pill_live_width.clamp(132.0, 224.0)
        } else {
            Self::PILL_ICON_WIDTH as f32
        };
        let (w, h) = if self.anim.notif_banner_target > 0.5 || self.anim.notif_banner_t > 0.002 {
            (
                (Self::PILL_NOTIF_WIDTH as f32).max(base_w),
                Self::PILL_NOTIF_HEIGHT as f32,
            )
        } else if self.anim.toast_target > 0.5 || self.anim.toast_t > 0.002 {
            (
                (Self::PILL_TOAST_WIDTH as f32).max(base_w),
                Self::PILL_HEIGHT as f32 + 2.0,
            )
        } else if self.anim.pill_hover_target > 0.5 || self.anim.pill_hover_t > 0.002 {
            let hover_w = if has_live {
                base_w + 8.0
            } else {
                Self::PILL_HOVER_WIDTH as f32
            };
            (hover_w, Self::PILL_HEIGHT as f32 + 2.0)
        } else {
            (base_w, Self::PILL_HEIGHT as f32)
        };
        (
            w.max(self.edge_bar_envelope_w),
            h.max(self.edge_bar_envelope_h),
        )
    }

    /// Total layered HWND logical size including shadow margin and optional preview popover.
    pub fn layered_window_logical_size(&self) -> (i32, i32) {
        let (env_w, env_h) = self.envelope_island_size();
        let has_preview =
            self.has_preview_target() && (self.preview_open || self.anim.preview_t > 0.001);
        let (extra_w, extra_h) = if has_preview {
            let (tpw, tph) = self.preview_panel_size();
            let (vpw, vph) = self.visual_preview_panel_size();
            let pw = tpw.max(vpw);
            let ph = tph.max(vph);
            if self.is_horizontal() {
                (0, Self::PREVIEW_GAP + ph.ceil() as i32)
            } else {
                let extra_v = (ph - env_h).max(0.0).ceil() as i32;
                (Self::PREVIEW_GAP + pw.ceil() as i32, extra_v)
            }
        } else {
            (0, 0)
        };
        let total_w = env_w.ceil() as i32 + extra_w + Self::SHADOW_PAD_X * 2;
        let total_h = env_h.ceil() as i32 + extra_h + Self::SHADOW_PAD_TOP + Self::SHADOW_PAD_BOTTOM;
        (total_w, total_h)
    }

    const PAGE_SIZE: usize = 200;

    pub fn next_page(&self, direction: isize) -> Option<ListQuery> {
        let loaded = self.items.len();
        if loaded >= self.total_items {
            return None;
        }
        let wrapping = direction < 0 && self.selected_index == 0;
        let near_end = self.selected_index.max(self.scroll_offset) + self.visible_rows() + 1 >= loaded;
        if !wrapping && !near_end {
            return None;
        }
        Some(ListQuery {
            offset: loaded,
            limit: if wrapping { self.total_items - loaded } else { Self::PAGE_SIZE },
            ..self.to_list_query()
        })
    }

    pub fn reset_results(&mut self) {
        self.items.clear();
        self.total_items = 0;
        self.selected_index = 0;
        self.scroll_offset = 0;
        self.preview_override_idx = None;
        self.preview_img_dims = None;
        self.anim.sel_y_initialized = false;
        self.anim.sel_x_initialized = false;
        self.anim.clear_refill();
        self.anim.scroll_visual = 0.0;
        self.anim.scroll_visual_initialized = false;
        self.revealed_sensitive.clear();
    }

    pub fn replace_results(&mut self, items: Vec<ClipboardItem>, total: usize) {
        let relocate = |index| self.items.get(index).and_then(|old: &ClipboardItem| {
            items.iter().position(|item| item.id == old.id)
        });
        if let Some(index) = relocate(self.selected_index) {
            self.selected_index = index;
        }
        if let Some(first) = relocate(self.scroll_offset) {
            self.scroll_offset = first;
        }
        self.preview_override_idx = self.preview_override_idx.and_then(relocate);
        if matches!(
            self.hover,
            HoverTarget::Row(_) | HoverTarget::RowAction(_, _)
        ) {
            self.hover = HoverTarget::None;
        }
        self.items = items;
        self.total_items = total;
        self.clamp_selection();
    }

    pub fn to_list_query(&self) -> ListQuery {
        if self.is_calendar_view() {
            let (from_ms, end_ms) = if let Some(hour) = self.cal_selected_hour {
                local_hour_bounds_ms(self.cal_year, self.cal_month, self.cal_day, hour)
            } else if self.cal_day_part != DayPart::All {
                local_day_part_bounds_ms(self.cal_year, self.cal_month, self.cal_day, self.cal_day_part)
            } else {
                local_day_bounds_ms(self.cal_year, self.cal_month, self.cal_day)
            };
            return ListQuery {
                keyword: if self.search_query.trim().is_empty() {
                    None
                } else {
                    Some(self.search_query.clone())
                },
                from_ts_ms: Some(from_ms),
                to_ts_ms: Some(end_ms.saturating_sub(1)),
                sort: SortOrder::Newest,
                offset: 0,
                limit: Self::PAGE_SIZE.max(self.items.len()),
                ..Default::default()
            };
        }
        let item_type = match self.active_filter {
            FilterTab::Text => Some(ItemType::Text),
            FilterTab::Image => Some(ItemType::Image),
            FilterTab::Link => Some(ItemType::Link),
            FilterTab::File => Some(ItemType::File),
            FilterTab::All | FilterTab::Favorite => None,
        };
        ListQuery {
            keyword: if self.search_query.trim().is_empty() {
                None
            } else {
                Some(self.search_query.clone())
            },
            item_type,
            favorite_only: self.active_filter == FilterTab::Favorite,
            sort: self.sort_order,
            offset: 0,
            limit: Self::PAGE_SIZE.max(self.items.len()),
            ..Default::default()
        }
    }

    pub fn selected_item(&self) -> Option<&ClipboardItem> {
        self.items.get(self.selected_index)
    }

    /// Item currently displayed in the Preview Popover (hovered image override or keyboard selection).
    pub fn preview_item(&self) -> Option<&ClipboardItem> {
        self.preview_override_idx
            .and_then(|idx| self.items.get(idx))
            .or_else(|| self.selected_item())
    }

    /// File search hit currently selected in `IslandView::Files`.
    pub fn selected_file_hit(&self) -> Option<&FileSearchHit> {
        self.file_search_hits.get(self.file_search_selected_index)
    }

    /// Whether the active view currently has a valid item to show in the Preview Popover.
    pub fn has_preview_target(&self) -> bool {
        if self.is_notifications_view() {
            self.selected_notification().is_some()
        } else if self.is_files_view() {
            self.selected_file_hit().is_some()
        } else {
            self.preview_item().is_some()
        }
    }

    pub fn toggle_batch_item(&mut self, id: &str) {
        if let Some(pos) = self.batch_selected.iter().position(|x| x == id) {
            self.batch_selected.remove(pos);
        } else {
            self.batch_selected.push(id.to_string());
        }
    }

    pub fn is_batch_selected(&self, id: &str) -> bool {
        self.batch_selected.iter().any(|x| x == id)
    }

    pub fn clear_batch(&mut self) {
        self.batch_mode = false;
        self.batch_selected.clear();
    }

    pub fn cycle_filter(&mut self, delta: isize) {
        let len = FilterTab::ALL.len() as isize;
        let cur = FilterTab::ALL
            .iter()
            .position(|t| *t == self.active_filter)
            .unwrap_or(0) as isize;
        let next = (cur + delta).rem_euclid(len) as usize;
        self.active_filter = FilterTab::ALL[next];
    }

    pub fn cycle_sort(&mut self) {
        self.sort_order = match self.sort_order {
            SortOrder::Newest => SortOrder::MostUsed,
            SortOrder::MostUsed => SortOrder::FavoriteFirst,
            SortOrder::FavoriteFirst => SortOrder::Oldest,
            SortOrder::Oldest => SortOrder::Newest,
        };
    }

    pub fn sort_label(&self) -> &'static str {
        match self.sort_order {
            SortOrder::Newest => "最新",
            SortOrder::MostUsed => "常用",
            SortOrder::FavoriteFirst => "收藏优先",
            SortOrder::Oldest => "最旧",
        }
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.items.is_empty() {
            self.selected_index = 0;
            self.scroll_offset = 0;
            return;
        }
        let len = self.items.len() as isize;
        self.selected_index = ((self.selected_index as isize + delta).rem_euclid(len)) as usize;
        let vis = self.visible_rows().max(1);
        let pad = if vis > 2 && (!self.is_horizontal() || self.is_calendar_view()) { 1 } else { 0 };

        if self.selected_index < self.scroll_offset + pad {
            self.scroll_offset = self.selected_index.saturating_sub(pad);
        } else if self.selected_index + pad >= self.scroll_offset + vis {
            let max_off = self.items.len().saturating_sub(vis);
            self.scroll_offset = (self.selected_index + pad + 1)
                .saturating_sub(vis)
                .min(max_off);
        }
        self.preview_override_idx = None;
        self.reset_preview_transform();
    }

    pub fn scroll_by(&mut self, rows_delta: isize) {
        let vis = self.visible_rows().max(1);
        let max_off = self.items.len().saturating_sub(vis);
        let next = (self.scroll_offset as isize + rows_delta).clamp(0, max_off as isize) as usize;
        self.scroll_offset = next;
    }

    pub fn clamp_selection(&mut self) {
        if self.items.is_empty() {
            self.selected_index = 0;
            self.scroll_offset = 0;
            self.preview_open = false;
            self.preview_pinned = false;
            self.preview_override_idx = None;
            self.preview_img_dims = None;
            self.anim.preview_target = 0.0;
            self.anim.preview_t = 0.0;
        } else {
            self.scroll_offset = self.scroll_offset.min(self.items.len().saturating_sub(self.visible_rows()));
            if self.selected_index >= self.items.len() {
                self.selected_index = self.items.len() - 1;
            }
            if let Some(ov) = self.preview_override_idx {
                if ov >= self.items.len() {
                    self.preview_override_idx = None;
                }
            }
        }
        if matches!(self.active_view, IslandView::Clipboard | IslandView::Calendar) {
            self.sync_scroll_visual_bounds();
        }
    }

    pub fn selected_notification(&self) -> Option<&SystemNotification> {
        self.notifications.get(self.notif_selected_index)
    }

    /// Toggles inline expand/collapse state for a grouped notification stack key.
    /// Returns `true` when the group is now expanded.
    pub fn toggle_notif_group_expanded(&mut self, key: &str) -> bool {
        if !self.expanded_notif_groups.remove(key) {
            self.expanded_notif_groups.insert(key.to_string());
            true
        } else {
            false
        }
    }

    /// Ensures that after expanding a notification group at `header_idx`, the header and at least
    /// two child rows (or all children if fewer) are immediately visible in the viewport.
    pub fn ensure_notif_group_visible(&mut self, header_idx: usize, child_count: usize) {
        let vis = self.visible_rows().max(1);
        if self.notifications.is_empty() || vis <= 1 {
            return;
        }
        let peek = child_count.min(2).min(vis.saturating_sub(1));
        let desired_last = (header_idx + peek).min(self.notifications.len().saturating_sub(1));
        if desired_last >= self.notif_scroll_offset + vis {
            let max_off = self.notifications.len().saturating_sub(vis);
            let next = (desired_last + 1).saturating_sub(vis).min(header_idx).min(max_off);
            self.notif_scroll_offset = next;
        }
    }

    pub fn move_notif_selection(&mut self, delta: isize) {
        if self.notifications.is_empty() {
            self.notif_selected_index = 0;
            self.notif_scroll_offset = 0;
            return;
        }
        let len = self.notifications.len() as isize;
        self.notif_selected_index =
            ((self.notif_selected_index as isize + delta).rem_euclid(len)) as usize;
        let vis = self.visible_rows().max(1);
        let pad = if vis > 2 && !self.is_horizontal() { 1 } else { 0 };
        if self.notif_selected_index < self.notif_scroll_offset + pad {
            self.notif_scroll_offset = self.notif_selected_index.saturating_sub(pad);
        } else if self.notif_selected_index + pad >= self.notif_scroll_offset + vis {
            let max_off = self.notifications.len().saturating_sub(vis);
            self.notif_scroll_offset = (self.notif_selected_index + pad + 1)
                .saturating_sub(vis)
                .min(max_off);
        }
    }

    pub fn scroll_notifs_by(&mut self, rows_delta: isize) {
        let vis = self.visible_rows().max(1);
        let max_off = self.notifications.len().saturating_sub(vis);
        self.notif_scroll_offset =
            (self.notif_scroll_offset as isize + rows_delta).clamp(0, max_off as isize) as usize;
    }

    pub fn clamp_notif_selection(&mut self) {
        if self.notifications.is_empty() {
            self.notif_selected_index = 0;
            self.notif_scroll_offset = 0;
        } else {
            self.notif_scroll_offset = self
                .notif_scroll_offset
                .min(self.notifications.len().saturating_sub(self.visible_rows()));
            if self.notif_selected_index >= self.notifications.len() {
                self.notif_selected_index = self.notifications.len() - 1;
            }
        }
        if self.active_view == IslandView::Notifications {
            self.sync_scroll_visual_bounds();
        }
    }

    pub fn reset_shelf_marks(&mut self) {
        self.shelf_marked.clear();
        self.shelf_anchor = None;
    }

    pub fn mark_shelf_row(&mut self, index: usize, ctrl: bool, shift: bool) {
        let Some(item) = self.shelf_items.get(index) else { return };
        if shift {
            let anchor = *self.shelf_anchor.get_or_insert(self.shelf_selected_index);
            if !ctrl {
                self.shelf_marked.clear();
            }
            self.shelf_marked.extend(
                self.shelf_items[anchor.min(index)..=anchor.max(index)]
                    .iter()
                    .map(|it| it.path.clone()),
            );
        } else {
            self.shelf_anchor = Some(index);
            if ctrl {
                if !self.shelf_marked.remove(&item.path) {
                    self.shelf_marked.insert(item.path.clone());
                }
            } else if !self.shelf_marked.contains(&item.path) {
                self.shelf_marked.clear();
            }
        }
        self.shelf_selected_index = index;
    }

    /// Resolve all bulk actions against the displayed results, never the underlying shelf.
    pub fn shelf_scope(&self) -> impl Iterator<Item = &ShelfItem> {
        self.shelf_items.iter().filter(|item| {
            self.shelf_marked.is_empty() || self.shelf_marked.contains(&item.path)
        })
    }

    pub fn shelf_action_paths(&self, row: Option<usize>) -> Vec<std::path::PathBuf> {
        let selected = row.and_then(|idx| self.shelf_items.get(idx));
        self.shelf_scope()
            .filter(|item| row.is_none() || selected.is_some_and(|target| {
                target.path == item.path || self.shelf_marked.contains(&target.path)
            }))
            .filter(|item| item.exists && item.path.exists())
            .map(|item| item.path.clone())
            .collect()
    }

    pub fn shelf_remove_label(&self) -> &'static str {
        if self.shelf_marked.is_empty() && self.search_query.trim().is_empty() {
            "清空"
        } else {
            "移除"
        }
    }

    pub fn selected_shelf_item(&self) -> Option<&ShelfItem> {
        self.shelf_items.get(self.shelf_selected_index)
    }

    pub fn move_shelf_selection(&mut self, delta: isize) {
        if self.shelf_items.is_empty() {
            self.shelf_selected_index = 0;
            self.shelf_scroll_offset = 0;
            return;
        }
        let len = self.shelf_items.len() as isize;
        self.shelf_selected_index =
            ((self.shelf_selected_index as isize + delta).rem_euclid(len)) as usize;
        let vis = self.visible_rows().max(1);
        let pad = if vis > 2 && !self.is_horizontal() { 1 } else { 0 };
        if self.shelf_selected_index < self.shelf_scroll_offset + pad {
            self.shelf_scroll_offset = self.shelf_selected_index.saturating_sub(pad);
        } else if self.shelf_selected_index + pad >= self.shelf_scroll_offset + vis {
            let max_off = self.shelf_items.len().saturating_sub(vis);
            self.shelf_scroll_offset = (self.shelf_selected_index + pad + 1)
                .saturating_sub(vis)
                .min(max_off);
        }
    }

    pub fn scroll_shelf_by(&mut self, rows_delta: isize) {
        let vis = self.visible_rows().max(1);
        let max_off = self.shelf_items.len().saturating_sub(vis);
        self.shelf_scroll_offset =
            (self.shelf_scroll_offset as isize + rows_delta).clamp(0, max_off as isize) as usize;
    }

    pub fn clamp_shelf_selection(&mut self) {
        if self.shelf_items.is_empty() {
            self.shelf_selected_index = 0;
            self.shelf_scroll_offset = 0;
        } else {
            self.shelf_scroll_offset = self
                .shelf_scroll_offset
                .min(self.shelf_items.len().saturating_sub(self.visible_rows()));
            if self.shelf_selected_index >= self.shelf_items.len() {
                self.shelf_selected_index = self.shelf_items.len() - 1;
            }
        }
        if self.active_view == IslandView::Shelf {
            self.sync_scroll_visual_bounds();
        }
    }

    pub fn move_file_search_selection(&mut self, delta: isize) {
        let len = self.file_search_hits.len();
        if len == 0 {
            self.file_search_selected_index = 0;
            self.file_search_scroll_offset = 0;
            return;
        }
        let next = (self.file_search_selected_index as isize + delta)
            .clamp(0, len.saturating_sub(1) as isize) as usize;
        self.file_search_selected_index = next;
        let vis = self.visible_rows().max(1);
        if next < self.file_search_scroll_offset {
            self.file_search_scroll_offset = next;
        } else if next >= self.file_search_scroll_offset + vis {
            self.file_search_scroll_offset = next + 1 - vis;
        }
        if self.active_view == IslandView::Files {
            self.sync_scroll_visual_bounds();
        }
    }

    pub fn scroll_file_search_by(&mut self, delta: isize) {
        let max_off = self
            .file_search_hits
            .len()
            .saturating_sub(self.visible_rows().max(1));
        self.file_search_scroll_offset =
            (self.file_search_scroll_offset as isize + delta).clamp(0, max_off as isize) as usize;
        if self.active_view == IslandView::Files {
            self.sync_scroll_visual_bounds();
        }
    }

    pub fn set_file_search_results(&mut self, hits: Vec<FileSearchHit>, elapsed_ms: u32) {
        self.file_search_hits = hits;
        self.file_search_elapsed_ms = elapsed_ms;
        if self.file_search_hits.is_empty() {
            self.file_search_selected_index = 0;
            self.file_search_scroll_offset = 0;
        } else {
            self.file_search_scroll_offset = self
                .file_search_scroll_offset
                .min(self.file_search_hits.len().saturating_sub(self.visible_rows().max(1)));
            if self.file_search_selected_index >= self.file_search_hits.len() {
                self.file_search_selected_index = self.file_search_hits.len() - 1;
            }
        }
        if self.active_view == IslandView::Files {
            self.sync_scroll_visual_bounds();
        }
    }

    /// Returns the active view's integer target scroll offset for smooth visual scroll interpolation.
    pub fn active_scroll_offset(&self) -> usize {
        match self.active_view {
            IslandView::Clipboard | IslandView::Calendar => self.scroll_offset,
            IslandView::Notifications => self.notif_scroll_offset,
            IslandView::Shelf => self.shelf_scroll_offset,
            IslandView::Files => self.file_search_scroll_offset,
        }
    }

    /// Returns the maximum valid scroll offset for the currently active view.
    pub fn active_max_scroll_offset(&self) -> usize {
        let len = match self.active_view {
            IslandView::Clipboard | IslandView::Calendar => self.items.len(),
            IslandView::Notifications => self.notifications.len(),
            IslandView::Shelf => self.shelf_items.len(),
            IslandView::Files => self.file_search_hits.len(),
        };
        len.saturating_sub(self.visible_rows().max(1))
    }

    /// Keeps `anim.scroll_visual` strictly within `[0, active_max_scroll_offset]` after any
    /// deletion, clear, undo, or filter change so horizontal cards and vertical rows never
    /// freeze past the end of the list or leave an empty trailing slot.
    pub fn sync_scroll_visual_bounds(&mut self) {
        let len = match self.active_view {
            IslandView::Clipboard | IslandView::Calendar => self.items.len(),
            IslandView::Notifications => self.notifications.len(),
            IslandView::Shelf => self.shelf_items.len(),
            IslandView::Files => self.file_search_hits.len(),
        };
        if len == 0 {
            self.anim.scroll_visual = 0.0;
            self.anim.scroll_visual_initialized = false;
            return;
        }
        let max_off = self.active_max_scroll_offset() as f32;
        if self.anim.scroll_visual_initialized {
            self.anim.scroll_visual = self.anim.scroll_visual.clamp(0.0, max_off);
        }
    }

    /// Returns true if visual scroll, horizontal/vertical selection, refill slide, or lightbox
    /// size/zoom/fade differs from its logical target and needs the animation loop to settle.
    pub fn needs_visual_settle(&self) -> bool {
        let target_scroll = self.active_scroll_offset() as f32;
        let scroll_pending = self.anim.scroll_visual_initialized
            && (self.anim.scroll_visual - target_scroll).abs() >= 0.004;
        let preview_pending = (self.anim.preview_t - self.anim.preview_target).abs() >= 0.004;
        let refill_pending = self.anim.refill_from_idx.is_some() && self.anim.refill_offset > 0.004;
        let sel_x_pending = match self.selected_card_target_x() {
            Some(tx) if self.anim.sel_x_initialized => (self.anim.sel_x - tx).abs() >= 0.35,
            _ => false,
        };
        let lightbox_pending = if self.preview_open || self.anim.preview_t > 0.001 {
            let (tpw, tph) = self.preview_panel_size();
            let size_moving = self.anim.preview_size_initialized
                && ((self.anim.preview_w_vis - tpw).abs() >= 0.35
                    || (self.anim.preview_h_vis - tph).abs() >= 0.35);
            let zoom_moving = (self.anim.preview_zoom_vis - self.preview_zoom).abs() >= 0.002;
            let pan_moving = !self.preview_panning
                && ((self.anim.preview_pan_x_vis - self.preview_pan_x).abs() >= 0.25
                    || (self.anim.preview_pan_y_vis - self.preview_pan_y).abs() >= 0.25);
            size_moving || zoom_moving || pan_moving
        } else {
            false
        };
        scroll_pending || preview_pending || refill_pending || sel_x_pending || lightbox_pending
    }

    /// Advances all Dynamic Island spring, selection glide, card refill, and damped lightbox
    /// channels for one VSync frame. Returns `true` if another frame is still required.
    pub fn step_animations(
        &mut self,
        dt_secs: f32,
        paused: bool,
        fullscreen: bool,
        instant: bool,
    ) -> bool {
        let sel_y = self.selected_row_target_y(paused, fullscreen);
        let scroll_target = Some(self.active_scroll_offset() as f32);
        let mut active = self
            .anim
            .step_with_scroll(dt_secs, sel_y, scroll_target, instant);

        let dt = dt_secs.clamp(0.001, 0.05);

        // 1. Delete refill slide-in (1.0 -> 0.0)
        if self.anim.refill_from_idx.is_some() {
            if instant || self.anim.refill_offset <= 0.004 {
                self.anim.clear_refill();
            } else {
                let factor = 1.0 - (-24.0 * dt).exp();
                self.anim.refill_offset *= 1.0 - factor;
                if self.anim.refill_offset <= 0.004 {
                    self.anim.clear_refill();
                } else {
                    active = true;
                }
            }
        }

        // 2. Horizontal card selection glide (`sel_x`)
        if let Some(target_x) = self.selected_card_target_x() {
            if instant || !self.anim.sel_x_initialized {
                self.anim.sel_x = target_x;
                self.anim.sel_x_initialized = true;
            } else {
                let diff = target_x - self.anim.sel_x;
                if diff.abs() < 0.35 {
                    self.anim.sel_x = target_x;
                } else {
                    let factor = 1.0 - (-28.0 * dt).exp();
                    self.anim.sel_x += diff * factor;
                    active = true;
                }
            }
        } else {
            self.anim.sel_x_initialized = false;
        }

        // 3. Damped adaptive lightbox dimensions (`preview_w_vis`, `preview_h_vis`), wheel zoom & pan
        if self.preview_open || self.anim.preview_t > 0.001 {
            let (tpw, tph) = self.preview_panel_size();
            if instant || !self.anim.preview_size_initialized {
                self.anim.preview_w_vis = tpw;
                self.anim.preview_h_vis = tph;
                self.anim.preview_size_initialized = true;
            } else {
                let dw = tpw - self.anim.preview_w_vis;
                let dh = tph - self.anim.preview_h_vis;
                if dw.abs() < 0.35 && dh.abs() < 0.35 {
                    self.anim.preview_w_vis = tpw;
                    self.anim.preview_h_vis = tph;
                } else {
                    let factor = 1.0 - (-24.0 * dt).exp();
                    self.anim.preview_w_vis += dw * factor;
                    self.anim.preview_h_vis += dh * factor;
                    active = true;
                }
            }

            if instant {
                self.anim.preview_zoom_vis = self.preview_zoom;
            } else {
                let dz = self.preview_zoom - self.anim.preview_zoom_vis;
                if dz.abs() < 0.002 {
                    self.anim.preview_zoom_vis = self.preview_zoom;
                } else {
                    let factor = 1.0 - (-26.0 * dt).exp();
                    self.anim.preview_zoom_vis += dz * factor;
                    active = true;
                }
            }

            if instant || self.preview_panning {
                self.anim.preview_pan_x_vis = self.preview_pan_x;
                self.anim.preview_pan_y_vis = self.preview_pan_y;
            } else {
                let dpx = self.preview_pan_x - self.anim.preview_pan_x_vis;
                let dpy = self.preview_pan_y - self.anim.preview_pan_y_vis;
                if dpx.abs() < 0.25 && dpy.abs() < 0.25 {
                    self.anim.preview_pan_x_vis = self.preview_pan_x;
                    self.anim.preview_pan_y_vis = self.preview_pan_y;
                } else {
                    let factor = 1.0 - (-26.0 * dt).exp();
                    self.anim.preview_pan_x_vis += dpx * factor;
                    self.anim.preview_pan_y_vis += dpy * factor;
                    active = true;
                }
            }
        } else {
            self.anim.reset_preview_motion();
        }

        active
    }

    /// Clamps `search_cursor` to a valid UTF-8 char boundary in `search_query`.
    pub fn clamp_search_cursor(&mut self) {
        let len = self.search_query.len();
        if self.search_cursor > len {
            self.search_cursor = len;
        }
        while self.search_cursor > 0 && !self.search_query.is_char_boundary(self.search_cursor) {
            self.search_cursor -= 1;
        }
    }

    pub fn search_clear(&mut self) {
        self.search_query.clear();
        self.search_cursor = 0;
        self.search_select_all = false;
    }

    pub fn search_select_all(&mut self) {
        if !self.search_query.is_empty() {
            self.search_select_all = true;
            self.search_cursor = self.search_query.len();
        }
    }

    pub fn search_insert_str(&mut self, text: &str) -> bool {
        let clean: String = text
            .chars()
            .filter(|c| !c.is_control() && *c != '\r' && *c != '\n')
            .take(128)
            .collect();
        if clean.is_empty() {
            return false;
        }
        if self.search_select_all {
            self.search_query.clear();
            self.search_cursor = 0;
            self.search_select_all = false;
        }
        self.clamp_search_cursor();
        let remaining = 128usize.saturating_sub(self.search_query.chars().count());
        if remaining == 0 {
            return false;
        }
        let to_insert: String = clean.chars().take(remaining).collect();
        self.search_query.insert_str(self.search_cursor, &to_insert);
        self.search_cursor += to_insert.len();
        true
    }

    pub fn search_backspace(&mut self) -> bool {
        if self.search_select_all {
            self.search_clear();
            return true;
        }
        self.clamp_search_cursor();
        if self.search_cursor == 0 {
            return false;
        }
        let prev = self.search_query[..self.search_cursor]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0);
        self.search_query.drain(prev..self.search_cursor);
        self.search_cursor = prev;
        true
    }

    pub fn search_delete_forward(&mut self) -> bool {
        if self.search_select_all {
            self.search_clear();
            return true;
        }
        self.clamp_search_cursor();
        if self.search_cursor >= self.search_query.len() {
            return false;
        }
        let next = self.search_query[self.search_cursor..]
            .chars()
            .next()
            .map(|c| self.search_cursor + c.len_utf8())
            .unwrap_or(self.search_query.len());
        self.search_query.drain(self.search_cursor..next);
        true
    }

    pub fn search_move_cursor(&mut self, delta: isize) {
        self.clamp_search_cursor();
        if self.search_select_all {
            self.search_select_all = false;
            self.search_cursor = if delta < 0 { 0 } else { self.search_query.len() };
            return;
        }
        if delta < 0 {
            for _ in 0..delta.unsigned_abs() {
                if self.search_cursor == 0 {
                    break;
                }
                self.search_cursor = self.search_query[..self.search_cursor]
                    .char_indices()
                    .next_back()
                    .map(|(i, _)| i)
                    .unwrap_or(0);
            }
        } else if delta > 0 {
            for _ in 0..delta.unsigned_abs() {
                if self.search_cursor >= self.search_query.len() {
                    break;
                }
                if let Some(ch) = self.search_query[self.search_cursor..].chars().next() {
                    self.search_cursor += ch.len_utf8();
                } else {
                    break;
                }
            }
        }
    }

    pub fn search_home(&mut self) {
        self.search_select_all = false;
        self.search_cursor = 0;
    }

    pub fn search_end(&mut self) {
        self.search_select_all = false;
        self.search_cursor = self.search_query.len();
    }

    /// Returns a concise Chinese tooltip label for hoverable header toolbar buttons.
    pub fn header_tooltip_text(target: HoverTarget, paused: bool) -> Option<&'static str> {
        match target {
            HoverTarget::HeaderClipboard => Some("剪贴板历史"),
            HoverTarget::HeaderCalendar => Some("本地时间轴日历 · 按天/小时回溯"),
            HoverTarget::HeaderShelf => Some("临时文件中转站 · 拖入文件暂存"),
            HoverTarget::HeaderFiles => Some("全盘极速文件搜索 · 输入关键词秒搜本地文件"),
            HoverTarget::SearchAll => Some("搜剪贴板、便签和文件 · Ctrl+Shift+F"),
            HoverTarget::HeaderNotifications => Some("系统消息通知中心"),
            HoverTarget::HeaderPause => Some(if paused {
                "恢复剪贴板记录"
            } else {
                "暂停剪贴板记录"
            }),
            HoverTarget::HeaderBatch => Some("批量多选操作"),
            HoverTarget::HeaderSettings => Some("设置与性能诊断 (Ctrl+,)"),
            HoverTarget::HeaderCollapse => Some("收起灵动岛 (Esc)"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mock_item(i: usize) -> ClipboardItem {
        ClipboardItem {
            id: format!("id-{i}"),
            item_type: ItemType::Text,
            hash: format!("h-{i}"),
            preview: format!("Item {i}"),
            text_ref: None,
            image_ref: None,
            rich_ref: None,
            thumb_ref: None,
            link_url: None,
            link_title: None,
            source_app: None,
            source_process_path: None,
            window_title: None,
            created_at: i as i64,
            last_used_at: None,
            use_count: 0,
            pinned: false,
            favorite: false,
            sensitive: false,
            size_bytes: 10,
            metadata_json: "{}".into(),
            files: Vec::new(),
        }
    }

    #[test]
    fn collapsed_pill_is_compact_icon_capsule_and_expands_on_toast() {
        let mut ui = IslandUiModel::default();
        assert_eq!(ui.current_island_size(), (64.0, 32.0));

        ui.anim.toast_target = 1.0;
        ui.anim.step(1.0, None, true);
        assert_eq!(ui.current_island_size().0, 156.0);
    }

    #[test]
    fn left_preview_keeps_the_panel_and_hit_test_in_the_same_space() {
        let mut ui = IslandUiModel::default();
        ui.replace_results(vec![mock_item(0)], 1);
        ui.preview_left = true;
        assert_eq!(ui.panel_inset(), 0.0);
        ui.preview_open = true;
        let (x, _, width, _) = ui.preview_rect_logical();
        assert_eq!(x + ui.panel_inset(), 0.0);
        assert_eq!(x + width, -(IslandUiModel::PREVIEW_GAP as f32));
        ui.layout_mode = LayoutMode::Horizontal;
        assert_eq!(ui.panel_inset(), 0.0);
    }

    #[test]
    fn horizontal_layout_switches_dimensions_and_docks_preview_below() {
        let mut ui = IslandUiModel::default();
        ui.layout_mode = LayoutMode::Horizontal;
        ui.anim.expand_target = 1.0;
        ui.anim.step(1.0, None, true);
        assert_eq!(
            ui.current_island_size(),
            (
                IslandUiModel::HORIZ_EXPANDED_WIDTH as f32,
                IslandUiModel::HORIZ_EXPANDED_HEIGHT as f32
            )
        );
        let (px, py, pw, ph) = ui.preview_rect_logical();
        assert_eq!(pw, IslandUiModel::HORIZ_PREVIEW_WIDTH as f32);
        assert_eq!(ph, IslandUiModel::HORIZ_PREVIEW_HEIGHT as f32);
        assert!(py > IslandUiModel::HORIZ_EXPANDED_HEIGHT as f32);
        assert!((px - (900.0 - 560.0) * 0.5).abs() < 0.01);
    }

    #[test]
    fn selection_look_ahead_scrolls_before_viewport_edge() {
        let mut ui = IslandUiModel::default();
        ui.items = (0..15).map(mock_item).collect();
        assert_eq!(ui.visible_rows(), 6);
        for _ in 0..5 {
            ui.move_selection(1);
        }
        assert_eq!(ui.selected_index, 5);
        assert_eq!(ui.scroll_offset, 1);
    }

    #[test]
    fn batch_selection_preserves_click_order() {
        let mut ui = IslandUiModel::default();
        ui.toggle_batch_item("b");
        ui.toggle_batch_item("a");
        ui.toggle_batch_item("c");
        ui.toggle_batch_item("a");
        assert_eq!(ui.batch_selected, vec!["b", "c"]);
    }

    #[test]
    fn animation_controller_is_interruptible_and_settles_to_idle() {
        let mut anim = IslandAnimState::default();
        anim.expand_target = 1.0;
        for _ in 0..6 {
            assert!(anim.step(0.016, Some(100.0), false));
        }
        assert!(anim.expand_t > 0.2 && anim.expand_t < 0.7);

        anim.expand_target = 0.0;
        let mut steps = 0;
        while anim.step(0.016, Some(100.0), false) && steps < 40 {
            steps += 1;
        }
        assert_eq!(anim.expand_t, 0.0);
        assert!(!anim.is_animating(Some(100.0)));
    }

    #[test]
    fn hover_preview_override_falls_back_to_selection() {
        let mut ui = IslandUiModel::default();
        ui.items = (0..5).map(mock_item).collect();
        ui.selected_index = 1;
        assert_eq!(ui.preview_item().map(|i| i.id.as_str()), Some("id-1"));

        ui.preview_override_idx = Some(3);
        assert_eq!(ui.preview_item().map(|i| i.id.as_str()), Some("id-3"));

        ui.move_selection(1);
        assert_eq!(ui.preview_override_idx, None);
        assert_eq!(ui.preview_item().map(|i| i.id.as_str()), Some("id-2"));
    }

    #[test]
    fn new_entries_keep_selection_and_a_new_query_resets_scroll() {
        let mut ui = IslandUiModel::default();
        ui.replace_results((1..201).map(mock_item).collect(), 201);
        ui.selected_index = 34;
        ui.scroll_offset = 32;
        ui.preview_override_idx = Some(35);
        ui.replace_results((0..201).map(mock_item).collect(), 202);
        assert_eq!(ui.selected_item().unwrap().id, "id-35");
        assert_eq!(ui.preview_item().unwrap().id, "id-36");
        assert_eq!(ui.scroll_offset, 33);
        ui.reset_results();
        ui.replace_results(vec![mock_item(99)], 1);
        assert_eq!(ui.scroll_offset, 0);
        assert_eq!(ui.selected_item().unwrap().id, "id-99");
    }

    #[test]
    fn scroll_and_keyboard_can_reach_past_first_page() {
        let mut ui = IslandUiModel::default();
        ui.replace_results((0..200).map(mock_item).collect(), 801);
        assert_eq!(ui.next_page(-1).unwrap().limit, 601);
        assert!(ui.next_page(1).is_none());
        ui.scroll_offset = 194;
        assert_eq!(ui.next_page(1).unwrap().offset, 200);
        ui.items.extend((200..400).map(mock_item));
        ui.selected_index = 199;
        ui.move_selection(1);
        assert_eq!(ui.selected_item().unwrap().id, "id-200");
    }

    #[test]
    fn horizontal_delete_refills_right_slot_and_clears_hover() {
        let mut ui = IslandUiModel::default();
        ui.layout_mode = LayoutMode::Horizontal;
        ui.replace_results((0..6).map(mock_item).collect(), 6);
        assert_eq!(ui.visible_rows(), 4);

        // Scroll to the rightmost end: visible cards are [2, 3, 4, 5]
        ui.scroll_offset = 2;
        ui.selected_index = 5;
        ui.hover = HoverTarget::RowAction(5, RowAction::Delete);

        // Delete the rightmost card (id-5): scroll_offset must shift left to 1 so 4 cards [1, 2, 3, 4] stay filled
        let after_tail_del: Vec<_> = (0..5).map(mock_item).collect();
        ui.replace_results(after_tail_del, 5);
        assert_eq!(ui.scroll_offset, 1);
        assert_eq!(ui.selected_index, 4);
        assert_eq!(ui.hover, HoverTarget::None);
        let visible_ids: Vec<_> = ui
            .items
            .iter()
            .skip(ui.scroll_offset)
            .take(ui.visible_rows())
            .map(|i| i.id.as_str())
            .collect();
        assert_eq!(visible_ids, vec!["id-1", "id-2", "id-3", "id-4"]);

        // Delete the leftmost visible card (id-1) while at the end: scroll_offset clamps to 0 -> [0, 2, 3, 4]
        let after_head_del: Vec<_> = [0, 2, 3, 4].into_iter().map(mock_item).collect();
        ui.replace_results(after_head_del, 4);
        assert_eq!(ui.scroll_offset, 0);
        let visible_ids: Vec<_> = ui
            .items
            .iter()
            .skip(ui.scroll_offset)
            .take(ui.visible_rows())
            .map(|i| i.id.as_str())
            .collect();
        assert_eq!(visible_ids, vec!["id-0", "id-2", "id-3", "id-4"]);

        // Deleting from the middle while not at end pulls following card in from the right
        ui.replace_results((0..6).map(mock_item).collect(), 6);
        ui.scroll_offset = 0;
        let after_mid_del: Vec<_> = [0, 2, 3, 4, 5].into_iter().map(mock_item).collect();
        ui.replace_results(after_mid_del, 5);
        assert_eq!(ui.scroll_offset, 0);
        let visible_ids: Vec<_> = ui
            .items
            .iter()
            .skip(ui.scroll_offset)
            .take(ui.visible_rows())
            .map(|i| i.id.as_str())
            .collect();
        assert_eq!(visible_ids, vec!["id-0", "id-2", "id-3", "id-4"]);
    }

    #[test]
    fn notif_banner_morphs_pill_and_notifications_navigation() {
        let mut ui = IslandUiModel::default();
        ui.anim.notif_banner_t = 1.0;
        ui.anim.notif_banner_target = 1.0;
        let (w, h) = ui.current_island_size();
        assert!((w - IslandUiModel::PILL_NOTIF_WIDTH as f32).abs() < 0.5);
        assert!((h - IslandUiModel::PILL_NOTIF_HEIGHT as f32).abs() < 0.5);

        ui.active_view = IslandView::Notifications;
        ui.notifications = (1..=10)
            .map(|id| clipisland_core::notifications::SystemNotification {
                id,
                app_id: "WeChat".to_string(),
                app_name: "微信".to_string(),
                title: format!("消息 {id}"),
                body: "测试正文".to_string(),
                attribution: None,
                otp_code: None,
                arrived_at_ms: id * 1000,
                read: false,
                repeat_count: 1,
                grouped_ids: vec![id],
                stack_role: clipisland_core::notifications::NotificationRowRole::Single,
                channel: clipisland_core::notifications::NotificationChannel::WpnToast,
                source_hwnd: 0,
                source_pid: 0,
                source_exe: None,
            })
            .collect();
        ui.clamp_notif_selection();
        ui.move_notif_selection(7);
        assert_eq!(ui.notif_selected_index, 7);
        assert!(ui.notif_scroll_offset > 0);
        ui.move_notif_selection(3);
        assert_eq!(ui.notif_selected_index, 0);
        assert_eq!(ui.notif_scroll_offset, 0);
        ui.move_notif_selection(-1);
        assert_eq!(ui.notif_selected_index, 9);

        // Expanding a group near the bottom nudges scroll so children are immediately visible
        assert!(ui.toggle_notif_group_expanded("antigravity\x1ftask"));
        assert!(!ui.toggle_notif_group_expanded("antigravity\x1ftask"));
        ui.notif_scroll_offset = 0;
        let vis = ui.visible_rows();
        let bottom_header = vis.saturating_sub(1);
        ui.ensure_notif_group_visible(bottom_header, 5);
        assert!(ui.notif_scroll_offset > 0);
        assert!(ui.notif_scroll_offset <= bottom_header);
    }

    #[test]
    fn ui_radius_tokens_follow_concentric_hierarchy() {
        assert!(UiRadius::PANEL > UiRadius::CARD);
        assert!(UiRadius::CARD > UiRadius::ITEM);
        assert!(UiRadius::ITEM > UiRadius::CONTROL);
        assert!(UiRadius::CONTROL > UiRadius::CONTROL_INNER);
        assert_eq!(UiRadius::PANEL_INNER_HL, UiRadius::PANEL - 1.0);
        assert_eq!(UiRadius::pill(32.0), 16.0);
    }

    #[test]
    fn shelf_scope_never_exports_hidden_paths() {
        let mut ui = IslandUiModel::default();
        let mut shelf = clipisland_core::shelf::FileShelf::new();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let sources = [root.join("Cargo.toml"), root.join("src"), root.join("src/ui_model.rs")];
        shelf.add_paths(sources.clone(), 0);
        ui.shelf_items = shelf.filtered("");
        ui.mark_shelf_row(0, true, false);
        ui.mark_shelf_row(2, true, false);
        assert_eq!(ui.shelf_action_paths(None), [sources[2].clone(), sources[0].clone()]);
        assert_eq!(ui.shelf_action_paths(Some(0)), ui.shelf_action_paths(None));
        ui.mark_shelf_row(1, false, true);
        assert_eq!(ui.shelf_action_paths(None), [sources[1].clone(), sources[0].clone()]);
        ui.shelf_items = shelf.filtered("Cargo.toml");
        ui.search_query = "Cargo.toml".into();
        assert_eq!(ui.shelf_action_paths(None), [sources[0].clone()]);
        ui.reset_shelf_marks();
        assert_eq!(ui.shelf_remove_label(), "移除");
        assert_eq!(ui.shelf_action_paths(None), [sources[0].clone()]);
        ui.shelf_items.clear();
        assert!(ui.shelf_action_paths(None).is_empty());
    }

    #[test]
    fn shelf_view_navigation_and_clamping() {
        let mut ui = IslandUiModel::default();
        ui.active_view = IslandView::Shelf;
        assert!(ui.is_shelf_view());
        ui.shelf_items = (0..10)
            .map(|i| ShelfItem {
                path: std::path::PathBuf::from(format!("C:\\temp\\file_{i}.txt")),
                name: format!("file_{i}.txt"),
                ext_lower: "txt".to_string(),
                size_bytes: 1024 * (i as u64 + 1),
                is_dir: false,
                exists: true,
                added_at_ms: i as i64 * 1000,
            })
            .collect();
        ui.clamp_shelf_selection();
        ui.move_shelf_selection(7);
        assert_eq!(ui.shelf_selected_index, 7);
        assert!(ui.shelf_scroll_offset > 0);
        assert_eq!(ui.selected_shelf_item().unwrap().name, "file_7.txt");
        ui.move_shelf_selection(-8);
        assert_eq!(ui.shelf_selected_index, 9);
    }

    #[test]
    fn search_cursor_editing_and_select_all() {
        let mut ui = IslandUiModel::default();
        assert!(ui.search_insert_str("你好世界"));
        assert_eq!(ui.search_query, "你好世界");
        assert_eq!(ui.search_cursor, "你好世界".len());

        ui.search_move_cursor(-2);
        assert!(ui.search_insert_str("布吉岛"));
        assert_eq!(ui.search_query, "你好布吉岛世界");

        assert!(ui.search_backspace());
        assert_eq!(ui.search_query, "你好布吉世界");

        assert!(ui.search_delete_forward());
        assert_eq!(ui.search_query, "你好布吉界");

        ui.search_select_all();
        assert!(ui.search_select_all);
        assert!(ui.search_insert_str("clip"));
        assert_eq!(ui.search_query, "clip");
        assert!(!ui.search_select_all);

        assert!(IslandUiModel::header_tooltip_text(HoverTarget::HeaderShelf, false).is_some());
    }

    #[test]
    fn smooth_scroll_interpolation_settles() {
        let mut anim = IslandAnimState::default();
        anim.step_with_scroll(0.016, None, Some(0.0), true);
        assert_eq!(anim.scroll_visual, 0.0);

        let mut steps = 0;
        while anim.step_with_scroll(0.016, None, Some(4.0), false) && steps < 60 {
            steps += 1;
        }
        assert!((anim.scroll_visual - 4.0).abs() < 0.01);
        assert!(!anim.is_animating_with_scroll(None, Some(4.0)));
    }

    #[test]
    fn expansion_is_time_based_and_reverses_on_the_next_frame() {
        for hz in [60, 120, 144, 165, 240] {
            let mut anim = IslandAnimState::default();
            anim.expand_target = 1.0;
            let dt = 1.0 / hz as f32;
            let frames = hz / 10;
            for _ in 0..frames {
                anim.step(dt, None, false);
            }
            let t = frames as f32 * dt;
            let expected = 1.0 - (1.0 + 25.0 * t) * (-25.0 * t).exp();
            assert!((anim.expand_t - expected).abs() < 0.00001);
            let open = anim.expand_t;
            anim.expand_target = 0.0;
            anim.step(dt, None, false);
            assert!(anim.expand_t < open);
            let closing = anim.expand_t;
            anim.expand_target = 1.0;
            anim.step(dt, None, false);
            assert!(anim.expand_t > closing);
        }
    }

    #[test]
    fn expansion_radius_and_content_follow_the_same_progress() {
        let mut ui = IslandUiModel::default();
        ui.anim.pill_hover_t = 1.0;
        let mut radius = ui.island_radius();
        assert_eq!(radius, 17.0);
        for step in 1..=100 {
            ui.anim.expand_t = step as f32 / 100.0;
            let next = ui.island_radius();
            assert!(next <= radius && next >= UiRadius::PANEL);
            radius = next;
            if step != 22 {
                assert!(ui.anim.collapsed_content_alpha() + ui.anim.expanded_content_alpha() > 0.0);
            }
        }
        assert_eq!(radius, UiRadius::PANEL);
    }

    #[test]
    fn crossfade_phases_never_overlap_and_pill_width_is_quantized() {
        let mut anim = IslandAnimState::default();
        for step in 0..=100 {
            let t = step as f32 / 100.0;
            anim.expand_t = t;
            anim.toast_t = t;
            // Collapsed pill content and expanded panel content must NEVER overlap.
            assert!(
                !(anim.collapsed_content_alpha() > 0.0 && anim.expanded_content_alpha() > 0.0),
                "collapsed & expanded content overlapped at expand_t={t}"
            );
            // Live telemetry text and transient toast text must NEVER overlap.
            assert!(
                !(anim.pill_live_alpha() > 0.0 && anim.pill_toast_alpha() > 0.0),
                "live telemetry & toast overlapped at toast_t={t}"
            );
        }

        // Quantized telemetry width stays rock-steady across single-digit vs two-digit CPU swings.
        let mut ui = IslandUiModel::default();
        assert!(ui.set_pill_live_text(Some("CPU 9% · 内存 42%".into())));
        let w1 = ui.current_island_size().0;
        assert!(ui.set_pill_live_text(Some("CPU 18% · 内存 42%".into())));
        let w2 = ui.current_island_size().0;
        assert_eq!(w1, w2);
    }

    #[test]
    fn friendly_app_name_maps_common_and_custom_apps() {
        assert_eq!(friendly_app_name(Some("chrome.exe")), "Chrome");
        assert_eq!(friendly_app_name(Some("CHROME.EXE")), "Chrome");
        assert_eq!(friendly_app_name(Some("WeChat.exe")), "微信");
        assert_eq!(friendly_app_name(Some("Code.exe")), "VS Code");
        assert_eq!(friendly_app_name(Some("explorer.exe")), "资源管理器");
        assert_eq!(friendly_app_name(Some("myapp.exe")), "Myapp");
        assert_eq!(friendly_app_name(None), "未知来源");
        assert_eq!(friendly_app_name(Some("   ")), "未知来源");
    }

    #[test]
    fn adaptive_image_preview_and_responsive_viewport_bounds() {
        // Landscape screenshot -> wider than tall
        let (lw, lh) = IslandUiModel::adaptive_image_preview_size(1920, 1080, 0, 560.0, 420.0);
        assert!(lw > lh && lw <= 560.0 && lh <= 420.0);

        // Portrait mobile screenshot -> taller than wide (not stuck in a wide grey box)
        let (pw, ph) = IslandUiModel::adaptive_image_preview_size(400, 900, 0, 560.0, 420.0);
        assert!(ph > pw && pw >= 240.0 && ph <= 420.0);

        // Rotating 90 degrees swaps aspect ratio
        let (rw, rh) = IslandUiModel::adaptive_image_preview_size(400, 900, 90, 560.0, 420.0);
        assert!(rw > rh);

        // Compact laptop monitor clamps horizontal island cleanly inside work area
        let mut ui = IslandUiModel::default();
        ui.layout_mode = LayoutMode::Horizontal;
        ui.monitor_work_w = 700.0;
        ui.monitor_work_h = 600.0;
        let (ew, _) = ui.expanded_size();
        assert!(ew <= 700.0 - 64.0);
    }

    #[test]
    fn horizontal_delete_clamps_scroll_visual_and_tears_down_empty_preview() {
        let mut ui = IslandUiModel::default();
        ui.layout_mode = LayoutMode::Horizontal;
        ui.visibility = IslandVisibility::Expanded;
        ui.anim.expand_t = 1.0;
        ui.anim.expand_target = 1.0;
        let items: Vec<ClipboardItem> = (0..6).map(mock_item).collect();
        ui.replace_results(items.clone(), 6);
        ui.scroll_offset = 2;
        ui.anim.scroll_visual = 2.0;
        ui.anim.scroll_visual_initialized = true;
        ui.preview_open = true;
        ui.anim.preview_target = 1.0;
        ui.anim.preview_t = 1.0;
        let height_with_preview = ui.layered_window_logical_size().1;

        // Deleting two items shrinks max horizontal scroll from 2 -> 0; scroll_visual must clamp immediately.
        ui.replace_results(items[..4].to_vec(), 4);
        assert_eq!(ui.scroll_offset, 0);
        assert_eq!(ui.anim.scroll_visual, 0.0);
        assert!(!ui.needs_visual_settle());

        // Clearing all remaining items tears down preview completely so no phantom empty popup stays on screen.
        ui.replace_results(Vec::new(), 0);
        assert!(!ui.preview_open);
        assert!(!ui.preview_pinned);
        assert_eq!(ui.anim.preview_target, 0.0);
        assert_eq!(ui.anim.preview_t, 0.0);
        assert!(!ui.anim.scroll_visual_initialized);
        assert!(ui.layered_window_logical_size().1 < height_with_preview);
    }

    #[test]
    fn envelope_sizing_horizontal_glide_and_damped_lightbox() {
        let mut ui = IslandUiModel::default();
        ui.layout_mode = LayoutMode::Horizontal;
        let items: Vec<ClipboardItem> = (0..5).map(mock_item).collect();
        ui.replace_results(items, 5);

        let idle_pill_env = ui.layered_window_logical_size();
        ui.anim.expand_target = 1.0;
        let expand_frame1_env = ui.layered_window_logical_size();
        assert!(expand_frame1_env.0 > idle_pill_env.0 && expand_frame1_env.1 > idle_pill_env.1);

        // Envelope stays 100% rock-steady throughout every intermediate expand & collapse frame
        for _ in 0..12 {
            ui.step_animations(1.0 / 120.0, false, false, false);
            assert_eq!(ui.layered_window_logical_size(), expand_frame1_env);
        }
        ui.step_animations(1.0, false, false, true);

        // Horizontal selection glide (`sel_x`) and delete refill slide-in (`refill_offset`)
        let x0 = ui.selected_card_target_x().unwrap();
        assert!((ui.anim.sel_x - x0).abs() < 0.01);
        ui.move_selection(2);
        let x2 = ui.selected_card_target_x().unwrap();
        assert!(x2 > x0);
        assert!(ui.step_animations(1.0 / 120.0, false, false, false));
        assert!(ui.anim.sel_x > x0 && ui.anim.sel_x < x2);

        ui.anim.trigger_refill(1);
        assert_eq!(ui.refill_slot_shift(0), 0.0);
        assert!((ui.refill_slot_shift(2) - 1.0).abs() < 1e-4);
        assert!(ui.step_animations(1.0 / 60.0, false, false, false));
        assert!(ui.refill_slot_shift(2) < 1.0 && ui.refill_slot_shift(2) > 0.0);

        // Damped lightbox zoom & aspect-ratio morph
        let sel = ui.selected_index;
        ui.items[sel].item_type = ItemType::Image;
        ui.preview_open = true;
        ui.anim.preview_target = 1.0;
        ui.preview_img_dims = Some((1920, 1080));
        ui.step_animations(1.0, false, false, true);
        let (landscape_w, landscape_h) = ui.visual_preview_panel_size();

        ui.preview_img_dims = Some((400, 900));
        ui.preview_zoom = 2.0;
        assert!(ui.needs_visual_settle());
        assert!(ui.step_animations(1.0 / 120.0, false, false, false));
        let (mid_w, mid_h) = ui.visual_preview_panel_size();
        assert!(mid_w < landscape_w && mid_h > landscape_h);
        assert!(ui.anim.preview_zoom_vis > 1.0 && ui.anim.preview_zoom_vis < 2.0);
    }

    #[test]
    fn image_preview_zoom_around_cursor_and_bounded_pan() {
        let mut ui = IslandUiModel::default();
        ui.items = vec![mock_item(0)];
        ui.items[0].item_type = ItemType::Image;
        ui.preview_open = true;
        ui.anim.preview_target = 1.0;

        // 400x300 viewport showing 800x600 image (base_fit = 0.5 -> 400x300 at 1.0x)
        // Zooming 1.0 -> 2.0 around cursor (+80, +40) shifts pan so (+80, +40) stays anchored:
        // new_pan = 80 - (80 - 0) * 2.0 = -80, within max_pan_x = (800 - 400)/2 = 200.
        ui.zoom_preview_around(80.0, 40.0, 2.0, 400.0, 300.0, 800.0, 600.0);
        assert!((ui.preview_zoom - 2.0).abs() < 1e-4);
        assert!((ui.preview_pan_x - (-80.0)).abs() < 1e-3);
        assert!((ui.preview_pan_y - (-40.0)).abs() < 1e-3);

        // Dragging past corner bounds clamps cleanly to ±(200, 150)
        ui.preview_panning = true;
        ui.preview_pan_x = 999.0;
        ui.preview_pan_y = -999.0;
        ui.clamp_preview_pan(400.0, 300.0, 800.0, 600.0);
        assert!((ui.preview_pan_x - 200.0).abs() < 1e-3);
        assert!((ui.preview_pan_y - (-150.0)).abs() < 1e-3);

        // While actively panning, visual pan snaps 1:1 with zero lag
        ui.step_animations(1.0 / 120.0, false, false, false);
        assert!((ui.anim.preview_pan_x_vis - 200.0).abs() < 1e-3);
        assert!((ui.anim.preview_pan_y_vis - (-150.0)).abs() < 1e-3);

        // Resetting back to 1.0x glides smoothly toward (0, 0)
        ui.reset_zoom_and_pan();
        assert_eq!(ui.preview_zoom, 1.0);
        assert_eq!(ui.preview_pan_x, 0.0);
        assert!(ui.needs_visual_settle());
    }

    #[test]
    fn calendar_view_scopes_query_by_day_part_and_hour() {
        let mut ui = IslandUiModel::default();
        ui.active_view = IslandView::Calendar;
        ui.set_calendar_date(2026, 12, 30);

        let q_day = ui.to_list_query();
        let (day_s, day_e) = local_day_bounds_ms(2026, 12, 30);
        assert_eq!(q_day.from_ts_ms, Some(day_s));
        assert_eq!(q_day.to_ts_ms, Some(day_e - 1));

        ui.cal_day_part = DayPart::Afternoon;
        let q_pm = ui.to_list_query();
        let (pm_s, pm_e) = local_day_part_bounds_ms(2026, 12, 30, DayPart::Afternoon);
        assert_eq!(q_pm.from_ts_ms, Some(pm_s));
        assert_eq!(q_pm.to_ts_ms, Some(pm_e - 1));

        ui.cal_selected_hour = Some(15);
        let q_h = ui.to_list_query();
        let (h_s, h_e) = local_hour_bounds_ms(2026, 12, 30, 15);
        assert_eq!(q_h.from_ts_ms, Some(h_s));
        assert_eq!(q_h.to_ts_ms, Some(h_e - 1));

        // Shifting day resets hour/day-part back to full day cleanly
        ui.shift_calendar_day(-1);
        assert_eq!(ui.cal_day_key(), "2026-12-29");
        assert_eq!(ui.cal_selected_hour, None);
        assert_eq!(ui.cal_day_part, DayPart::All);

        // Horizontal Calendar uses vertical timeline rows on the right of the month sidebar
        ui.layout_mode = LayoutMode::Horizontal;
        assert!(ui.selected_card_target_x().is_none());
        assert!(ui.visible_rows() >= 3);
    }
}
