//! Why it is exact to leave pairs out: docs/architecture.md#passes-of-a-walking-viewer.

use std::cell::Cell;

use super::held::Footprint;
use super::objects::Spot;
use super::*;
use crate::compact::lanes::Edges;

/// Keeps rounding from deciding a pair.
const SURE_YD: f32 = 0.1;
/// With a unit up to [`WIDE_YD`], a scan still covers all that was in sight before the step.
const LONGEST_YD: f32 = 20.;
pub(super) const WIDE_YD: f32 = 16.;

/// The number of a unit that its own pass tested against every viewer.
pub(crate) const TESTED: u32 = 0;
/// A Shard that ran for weeks starts to count again. No call has so many scans and writes left.
const LAST: u32 = u32::MAX - (1 << 28);

thread_local! {
    static CLOCK: Cell<u32> = const { Cell::new(TESTED) };
}

/// Numbers a scan, or a change. What a scan reads anew gets its number.
pub(crate) fn tick() -> u32 {
    CLOCK.set(CLOCK.get() + 1);
    CLOCK.get()
}

pub(crate) fn now() -> u32 {
    CLOCK.get()
}

/// Counts from the start again when the numbers run out. No older number means anything then.
pub(crate) fn start_over_at_the_end() -> bool {
    let ends = now() > LAST;
    if ends {
        CLOCK.set(TESTED);
        grants::forget_passes();
    }
    ends
}

/// How a pass ended for a viewer that stands and looks from its own body.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Settled {
    pub(super) eye: (f32, f32),
    pub(super) radius: f32,
    pub(super) clock: u32,
    /// The revision of the world masks while there are none.
    pub(super) unmasked: Option<u64>,
    /// The revision of the Transports of each map.
    pub(super) transports: Option<u64>,
}

/// The way of a viewer since the pass that settled its Grants.
pub(super) struct Step {
    last: Settled,
    eye: (f32, f32),
    map: u32,
    keeps_transports: bool,
    /// Nearer than the first distance a pair holds a Grant, and beyond the second it holds none.
    units: [f32; 2],
    objects: Option<[f32; 2]>,
}

/// The distances up to which every pair holds a Grant and from which none does.
fn sure(map: u32, range: fn(u32, f32, bool) -> f32, radii: f32) -> [f32; 2] {
    [(false, -SURE_YD), (true, SURE_YD)].map(|(held, margin)| range(map, 0., held) + radii + margin)
}

impl Step {
    pub(super) fn new(last: Settled, now: Settled, map: u32) -> Option<Self> {
        let step = Self {
            last,
            eye: now.eye,
            map,
            keeps_transports: last.transports.is_some() && last.transports == now.transports,
            units: sure(map, |map, _, held| creature_range(map, 0, held), now.radius),
            objects: (last.unmasked.is_some() && last.unmasked == now.unmasked)
                .then(|| sure(map, object_range, now.radius + OBJECT_RADIUS)),
        };
        let same_body = last.radius == now.radius && now.radius <= WIDE_YD;
        (same_body && step.length() <= LONGEST_YD).then_some(step)
    }

    pub(super) fn length(&self) -> f32 {
        let (from, to) = (self.last.eye, self.eye);
        (to.0 - from.0).hypot(to.1 - from.1)
    }

    /// Whether the last pass saw the same Transports.
    pub(super) fn keeps_transports(&self) -> bool {
        self.keeps_transports
    }

    /// For the units and for the objects in the lanes of the compact world.
    pub(super) fn edges(&self) -> [Edges; 2] {
        let edges = |[near, far]: [f32; 2]| Edges {
            from: self.last.eye,
            to: self.eye,
            near,
            far,
            since: self.last.clock,
        };
        // An object has its radius in its lane.
        let objects = sure(self.map, object_range, self.last.radius);
        let near = if self.objects.is_some() {
            objects[0]
        } else {
            f32::NEG_INFINITY
        };
        [edges(self.units), edges([near, objects[1]])]
    }

    /// Whether everything within `reach` of a point is in range, or out of range, at both ends.
    fn side(&self, (x, y): (f32, f32), reach: f32, [near, far]: [f32; 2]) -> Option<bool> {
        let [from, to] = [self.last.eye, self.eye].map(|eye| (eye.0 - x, eye.1 - y));
        let both = |test: fn(f32, f32) -> bool, limit: f32| {
            [from, to]
                .iter()
                .all(|(dx, dy)| test(dx * dx + dy * dy, limit * limit))
        };
        if near > reach && both(|away, limit| away < limit, near - reach) {
            return Some(true);
        }
        both(|away, limit| away > limit, far + reach).then_some(false)
    }

    /// Whether the pair with a unit that changed last at `changed` stays as it is.
    pub(super) fn settles_unit(&self, unit: &Footprint, changed: u32) -> bool {
        if changed > self.last.clock || unit.far {
            return false;
        }
        let limits = self.units.map(|limit| limit + unit.radius);
        let side = self.side((unit.x, unit.y), 0., limits);
        if let Some((x, y, reach)) = unit.leg {
            if self.side((x, y), reach, limits) != side {
                return false;
            }
        }
        side.is_some_and(|inside| !inside || unit.open)
    }

    pub(super) fn settles_object(&self, object: &Spot, read_at: u32) -> bool {
        read_at <= self.last.clock
            && object.open
            && self
                .objects
                .is_some_and(|limits| self.side((object.x, object.y), 0., limits).is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLOCK: u32 = 9;
    const RADIUS: f32 = 0.4;

    fn settled(x: f32) -> Settled {
        Settled {
            eye: (x, 0.),
            radius: RADIUS,
            clock: CLOCK,
            unmasked: Some(3),
            transports: Some(4),
        }
    }

    fn step(from: f32, to: f32) -> Step {
        Step::new(settled(from), settled(to), 0).expect("a short step")
    }

    fn unit(x: f32) -> Footprint {
        Footprint {
            x,
            radius: RADIUS,
            ..Footprint::default()
        }
    }

    fn object(x: f32) -> Spot {
        Spot {
            x,
            open: true,
            ..Spot::default()
        }
    }

    /// Range alone decides at 100 yards, and at 101 for a held unit, plus both bodies.
    #[test]
    fn a_step_settles_a_unit_that_is_on_one_side_of_both_ranges_at_both_ends() {
        let settles = |from, to| {
            let open = Footprint {
                open: true,
                ..unit(0.)
            };
            step(from, to).settles_unit(&open, CLOCK)
        };
        assert!(settles(90., 100.6));
        assert!(!settles(90., 100.75));
        assert!(!settles(100.75, 90.));
        assert!(!settles(101.8, 103.));
        assert!(settles(102., 103.));
        assert!(!settles(99., 103.));
    }

    #[test]
    fn a_step_settles_a_leg_only_as_a_whole() {
        let settles = |reach| {
            let walking = Footprint {
                open: true,
                leg: Some((10., 0., reach)),
                ..unit(0.)
            };
            step(5., 0.).settles_unit(&walking, CLOCK)
        };
        assert!(settles(80.));
        assert!(!settles(95.));
    }

    #[test]
    fn a_step_never_settles_a_unit_that_changed_or_has_a_range_of_its_own() {
        let near = Footprint {
            open: true,
            ..unit(0.)
        };
        assert!(step(0., 5.).settles_unit(&near, TESTED));
        assert!(!step(0., 5.).settles_unit(&near, CLOCK + 1));
        let far = Footprint { far: true, ..near };
        assert!(!step(0., 5.).settles_unit(&far, CLOCK));
    }

    #[test]
    fn a_step_settles_a_unit_that_can_hide_only_out_of_range() {
        assert!(!step(0., 5.).settles_unit(&unit(0.), CLOCK));
        assert!(step(150., 155.).settles_unit(&unit(0.), CLOCK));
    }

    #[test]
    fn a_step_settles_an_object_until_it_or_the_world_masks_change() {
        assert!(step(0., 5.).settles_object(&object(0.), CLOCK));
        assert!(step(112., 115.).settles_object(&object(0.), CLOCK));
        assert!(!step(105., 107.).settles_object(&object(0.), CLOCK));
        assert!(!step(0., 5.).settles_object(&object(0.), CLOCK + 1));
        let hidden = Spot {
            open: false,
            ..object(0.)
        };
        assert!(!step(0., 5.).settles_object(&hidden, CLOCK));
        for (before, after) in [(Some(3), Some(4)), (None, None)] {
            let [last, now] = [before, after].map(|unmasked| Settled {
                unmasked,
                ..settled(0.)
            });
            let step = Step::new(last, now, 0).unwrap();
            assert!(!step.settles_object(&object(0.), CLOCK));
        }
    }

    #[test]
    fn a_large_body_takes_no_step() {
        let step = |radius| {
            let [last, now] = [0., 5.].map(|x| Settled {
                radius,
                ..settled(x)
            });
            Step::new(last, now, 0)
        };
        assert!(step(WIDE_YD).is_some());
        assert!(step(WIDE_YD + 1.).is_none());
    }

    #[test]
    fn a_step_keeps_the_transports_until_one_of_them_changes() {
        let keeps = |before, after| {
            let [last, now] = [before, after].map(|transports| Settled {
                transports,
                ..settled(0.)
            });
            Step::new(last, now, 0).unwrap().keeps_transports()
        };
        assert!(keeps(Some(4), Some(4)));
        assert!(!keeps(Some(4), Some(5)));
        assert!(!keeps(None, None));
    }

    #[test]
    fn a_scan_that_only_names_what_is_gone_is_not_empty() {
        let mut around = crate::aoi::around::Around::default();
        assert!(around.is_empty());
        around.gone.push((crate::aoi::CORPSE, 7));
        assert!(!around.is_empty());
    }

    #[test]
    fn a_leap_and_a_body_of_another_size_are_no_step() {
        assert!(Step::new(settled(0.), settled(20.), 0).is_some());
        assert!(Step::new(settled(0.), settled(20.1), 0).is_none());
        let grown = Settled {
            radius: 2.,
            ..settled(5.)
        };
        assert!(Step::new(settled(0.), grown, 0).is_none());
    }
}
