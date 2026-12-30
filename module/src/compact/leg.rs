//! A leg in one cache line.

use super::body::{Body, NONE};
use crate::creatures::spline_t;
use crate::CreatureSpline;

#[repr(C, align(64))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Leg {
    pub(crate) start_micros: u64,
    pub(crate) duration_ms: u32,
    pub(crate) id: u32,
    pub(crate) from: [f32; 3],
    pub(crate) to: [f32; 3],
    /// A circle around the whole leg.
    pub(crate) middle: (f32, f32),
    pub(crate) reach: f32,
    pub(crate) facing: f32,
    pub(crate) kinds: u32,
    /// The map and the Instance of its row. The leg does not move a unit that is elsewhere.
    pub(super) place: u32,
}

impl Leg {
    /// It has points between its ends, which only its row holds.
    pub(crate) const BENDS: u32 = 1;
    pub(crate) const RUNS: u32 = 1 << 1;
    pub(crate) const FLIES: u32 = 1 << 2;
    pub(crate) const FACES: u32 = 1 << 3;

    /// `None` for a leg that takes no time, because it does not move its unit.
    pub(super) fn of(row: &CreatureSpline) -> Option<Self> {
        if row.dur_ms == 0 {
            return None;
        }
        let points = row.path.as_ref().map_or(&[][..], |path| &path.points);
        let all = || {
            let ends = [(row.sx, row.sy), (row.dx, row.dy)];
            ends.into_iter()
                .chain(points.iter().map(|point| (point.x, point.y)))
        };
        let (mut low, mut high) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
        for (x, y) in all() {
            low = (low.0.min(x), low.1.min(y));
            high = (high.0.max(x), high.1.max(y));
        }
        let (x, y) = (low.0.midpoint(high.0), low.1.midpoint(high.1));
        let kind = |is: bool, kind: u32| if is { kind } else { 0 };
        Some(Self {
            start_micros: row.start_micros,
            duration_ms: row.dur_ms,
            id: row.spline_id,
            from: [row.sx, row.sy, row.sz],
            to: [row.dx, row.dy, row.dz],
            middle: (x, y),
            reach: all().fold(0f32, |reach, to| reach.max((to.0 - x).hypot(to.1 - y))),
            facing: row.facing_angle,
            kinds: kind(!points.is_empty(), Self::BENDS)
                | kind(row.run, Self::RUNS)
                | kind(row.flying, Self::FLIES)
                | kind(row.facing, Self::FACES),
            place: NONE,
        })
    }

    /// Where the leg has taken its unit. `None` when only the rows can tell.
    pub(crate) fn at(&self, unit: &Body, now_micros: u64) -> Option<(f32, f32)> {
        if self.kinds & Self::BENDS != 0 || self.place != unit.place {
            return None;
        }
        let t = spline_t(now_micros, self.start_micros, self.duration_ms);
        let [from, to] = [self.from, self.to];
        let [x, y, z] = if t >= 1. {
            to
        } else {
            std::array::from_fn(|at| from[at] + (to[at] - from[at]) * t)
        };
        (x.is_finite() && y.is_finite() && z.is_finite()).then_some((x, y))
    }
}
