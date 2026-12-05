use std::time::Duration;

use smithay::utils::{Logical, Point, Rectangle};

use crate::input::grab::ResizeHandle;

// Screen-space, not world-space: the extra target keeps a useful size when
// the Field is zoomed, and both mouse and touchpad use their delivered motion.
#[derive(Clone, Copy, Debug, Default)]
pub struct ResizeMotion {
    last: Option<Duration>,
    start: Point<f64, Logical>,
    end: Point<f64, Logical>,
    velocity: Point<f64, Logical>,
    dwell: Option<(Point<f64, Logical>, Duration)>,
}

const LOOKAHEAD_SECONDS: f64 = 0.045;
const FRESH: Duration = Duration::from_millis(75);
const STALE: Duration = Duration::from_millis(170);
// A little touchpad jitter should not reset the pause. Compare to the
// starting position, not the previous event, so slow drift still resets it.
const DWELL_JITTER_PX: f64 = 2.0;
const MAX_DWELL_BONUS_PX: f64 = 12.0;

#[derive(Clone, Copy, Debug, Default)]
pub struct Approach {
    start: Option<Point<f64, Logical>>,
    projected: Point<f64, Logical>,
    expires_at: Option<Duration>,
    dwelling: bool,
}

impl ResizeMotion {
    pub fn record(&mut self, before: (f64, f64), after: (f64, f64), now: Duration) {
        let before = Point::from(before);
        let after = Point::from(after);
        let delta: Point<f64, Logical> = after - before;
        let dt = self
            .last
            .filter(|_| self.end == before)
            .map(|last| now.saturating_sub(last));
        if !delta.x.is_finite() || !delta.y.is_finite() {
            *self = Self::default();
            return;
        }
        if self.dwell.is_none_or(|(anchor, _)| {
            let offset = after - anchor;
            offset.x.hypot(offset.y) > DWELL_JITTER_PX || self.end != before
        }) {
            self.dwell = Some((after, now));
        }
        self.last = Some(now);
        self.start = before;
        self.end = after;
        if delta == Point::from((0.0, 0.0)) {
            self.velocity = Point::from((0.0, 0.0));
            return;
        }
        let Some(dt) = dt.filter(|dt| *dt <= FRESH) else {
            self.velocity = Point::from((0.0, 0.0));
            return;
        };
        let seconds = dt.as_secs_f64().max(0.001);
        let alpha = seconds / (seconds + 0.012);
        let smooth = |previous: f64, distance: f64| {
            let sample = (distance / seconds).clamp(-4000.0, 4000.0);
            // Never let an old approach continue boosting after a reversal.
            if previous.is_sign_positive() != sample.is_sign_positive() || sample == 0.0 {
                sample * alpha
            } else {
                previous + (sample - previous) * alpha
            }
        };
        self.velocity = Point::from((
            smooth(self.velocity.x, delta.x),
            smooth(self.velocity.y, delta.y),
        ));
    }

    pub fn dwell_deadline(self, dwell_ms: u16) -> Option<Duration> {
        self.dwell
            .filter(|_| dwell_ms > 0)
            .map(|(_, since)| since + Duration::from_millis(u64::from(dwell_ms)))
    }

    pub fn approach(self, now: Duration, dwell_ms: u16) -> Approach {
        let dwelling = self
            .dwell_deadline(dwell_ms)
            .is_some_and(|deadline| now >= deadline);
        if self
            .last
            .is_none_or(|last| now.saturating_sub(last) >= STALE)
        {
            return Approach {
                dwelling,
                ..Approach::default()
            };
        }
        Approach {
            start: Some(self.start),
            projected: Point::from((
                self.velocity.x * LOOKAHEAD_SECONDS,
                self.velocity.y * LOOKAHEAD_SECONDS,
            )),
            expires_at: self.last.map(|last| last + STALE),
            dwelling,
        }
    }
}

fn nearer_side(point: f64, size: f64, reach: f64) -> Option<bool> {
    let dist_to_end = size - point;
    if point.abs() <= reach && point <= dist_to_end {
        Some(false)
    } else if dist_to_end.abs() <= reach {
        Some(true)
    } else {
        None
    }
}

fn corner(right: bool, bottom: bool) -> ResizeHandle {
    match (right, bottom) {
        (false, false) => ResizeHandle::TopLeft,
        (true, false) => ResizeHandle::TopRight,
        (false, true) => ResizeHandle::BottomLeft,
        (true, true) => ResizeHandle::BottomRight,
    }
}

// Extend corner targets along the *existing* resize strip, not into content.
pub(super) fn along_edge(
    handle: ResizeHandle,
    frame: Rectangle<i32, Logical>,
    point: Point<f64, Logical>,
    reach: f64,
) -> ResizeHandle {
    if reach == 0.0 {
        return handle;
    }
    let local = point - frame.loc.to_f64();
    match handle {
        ResizeHandle::Left | ResizeHandle::Right => {
            nearer_side(local.y, f64::from(frame.size.h), reach).map_or(handle, |bottom| {
                corner(handle == ResizeHandle::Right, bottom)
            })
        }
        ResizeHandle::Top | ResizeHandle::Bottom => {
            nearer_side(local.x, f64::from(frame.size.w), reach).map_or(handle, |right| {
                corner(right, handle == ResizeHandle::Bottom)
            })
        }
        _ => handle,
    }
}

pub(super) struct OutsideHit {
    pub handle: ResizeHandle,
    pub distance_squared: f64,
    pub expires_at: Option<Duration>,
}

// Sample just inside the nearest edge (or corner), in logical screen space.
pub(super) fn edge_sample(
    frame: Rectangle<i32, Logical>,
    point: Point<f64, Logical>,
) -> Point<f64, Logical> {
    let frame = frame.to_f64();
    Point::from((
        point
            .x
            .clamp(frame.loc.x + 0.5, frame.loc.x + frame.size.w - 0.5),
        point
            .y
            .clamp(frame.loc.y + 0.5, frame.loc.y + frame.size.h - 0.5),
    ))
}

// Return a geometric candidate. The routing pass decides its priority.
pub(super) fn outside_handle(
    frame: Rectangle<i32, Logical>,
    point: Point<f64, Logical>,
    settings: halley_config::ResizeAssist,
    mut approach: Approach,
    original_band: f64,
) -> Option<OutsideHit> {
    if !settings.enabled || frame.size.w <= 0 || frame.size.h <= 0 || frame.to_f64().contains(point)
    {
        return None;
    }
    // Presentation and motion use the same global logical coordinates.
    let local = point - frame.loc.to_f64();
    approach.start = approach.start.map(|start| start - frame.loc.to_f64());
    let w = f64::from(frame.size.w);
    let h = f64::from(frame.size.h);
    let limit = f64::from(settings.velocity_px);
    let padding = f64::from(settings.outside_px);
    let dwell_bonus = if approach.dwelling {
        padding.min(MAX_DWELL_BONUS_PX)
    } else {
        0.0
    };
    let axis = |(p, tangent): (f64, f64),
                (size, length): (f64, f64),
                delta: f64,
                start: Option<(f64, f64)>|
     -> Option<(Option<bool>, f64)> {
        let (side, edge, distance, toward) = if p < 0.0 {
            (false, 0.0, -p, delta)
        } else if p >= size {
            (true, size, p - size, -delta)
        } else {
            return Some((None, 0.0));
        };
        // A little overshoot is okay if the last movement actually crossed
        // this edge; moving away without crossing does not get a boost.
        let crossed = start.is_some_and(|(start, start_tangent)| {
            if (side && start >= edge) || (!side && start < edge) {
                return false;
            }
            let t = (edge - start) / (p - start);
            let intercept = start_tangent + t * (tangent - start_tangent);
            (0.0..=length).contains(&intercept)
        });
        let boost = (if crossed {
            toward.abs()
        } else {
            toward.max(0.0)
        })
        .min(limit);
        let allowed = padding + boost.max(dwell_bonus);
        (allowed > 0.0 && distance <= allowed).then_some((Some(side), distance))
    };
    let (x, dx) = axis(
        (local.x, local.y),
        (w, h),
        approach.projected.x,
        approach.start.map(|p| (p.x, p.y)),
    )?;
    let (y, dy) = axis(
        (local.y, local.x),
        (h, w),
        approach.projected.y,
        approach.start.map(|p| (p.y, p.x)),
    )?;
    let reach = original_band.max(f64::from(settings.corner_px));
    let handle = match (x, y) {
        (Some(right), Some(bottom)) => corner(right, bottom),
        (Some(right), None) => match nearer_side(local.y, h, reach) {
            Some(bottom) => corner(right, bottom),
            None if right => ResizeHandle::Right,
            None => ResizeHandle::Left,
        },
        (None, Some(bottom)) => match nearer_side(local.x, w, reach) {
            Some(right) => corner(right, bottom),
            None if bottom => ResizeHandle::Bottom,
            None => ResizeHandle::Top,
        },
        (None, None) => return None,
    };
    let stationary_padding = padding + dwell_bonus;
    let boost_needed =
        dx > stationary_padding || dy > stationary_padding || stationary_padding == 0.0;
    Some(OutsideHit {
        handle,
        distance_squared: dx.mul_add(dx, dy * dy),
        expires_at: approach.expires_at.filter(|_| boost_needed),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn hit(point: (f64, f64), approach: Approach) -> Option<ResizeHandle> {
        outside_handle(
            Rectangle::new((3100, 600).into(), (200, 150).into()),
            (point.0 + 3000.0, point.1 + 500.0).into(),
            halley_config::ResizeAssist::default(),
            approach,
            3.0,
        )
        .map(|hit| hit.handle)
    }

    #[test]
    fn dwell_tolerates_small_jitter_but_not_slow_drift() {
        let mut motion = ResizeMotion::default();
        let start = (3310.0, 675.0);
        motion.record(start, start, at(10));
        assert_eq!(hit((310.0, 175.0), motion.approach(at(509), 500)), None);
        assert_eq!(
            hit((310.0, 175.0), motion.approach(at(510), 500)),
            Some(ResizeHandle::Right)
        );
        assert_eq!(
            hit((310.0, 260.0), motion.approach(at(510), 500)),
            Some(ResizeHandle::BottomRight)
        );
        let jitter = (3310.0, 676.5);
        motion.record(start, jitter, at(975));
        assert_eq!(hit((310.0, 176.5), motion.approach(at(1009), 1000)), None);
        assert_eq!(
            hit((310.0, 176.5), motion.approach(at(1010), 1000)),
            Some(ResizeHandle::Right)
        );
        assert_eq!(hit((310.0, 176.5), motion.approach(at(1010), 0)), None);
        motion.record(jitter, (3310.0, 677.5), at(1020));
        assert_eq!(hit((310.0, 177.5), motion.approach(at(1800), 1000)), None);
        assert_eq!(
            hit((310.0, 177.5), motion.approach(at(2020), 1000)),
            Some(ResizeHandle::Right)
        );
    }

    #[test]
    fn signed_approach_boosts_both_sides_but_parallel_and_away_do_not() {
        for (start, end, expected) in [
            ((3050.0, 675.0), (3090.0, 675.0), Some(ResizeHandle::Left)),
            ((3350.0, 675.0), (3310.0, 675.0), Some(ResizeHandle::Right)),
            ((3090.0, 645.0), (3090.0, 675.0), None),
            ((3095.0, 675.0), (3090.0, 675.0), None),
        ] {
            let mut motion = ResizeMotion::default();
            motion.record(start, start, at(1));
            motion.record(start, end, at(16));
            let local = (end.0 - 3000.0, end.1 - 500.0);
            assert_eq!(hit(local, motion.approach(at(40), 0)), expected);
            assert_eq!(hit(local, motion.approach(at(201), 0)), None);
        }
    }

    #[test]
    fn overshoot_requires_a_recent_edge_crossing() {
        let mut motion = ResizeMotion::default();
        let a = (3298.0, 675.0);
        let b = (3310.0, 675.0);
        motion.record(a, a, at(1));
        motion.record(a, b, at(16));
        assert_eq!(
            hit((310.0, 175.0), motion.approach(at(30), 0)),
            Some(ResizeHandle::Right)
        );
        motion.record(b, (3311.0, 675.0), at(31));
        assert_eq!(hit((311.0, 175.0), motion.approach(at(32), 0)), None);
    }

    #[test]
    fn crossing_a_side_extension_outside_the_frame_is_not_overshoot() {
        for (start, end, expected) in [
            ((3288.0, 580.0), (3310.0, 605.0), None),
            ((3288.0, 595.0), (3310.0, 620.0), Some(ResizeHandle::Right)),
            ((3320.0, 736.0), (3295.0, 760.0), None),
            ((3305.0, 736.0), (3280.0, 760.0), Some(ResizeHandle::Bottom)),
        ] {
            let mut motion = ResizeMotion::default();
            motion.record(start, start, at(1));
            motion.record(start, end, at(16));
            assert_eq!(
                hit((end.0 - 3000.0, end.1 - 500.0), motion.approach(at(30), 0)),
                expected,
                "{start:?} -> {end:?}",
            );
        }
    }

    #[test]
    fn outside_padding_and_tangential_corner_reach_are_independent() {
        let approach = Approach::default();
        assert_eq!(hit((304.0, 175.0), approach), Some(ResizeHandle::Right));
        assert_eq!(
            hit((304.0, 235.0), approach),
            Some(ResizeHandle::BottomRight)
        );
        assert_eq!(hit((308.0, 235.0), approach), None);
        assert_eq!(hit((295.0, 245.0), approach), None);
        let frame = Rectangle::new((100, 100).into(), (200, 150).into());
        assert_eq!(
            along_edge(ResizeHandle::Right, frame, (299.0, 235.0).into(), 18.0),
            ResizeHandle::BottomRight
        );
    }
}
