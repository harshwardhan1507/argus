//! Natural, intent-driven Cubic Bézier cursor motion engine.
//!
//! Replaces straight-line, fixed-duration, downward-biased movement with:
//! - Multidirectional Cubic Bézier arcs sized proportionally to distance.
//! - Smooth cubic ease-in-out acceleration and deceleration.
//! - Distance-dependent duration (short hops ~180 ms, long glides up to ~620 ms).
//! - Velocity continuity when retargeting mid-flight (no abrupt snap).
//! - Frame-rate-independent sampling from elapsed wall time.
//! - Exact endpoint convergence onto the target coordinate.
//! - Collision-avoiding anchor placement on target window rectangles.

use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point2 {
    pub x: f64,
    pub y: f64,
}

impl Point2 {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn dist(self, other: Self) -> f64 {
        ((other.x - self.x).powi(2) + (other.y - self.y).powi(2)).sqrt()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionMetrics {
    pub req_id: u64,
    pub planned_ms: u64,
    pub actual_ms: u64,
    pub first_frame_ms: u64,
    pub interrupted: bool,
    pub target: Point2,
    pub final_pos: Point2,
    pub error_px: f64,
}

impl MotionMetrics {
    pub fn to_json(&self) -> String {
        format!(
            r#"{{"req_id":{},"planned_ms":{},"actual_ms":{},"first_frame_ms":{},"interrupted":{},"target":[{:.1},{:.1}],"final_pos":[{:.1},{:.1}],"error_px":{:.2}}}"#,
            self.req_id,
            self.planned_ms,
            self.actual_ms,
            self.first_frame_ms,
            self.interrupted,
            self.target.x,
            self.target.y,
            self.final_pos.x,
            self.final_pos.y,
            self.error_px
        )
    }
}

#[derive(Debug, Clone, Copy)]
pub struct BezierTrajectory {
    p0: Point2,
    p1: Point2,
    p2: Point2,
    p3: Point2,
    req_id: u64,
    scheduled_at: Instant,
    first_frame_at: Option<Instant>,
    duration_s: f64,
    hide_after_ms: Option<u32>,
    seed_sign: f64,
}

fn cubic_bezier(p0: Point2, p1: Point2, p2: Point2, p3: Point2, t: f64) -> Point2 {
    let u = 1.0 - t;
    let uu = u * u;
    let uuu = uu * u;
    let tt = t * t;
    let ttt = tt * t;
    Point2 {
        x: uuu * p0.x + 3.0 * uu * t * p1.x + 3.0 * u * tt * p2.x + ttt * p3.x,
        y: uuu * p0.y + 3.0 * uu * t * p1.y + 3.0 * u * tt * p2.y + ttt * p3.y,
    }
}

fn cubic_bezier_deriv(p0: Point2, p1: Point2, p2: Point2, p3: Point2, t: f64) -> Point2 {
    let u = 1.0 - t;
    Point2 {
        x: 3.0 * u * u * (p1.x - p0.x) + 6.0 * u * t * (p2.x - p1.x) + 3.0 * t * t * (p3.x - p2.x),
        y: 3.0 * u * u * (p1.y - p0.y) + 6.0 * u * t * (p2.y - p1.y) + 3.0 * t * t * (p3.y - p2.y),
    }
}

/// Smooth cubic ease-in-out: gentle start, confident cruise, soft landing.
pub fn ease_in_out_cubic(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Derivative of cubic ease-in-out (used for velocity continuity when retargeting).
fn ease_in_out_cubic_deriv(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        12.0 * t * t
    } else {
        3.0 * (-2.0 * t + 2.0).powi(2)
    }
}

/// Duration scales smoothly with travel distance (180 ms ..= 620 ms).
pub fn duration_for_distance(dist_px: f64) -> f64 {
    (0.18 + (dist_px / 2200.0).clamp(0.0, 1.0) * 0.44).clamp(0.18, 0.62)
}

impl BezierTrajectory {
    /// Plan a natural curved trajectory from `from` to `to`.
    /// When `initial_velocity` is supplied (retargeting mid-flight), `p1` preserves
    /// the current velocity direction and magnitude for seamless motion continuity.
    pub fn plan(
        from: Point2,
        to: Point2,
        initial_velocity: Option<Point2>,
        now: Instant,
        hide_after_ms: Option<u32>,
        curve_variant: u64,
    ) -> Self {
        Self::plan_with_options(
            from,
            to,
            initial_velocity,
            now,
            hide_after_ms,
            curve_variant,
            0,
            1.0,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn plan_with_options(
        from: Point2,
        to: Point2,
        initial_velocity: Option<Point2>,
        now: Instant,
        hide_after_ms: Option<u32>,
        curve_variant: u64,
        req_id: u64,
        speed_multiplier: f64,
        reduced_motion: bool,
    ) -> Self {
        let dist = from.dist(to);
        let duration_s = if reduced_motion {
            0.001
        } else {
            (duration_for_distance(dist) / speed_multiplier.clamp(0.5, 2.5)).clamp(0.10, 0.75)
        };
        let dx = to.x - from.x;
        let dy = to.y - from.y;
        let seed_sign = if curve_variant.is_multiple_of(2) { 1.0 } else { -1.0 };

        // Unit perpendicular normal to travel direction (natural arc, never always down!).
        let (nx, ny) = if dist > 1.0 && !reduced_motion {
            (-dy / dist, dx / dist)
        } else {
            (0.0, 0.0)
        };
        let arc_mag = if reduced_motion {
            0.0
        } else {
            (dist * 0.14).clamp(0.0, 110.0) * seed_sign
        };

        let p1 = if let Some(vel) = initial_velocity
            && !reduced_motion
        {
            // Preserve tangent direction while capping overshoot on sharp direction changes.
            let scale = (duration_s / 3.0).clamp(0.02, 0.25);
            let ox = (vel.x * scale).clamp(-260.0, 260.0);
            let oy = (vel.y * scale).clamp(-260.0, 260.0);
            Point2::new(from.x + ox, from.y + oy)
        } else {
            Point2::new(from.x + dx * 0.30 + nx * arc_mag, from.y + dy * 0.30 + ny * arc_mag)
        };

        let p2 = Point2::new(
            from.x + dx * 0.72 + nx * arc_mag * 0.45,
            from.y + dy * 0.72 + ny * arc_mag * 0.45,
        );

        Self {
            p0: from,
            p1,
            p2,
            p3: to,
            req_id,
            scheduled_at: now,
            first_frame_at: None,
            duration_s,
            hide_after_ms,
            seed_sign,
        }
    }

    pub fn req_id(&self) -> u64 {
        self.req_id
    }

    pub fn planned_ms(&self) -> u64 {
        (self.duration_s * 1000.0).round() as u64
    }

    pub fn hide_after_ms(&self) -> Option<u32> {
        self.hide_after_ms
    }

    pub fn target(&self) -> Point2 {
        self.p3
    }

    pub fn curve_sign(&self) -> f64 {
        self.seed_sign
    }

    /// Sample `(position, velocity_px_per_s, done)` at wall-clock time `now`.
    pub fn sample_mut(&mut self, now: Instant) -> (Point2, Point2, bool) {
        if self.first_frame_at.is_none() {
            self.first_frame_at = Some(now);
        }
        self.sample(now)
    }

    pub fn sample(&self, now: Instant) -> (Point2, Point2, bool) {
        let elapsed = now.saturating_duration_since(self.scheduled_at).as_secs_f64();
        let raw_t = (elapsed / self.duration_s).clamp(0.0, 1.0);
        if raw_t >= 1.0 {
            return (self.p3, Point2::new(0.0, 0.0), true);
        }
        let u = ease_in_out_cubic(raw_t);
        let pos = cubic_bezier(self.p0, self.p1, self.p2, self.p3, u);
        let dpos = cubic_bezier_deriv(self.p0, self.p1, self.p2, self.p3, u);
        let du_dt = ease_in_out_cubic_deriv(raw_t) / self.duration_s;
        let vel = Point2::new(dpos.x * du_dt, dpos.y * du_dt);
        (pos, vel, false)
    }

    pub fn metrics(&self, now: Instant, final_pos: Point2, interrupted: bool) -> MotionMetrics {
        let actual_ms = now.saturating_duration_since(self.scheduled_at).as_millis() as u64;
        let first_frame_ms = self
            .first_frame_at
            .map(|t| t.saturating_duration_since(self.scheduled_at).as_millis() as u64)
            .unwrap_or(actual_ms);
        MotionMetrics {
            req_id: self.req_id,
            planned_ms: self.planned_ms(),
            actual_ms,
            first_frame_ms,
            interrupted,
            target: self.p3,
            final_pos,
            error_px: final_pos.dist(self.p3),
        }
    }

    /// Dynamically update the destination if the target window moved mid-flight.
    pub fn update_target(&mut self, new_target: Point2) {
        if self.p3.dist(new_target) > 12.0 {
            self.p3 = new_target;
        }
    }
}

/// Choose a clean, non-obstructing acknowledgement point on a verified window
/// rect `[left, top, right, bottom]` (physical screen pixels).
/// Anchors near the upper-left title-bar region so the giant cursor never blocks
/// central content, clamped inside the window bounds.
pub fn window_ack_point(bounds: [i32; 4]) -> Point2 {
    let [l, t, r, b] = bounds;
    let w = (r - l).max(1) as f64;
    let h = (b - t).max(1) as f64;
    let min_x = l as f64;
    let max_x = (r as f64).max(min_x);
    let min_y = t as f64;
    let max_y = (b as f64).max(min_y);
    let ox = (w * 0.14).clamp(48.0, 220.0).min(w * 0.5);
    let oy = (h * 0.08).clamp(26.0, 64.0).min(h * 0.5);
    Point2::new((min_x + ox).clamp(min_x, max_x), (min_y + oy).clamp(min_y, max_y))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn lands_exactly_on_target_for_short_and_long_hops() {
        let now = Instant::now();
        for (i, (from, to)) in [
            // Short hops
            (Point2::new(300.0, 300.0), Point2::new(305.0, 302.0)),
            (Point2::new(500.0, 500.0), Point2::new(480.0, 530.0)),
            // Long hops in all quadrants
            (Point2::new(100.0, 100.0), Point2::new(1800.0, 900.0)),
            (Point2::new(1800.0, 1400.0), Point2::new(200.0, 120.0)),
            (Point2::new(800.0, 200.0), Point2::new(800.0, 1200.0)),
            (Point2::new(500.0, 900.0), Point2::new(1200.0, 900.0)),
        ]
        .into_iter()
        .enumerate()
        {
            let traj = BezierTrajectory::plan(from, to, None, now, None, i as u64);
            let (p_start, _, done_start) = traj.sample(now);
            assert!(!done_start);
            assert!(p_start.dist(from) < 0.01);
            let (p_end, v_end, done_end) = traj.sample(now + Duration::from_secs(2));
            assert!(done_end);
            assert_eq!(p_end, to, "must converge precisely to target hotspot");
            assert_eq!(v_end, Point2::new(0.0, 0.0));
        }
    }

    #[test]
    fn mid_flight_retarget_preserves_smooth_velocity_direction() {
        let t0 = Instant::now();
        let first = BezierTrajectory::plan(Point2::new(100.0, 100.0), Point2::new(1000.0, 100.0), None, t0, None, 0);
        let t_mid = t0 + Duration::from_millis(120);
        let (mid_pos, mid_vel, _) = first.sample(t_mid);
        assert!(mid_vel.x > 0.0);
        let second = BezierTrajectory::plan(mid_pos, Point2::new(200.0, 900.0), Some(mid_vel), t_mid, None, 1);
        let (after, _, _) = second.sample(t_mid + Duration::from_millis(16));
        // Should continue smoothly rightward briefly instead of snapping instantaneously left.
        assert!(after.x > mid_pos.x, "velocity continuity should ease direction change");
    }

    #[test]
    fn window_ack_point_stays_near_upper_title_area() {
        let p = window_ack_point([200, 100, 1800, 1200]);
        assert!((248.0..=420.0).contains(&p.x));
        assert!((126.0..=164.0).contains(&p.y));
    }

    #[test]
    fn window_ack_point_stays_inside_scaled_dpi_and_compact_rects() {
        // 100%, 125%, and 150% DPI scaled window rects.
        let base = [160.0, 90.0, 1440.0, 990.0];
        for scale in [1.0_f64, 1.25, 1.5] {
            let bounds = [
                (base[0] * scale).round() as i32,
                (base[1] * scale).round() as i32,
                (base[2] * scale).round() as i32,
                (base[3] * scale).round() as i32,
            ];
            let p = window_ack_point(bounds);
            assert!(
                p.x >= bounds[0] as f64 && p.x <= bounds[2] as f64,
                "scale={scale} x={} outside [{}, {}]",
                p.x,
                bounds[0],
                bounds[2]
            );
            assert!(
                p.y >= bounds[1] as f64 && p.y <= bounds[3] as f64,
                "scale={scale} y={} outside [{}, {}]",
                p.y,
                bounds[1],
                bounds[3]
            );
            // Anchored in the upper-left quadrant rather than biased downward.
            let mid_y = (bounds[1] + bounds[3]) as f64 * 0.5;
            assert!(p.y < mid_y, "scale={scale} ack point should stay in upper half");
        }

        // Compact taskbar-button-sized rect must stay strictly inside bounds.
        let compact = [500, 1032, 548, 1072];
        let p = window_ack_point(compact);
        assert!(p.x >= compact[0] as f64 && p.x <= compact[2] as f64);
        assert!(p.y >= compact[1] as f64 && p.y <= compact[3] as f64);
    }

    #[test]
    fn reduced_motion_converges_immediately_and_metrics_report_zero_error() {
        let t0 = Instant::now();
        let mut traj = BezierTrajectory::plan_with_options(
            Point2::new(100.0, 100.0),
            Point2::new(1200.0, 800.0),
            None,
            t0,
            Some(1200),
            0,
            42,
            1.0,
            true,
        );
        assert_eq!(traj.planned_ms(), 1);
        let (pos, _, done) = traj.sample_mut(t0 + Duration::from_millis(5));
        assert!(done);
        assert_eq!(pos, Point2::new(1200.0, 800.0));
        let m = traj.metrics(t0 + Duration::from_millis(5), pos, false);
        assert_eq!(m.req_id, 42);
        assert_eq!(m.error_px, 0.0);
        assert!(!m.interrupted);
    }
}
