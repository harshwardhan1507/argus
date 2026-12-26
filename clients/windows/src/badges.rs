//! OS-neutral numbered control badge layout for click-through overlay hints.
//!
//! Consumes Phase 4's [`NumberedControl`] list and computes DPI-scaled,
//! viewport-clamped, non-overlapping badge rectangles without touching any
//! Windows APIs.

use crate::uia::NumberedControl;

const BASE_BADGE_WIDTH: f64 = 24.0;
const BASE_BADGE_HEIGHT: f64 = 20.0;
const BASE_INSET: f64 = 2.0;
const BASE_GAP: f64 = 2.0;
const BASE_EXTRA_CHAR_WIDTH: f64 = 7.0;

/// A laid-out numbered overlay badge in viewport coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct Badge {
    /// 1-based control index matching [`NumberedControl::index`].
    pub index: usize,
    /// Display label rendered inside the badge (e.g. `"1"`).
    pub text: String,
    /// Badge bounding box as `[left, top, right, bottom]` in pixels.
    pub rect: [i32; 4],
    /// Badge center point as `[x, y]` in pixels.
    pub center: [i32; 2],
    /// Effective normalized DPI scale used for layout.
    pub scale: f64,
}

fn normalize_scale(dpi_scale: f64) -> f64 {
    if !dpi_scale.is_finite() || dpi_scale <= 0.0 {
        1.0
    } else {
        dpi_scale
    }
}

/// Base badge dimensions `(width, height)` in physical pixels for `dpi_scale`.
///
/// Scales cleanly for 1.0 (100%), 1.25 (125%), 1.5 (150%), etc., and clamps
/// invalid, zero, negative, NaN, or infinite scales to `1.0`.
pub fn badge_size_px(dpi_scale: f64) -> (i32, i32) {
    let scale = normalize_scale(dpi_scale);
    let width = (BASE_BADGE_WIDTH * scale).round().max(1.0) as i32;
    let height = (BASE_BADGE_HEIGHT * scale).round().max(1.0) as i32;
    (width, height)
}

fn badge_width_for_text(text: &str, base_width: i32, scale: f64) -> i32 {
    let extra_chars = text.len().saturating_sub(2) as f64;
    let extra_px = (extra_chars * BASE_EXTRA_CHAR_WIDTH * scale).round() as i32;
    base_width.saturating_add(extra_px)
}

fn rects_overlap(a: [i32; 4], b: [i32; 4]) -> bool {
    a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1]
}

fn clamp_rect(left: i32, top: i32, w: i32, h: i32, viewport: [i32; 4]) -> [i32; 4] {
    let [vl, vt, vr, vb] = viewport;
    let vw = vr.saturating_sub(vl).max(0);
    let vh = vb.saturating_sub(vt).max(0);
    let bw = w.clamp(0, vw);
    let bh = h.clamp(0, vh);
    let max_left = vr.saturating_sub(bw);
    let max_top = vb.saturating_sub(bh);
    let clamped_left = left.clamp(vl, max_left);
    let clamped_top = top.clamp(vt, max_top);
    [clamped_left, clamped_top, clamped_left + bw, clamped_top + bh]
}

fn overlaps_any(candidate: [i32; 4], placed: &[Badge]) -> Option<[i32; 4]> {
    placed.iter().map(|b| b.rect).find(|r| rects_overlap(candidate, *r))
}

fn resolve_collision(
    anchor_left: i32,
    anchor_top: i32,
    bw: i32,
    bh: i32,
    gap: i32,
    viewport: [i32; 4],
    placed: &[Badge],
) -> [i32; 4] {
    let initial = clamp_rect(anchor_left, anchor_top, bw, bh, viewport);
    if overlaps_any(initial, placed).is_none() {
        return initial;
    }

    let [_vl, _vt, vr, vb] = viewport;
    let max_left = vr.saturating_sub(bw);
    let max_top = vb.saturating_sub(bh);

    let mut cur_y = initial[1];
    loop {
        let mut cur_x = initial[0];
        let mut next_row_y: Option<i32> = None;
        while cur_x <= max_left {
            let candidate = clamp_rect(cur_x, cur_y, bw, bh, viewport);
            match overlaps_any(candidate, placed) {
                None => return candidate,
                Some(hit) => {
                    let row_candidate = hit[3].saturating_add(gap);
                    if row_candidate > cur_y {
                        next_row_y = Some(match next_row_y {
                            Some(prev) => prev.min(row_candidate),
                            None => row_candidate,
                        });
                    }
                    let next_x = hit[2].saturating_add(gap);
                    if next_x <= cur_x {
                        break;
                    }
                    cur_x = next_x;
                }
            }
        }
        match next_row_y {
            Some(ny) if ny <= max_top => cur_y = ny,
            _ => break,
        }
    }

    // Fallback: if the viewport is completely saturated, keep the clamped anchor.
    initial
}

/// Lay out numbered control badges inside `viewport` (`[left, top, right, bottom]`).
///
/// - Anchors each badge at the top-left corner of its control (slightly inset).
/// - Skips controls with invalid/non-positive dimensions or completely outside `viewport`.
/// - Clamps every badge strictly inside `viewport`.
/// - Nudges colliding badges right (then down) to avoid overlapping previously placed badges
///   while remaining inside `viewport`.
pub fn layout_badges(controls: &[NumberedControl], viewport: [i32; 4], dpi_scale: f64) -> Vec<Badge> {
    let [vl, vt, vr, vb] = viewport;
    if vr <= vl || vb <= vt {
        return Vec::new();
    }

    let scale = normalize_scale(dpi_scale);
    let (base_w, base_h) = badge_size_px(scale);
    let inset = (BASE_INSET * scale).round() as i32;
    let gap = (BASE_GAP * scale).round().max(1.0) as i32;

    let mut placed: Vec<Badge> = Vec::with_capacity(controls.len());
    for control in controls {
        let [x, y, w, h] = control.rect;
        if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
            continue;
        }
        let right = x + w;
        let bottom = y + h;
        if right <= vl as f64 || x >= vr as f64 || bottom <= vt as f64 || y >= vb as f64 {
            continue;
        }

        let text = control.index.to_string();
        let bw = badge_width_for_text(&text, base_w, scale).min(vr.saturating_sub(vl));
        let bh = base_h.min(vb.saturating_sub(vt));

        let anchor_left = (x.round() as i32).saturating_add(inset);
        let anchor_top = (y.round() as i32).saturating_add(inset);

        let rect = resolve_collision(anchor_left, anchor_top, bw, bh, gap, viewport, &placed);
        let center = [rect[0] + (rect[2] - rect[0]) / 2, rect[1] + (rect[3] - rect[1]) / 2];

        placed.push(Badge {
            index: control.index,
            text,
            rect,
            center,
            scale,
        });
    }

    placed
}

/// Look up a laid-out badge by its 1-based control index.
///
/// Returns `None` for `0` or any index not present in `badges`.
pub fn hit_test(badges: &[Badge], index: usize) -> Option<&Badge> {
    if index == 0 {
        return None;
    }
    badges.iter().find(|b| b.index == index)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctrl(index: usize, rect: [f64; 4]) -> NumberedControl {
        NumberedControl {
            index,
            element_id: format!("el-{index}"),
            role: "button".into(),
            label: format!("Button {index}"),
            rect,
        }
    }

    fn assert_inside(rect: [i32; 4], viewport: [i32; 4]) {
        assert!(rect[0] >= viewport[0], "left {} < {}", rect[0], viewport[0]);
        assert!(rect[1] >= viewport[1], "top {} < {}", rect[1], viewport[1]);
        assert!(rect[2] <= viewport[2], "right {} > {}", rect[2], viewport[2]);
        assert!(rect[3] <= viewport[3], "bottom {} > {}", rect[3], viewport[3]);
        assert!(rect[2] > rect[0], "non-positive width in {rect:?}");
        assert!(rect[3] > rect[1], "non-positive height in {rect:?}");
    }

    #[test]
    fn badge_size_scales_monotonically_and_clamps_invalid_scales() {
        let s100 = badge_size_px(1.0);
        let s125 = badge_size_px(1.25);
        let s150 = badge_size_px(1.5);

        assert!(s100.0 > 0 && s100.1 > 0);
        assert!(s125.0 > s100.0 && s125.1 > s100.1);
        assert!(s150.0 > s125.0 && s150.1 > s125.1);

        assert_eq!(badge_size_px(0.0), s100);
        assert_eq!(badge_size_px(-1.5), s100);
        assert_eq!(badge_size_px(f64::NAN), s100);
        assert_eq!(badge_size_px(f64::INFINITY), s100);
        assert_eq!(badge_size_px(f64::NEG_INFINITY), s100);
    }

    #[test]
    fn layout_clamps_badges_inside_all_four_viewport_edges() {
        let viewport = [100, 50, 500, 350];
        let controls = vec![
            // Partially off left edge
            ctrl(1, [80.0, 120.0, 60.0, 40.0]),
            // Partially off top edge
            ctrl(2, [200.0, 30.0, 60.0, 40.0]),
            // Near right edge
            ctrl(3, [490.0, 120.0, 60.0, 40.0]),
            // Near bottom edge
            ctrl(4, [200.0, 340.0, 60.0, 40.0]),
            // Bottom-right corner
            ctrl(5, [495.0, 345.0, 50.0, 50.0]),
        ];

        let badges = layout_badges(&controls, viewport, 1.25);
        assert_eq!(badges.len(), 5);
        for badge in &badges {
            assert_inside(badge.rect, viewport);
            assert_eq!(badge.scale, 1.25);
            assert_eq!(badge.text, badge.index.to_string());
            assert_eq!(badge.center[0], (badge.rect[0] + badge.rect[2]) / 2);
            assert_eq!(badge.center[1], (badge.rect[1] + badge.rect[3]) / 2);
        }
    }

    #[test]
    fn layout_avoids_overlapping_adjacent_controls() {
        let viewport = [0, 0, 800, 600];
        let controls = vec![
            ctrl(1, [10.0, 10.0, 20.0, 20.0]),
            ctrl(2, [12.0, 10.0, 20.0, 20.0]),
            ctrl(3, [10.0, 12.0, 20.0, 20.0]),
        ];

        let badges = layout_badges(&controls, viewport, 1.0);
        assert_eq!(badges.len(), 3);
        for i in 0..badges.len() {
            assert_inside(badges[i].rect, viewport);
            for j in (i + 1)..badges.len() {
                assert!(
                    !rects_overlap(badges[i].rect, badges[j].rect),
                    "badge {} ({:?}) overlaps badge {} ({:?})",
                    badges[i].index,
                    badges[i].rect,
                    badges[j].index,
                    badges[j].rect
                );
            }
        }
    }

    #[test]
    fn layout_skips_offscreen_and_degenerate_controls() {
        let viewport = [100, 100, 400, 300];
        let controls = vec![
            // Completely left
            ctrl(1, [0.0, 150.0, 100.0, 30.0]),
            // Completely right
            ctrl(2, [400.0, 150.0, 50.0, 30.0]),
            // Completely above
            ctrl(3, [150.0, 50.0, 50.0, 50.0]),
            // Completely below
            ctrl(4, [150.0, 300.0, 50.0, 50.0]),
            // Zero width
            ctrl(5, [150.0, 150.0, 0.0, 30.0]),
            // Negative height
            ctrl(6, [150.0, 150.0, 30.0, -10.0]),
            // Visible control
            ctrl(7, [150.0, 150.0, 80.0, 30.0]),
        ];

        let badges = layout_badges(&controls, viewport, 1.0);
        assert_eq!(badges.len(), 1);
        assert_eq!(badges[0].index, 7);
        assert_eq!(badges[0].text, "7");
        assert_inside(badges[0].rect, viewport);

        // Empty/inverted viewport produces no badges.
        assert!(layout_badges(&controls, [100, 100, 100, 300], 1.0).is_empty());
        assert!(layout_badges(&controls, [400, 100, 100, 300], 1.0).is_empty());
    }

    #[test]
    fn layout_collision_nudges_down_when_right_edge_is_blocked() {
        let viewport = [0, 0, 60, 100];
        let controls = vec![ctrl(1, [30.0, 10.0, 20.0, 20.0]), ctrl(2, [30.0, 10.0, 20.0, 20.0])];

        let badges = layout_badges(&controls, viewport, 1.0);
        assert_eq!(badges.len(), 2);
        assert_inside(badges[0].rect, viewport);
        assert_inside(badges[1].rect, viewport);
        assert!(!rects_overlap(badges[0].rect, badges[1].rect));
        assert!(badges[1].rect[1] >= badges[0].rect[3]);
    }

    #[test]
    fn hit_test_finds_by_one_based_index() {
        let viewport = [0, 0, 400, 300];
        let controls = vec![
            ctrl(1, [10.0, 10.0, 60.0, 30.0]),
            ctrl(2, [100.0, 10.0, 60.0, 30.0]),
            ctrl(3, [200.0, 10.0, 60.0, 30.0]),
        ];
        let badges = layout_badges(&controls, viewport, 1.5);

        assert!(hit_test(&badges, 0).is_none());
        assert_eq!(hit_test(&badges, 1).map(|b| b.text.as_str()), Some("1"));
        assert_eq!(hit_test(&badges, 2).map(|b| b.text.as_str()), Some("2"));
        assert_eq!(hit_test(&badges, 3).map(|b| b.text.as_str()), Some("3"));
        assert!(hit_test(&badges, 4).is_none());
    }
}
