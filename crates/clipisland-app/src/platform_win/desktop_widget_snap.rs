//! Pure alignment / magnetic-snap geometry for desktop card move and resize.
//!
//! All positions and sizes here are **physical screen pixels**. Desktop card `x`/`y` are stored
//! in physical pixels while their `width`/`height` are DIPs; callers convert sizes with the
//! card DPI before using these helpers.

/// A screen-space card rectangle in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl SnapRect {
    pub fn left(&self) -> i32 {
        self.x
    }
    pub fn right(&self) -> i32 {
        self.x.saturating_add(self.w)
    }
    pub fn top(&self) -> i32 {
        self.y
    }
    pub fn bottom(&self) -> i32 {
        self.y.saturating_add(self.h)
    }
    pub fn center_x(&self) -> i32 {
        self.x.saturating_add(self.w / 2)
    }
    pub fn center_y(&self) -> i32 {
        self.y.saturating_add(self.h / 2)
    }
}

/// Where an alignment target comes from. Cards win ties against work-area guides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapSource {
    Card,
    WorkArea,
}

/// One candidate alignment line on an axis, in physical screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxisTarget {
    pub pos: i32,
    pub source: SnapSource,
}

/// Result of snapping a moving rectangle along one axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveSnap {
    /// Offset to apply to the proposed position so the nearest edge/center aligns.
    pub delta: i32,
    /// Card-local position (physical px from left/top) of the alignment guide.
    pub guide_local: i32,
}

/// Builds horizontal targets from the work area (left / center / right) and other cards
/// (left / center / right).
pub fn x_targets(others: &[SnapRect], work: Option<SnapRect>) -> Vec<AxisTarget> {
    let mut targets = Vec::with_capacity(others.len() * 3 + 3);
    if let Some(w) = work {
        targets.push(AxisTarget { pos: w.left(), source: SnapSource::WorkArea });
        targets.push(AxisTarget { pos: w.center_x(), source: SnapSource::WorkArea });
        targets.push(AxisTarget { pos: w.right(), source: SnapSource::WorkArea });
    }
    for r in others {
        targets.push(AxisTarget { pos: r.left(), source: SnapSource::Card });
        targets.push(AxisTarget { pos: r.center_x(), source: SnapSource::Card });
        targets.push(AxisTarget { pos: r.right(), source: SnapSource::Card });
    }
    targets
}

/// Builds vertical targets from the work area (top / middle / bottom) and other cards.
pub fn y_targets(others: &[SnapRect], work: Option<SnapRect>) -> Vec<AxisTarget> {
    let mut targets = Vec::with_capacity(others.len() * 3 + 3);
    if let Some(w) = work {
        targets.push(AxisTarget { pos: w.top(), source: SnapSource::WorkArea });
        targets.push(AxisTarget { pos: w.center_y(), source: SnapSource::WorkArea });
        targets.push(AxisTarget { pos: w.bottom(), source: SnapSource::WorkArea });
    }
    for r in others {
        targets.push(AxisTarget { pos: r.top(), source: SnapSource::Card });
        targets.push(AxisTarget { pos: r.center_y(), source: SnapSource::Card });
        targets.push(AxisTarget { pos: r.bottom(), source: SnapSource::Card });
    }
    targets
}

fn better_candidate(best: &Option<(i32, u8, i32, i32)>, abs_delta: i32, priority: u8) -> bool {
    match best {
        None => true,
        Some(b) => (abs_delta, priority) < (b.0, b.1),
    }
}

/// Snaps a moving rectangle along one axis. `pos` is the proposed left/top edge in physical
/// pixels and `size` its physical width/height. The moving card's left, center and right (or
/// top, middle, bottom) anchors are compared against all targets; the nearest within
/// `threshold` wins (ties prefer card targets and the earlier anchor).
pub fn snap_move_axis(pos: i32, size: i32, targets: &[AxisTarget], threshold: i32) -> Option<MoveSnap> {
    if threshold <= 0 || targets.is_empty() {
        return None;
    }
    let anchors = [
        (pos, 0i32),
        (pos.saturating_add(size / 2), size / 2),
        (pos.saturating_add(size), size),
    ];
    let mut best: Option<(i32, u8, i32, i32)> = None; // (abs_delta, priority, delta, guide_local)
    for &(anchor, local) in &anchors {
        for target in targets {
            let delta = target.pos.saturating_sub(anchor);
            let abs_delta = delta.abs();
            if abs_delta > threshold {
                continue;
            }
            let priority = match target.source {
                SnapSource::Card => 0u8,
                SnapSource::WorkArea => 1u8,
            };
            if better_candidate(&best, abs_delta, priority) {
                best = Some((abs_delta, priority, delta, local));
            }
        }
    }
    best.map(|(_, _, delta, guide_local)| MoveSnap { delta, guide_local })
}

/// Snaps a single moving edge (resize) to the nearest target within `threshold`, returning
/// the snapped edge position in physical pixels.
pub fn snap_edge(edge: i32, targets: &[AxisTarget], threshold: i32) -> Option<i32> {
    if threshold <= 0 {
        return None;
    }
    let mut best: Option<(i32, u8, i32)> = None; // (abs_delta, priority, snapped_pos)
    for target in targets {
        let delta = target.pos.saturating_sub(edge);
        let abs_delta = delta.abs();
        if abs_delta > threshold {
            continue;
        }
        let priority = match target.source {
            SnapSource::Card => 0u8,
            SnapSource::WorkArea => 1u8,
        };
        let better = match best {
            None => true,
            Some(b) => (abs_delta, priority) < (b.0, b.1),
        };
        if better {
            best = Some((abs_delta, priority, target.pos));
        }
    }
    best.map(|(_, _, pos)| pos)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> SnapRect {
        SnapRect { x, y, w, h }
    }

    #[test]
    fn targets_include_work_area_and_card_edges_and_centers() {
        let other = rect(500, 200, 200, 100);
        let work = rect(0, 0, 1920, 1040);
        let xs = x_targets(&[other], Some(work));
        let positions: Vec<i32> = xs.iter().map(|t| t.pos).collect();
        assert_eq!(positions, vec![0, 960, 1920, 500, 600, 700]);
        assert_eq!(xs[0].source, SnapSource::WorkArea);
        assert_eq!(xs[3].source, SnapSource::Card);
        let ys = y_targets(&[other], Some(work));
        let positions: Vec<i32> = ys.iter().map(|t| t.pos).collect();
        assert_eq!(positions, vec![0, 520, 1040, 200, 250, 300]);
        // Without a work area only sibling cards contribute.
        assert_eq!(x_targets(&[other], None).len(), 3);
        assert!(x_targets(&[], None).is_empty());
    }

    #[test]
    fn move_snaps_left_center_and_right_edges() {
        let targets = vec![
            AxisTarget { pos: 500, source: SnapSource::Card },
            AxisTarget { pos: 600, source: SnapSource::Card },
            AxisTarget { pos: 700, source: SnapSource::Card },
        ];
        // Left edge is 3 px from 500.
        let left = snap_move_axis(503, 220, &targets, 8).unwrap();
        assert_eq!((left.delta, left.guide_local), (-3, 0));
        // Center is 2 px from 600: card x=490 + 110 = 600.
        let center = snap_move_axis(488, 220, &targets, 8).unwrap();
        assert_eq!((center.delta, center.guide_local), (2, 110));
        // Right edge is 4 px from 700.
        let right = snap_move_axis(476, 220, &targets, 8).unwrap();
        assert_eq!((right.delta, right.guide_local), (4, 220));
        // Just outside threshold: 478 + 220 = 698 -> distance 2, still snaps; use 470.
        assert!(snap_move_axis(470, 220, &targets, 8).is_none());
    }

    #[test]
    fn move_respects_threshold_boundary_and_prefers_nearest() {
        let targets = vec![
            AxisTarget { pos: 100, source: SnapSource::Card },
            AxisTarget { pos: 105, source: SnapSource::Card },
        ];
        let snap = snap_move_axis(101, 40, &targets, 8).unwrap();
        assert_eq!(snap.delta, -1);
        assert_eq!(snap.guide_local, 0);
        // 40-wide rect at x=40 spans 40..80, whose anchors are all > 8 px from 100.
        assert!(snap_move_axis(40, 40, &targets, 8).is_none());
        assert!(snap_move_axis(101, 40, &targets, 0).is_none());
        assert!(snap_move_axis(101, 40, &[], 8).is_none());
    }

    #[test]
    fn card_targets_win_ties_against_work_area() {
        let targets = vec![
            AxisTarget { pos: 300, source: SnapSource::WorkArea },
            AxisTarget { pos: 300, source: SnapSource::Card },
        ];
        // Same position: result is identical, but source selection must not panic and delta is 0.
        let snap = snap_move_axis(300, 100, &targets, 8).unwrap();
        assert_eq!(snap, MoveSnap { delta: 0, guide_local: 0 });

        // A nearer work-area target still wins over a farther card target.
        let targets = vec![
            AxisTarget { pos: 303, source: SnapSource::WorkArea },
            AxisTarget { pos: 306, source: SnapSource::Card },
        ];
        assert_eq!(snap_move_axis(300, 100, &targets, 8).unwrap().delta, 3);
    }

    #[test]
    fn edge_snap_moves_resize_edge_to_nearest_target() {
        let targets = vec![
            AxisTarget { pos: 1000, source: SnapSource::WorkArea },
            AxisTarget { pos: 500, source: SnapSource::Card },
            AxisTarget { pos: 600, source: SnapSource::Card },
        ];
        assert_eq!(snap_edge(596, &targets, 8), Some(600));
        assert_eq!(snap_edge(591, &targets, 8), None);
        assert_eq!(snap_edge(1004, &targets, 8), Some(1000));
        assert_eq!(snap_edge(596, &targets, 0), None);
        // Two targets in range: choose nearest.
        let dense = vec![
            AxisTarget { pos: 594, source: SnapSource::Card },
            AxisTarget { pos: 600, source: SnapSource::Card },
        ];
        assert_eq!(snap_edge(598, &dense, 8), Some(600));
        // Exact tie prefers the earlier target.
        assert_eq!(snap_edge(597, &dense, 8), Some(594));
    }

    #[test]
    fn snap_rect_helpers_handle_negative_coordinates() {
        let r = rect(-1920, -200, 300, 400);
        assert_eq!((r.left(), r.right(), r.center_x()), (-1920, -1620, -1770));
        assert_eq!((r.top(), r.bottom(), r.center_y()), (-200, 200, 0));
    }
}
