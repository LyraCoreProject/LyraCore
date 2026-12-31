//! The random walks whose route was found clear when they began. While the navigation inputs stay the
//! same, only an object can come in their way.

use std::cell::RefCell;

use rustc_hash::FxHashMap;

use super::super::{LegInFlight, Point};

/// At most about 10 MB. Without their entry, the walks under way ask the full question.
const MOST: usize = 65_536;

struct Tested {
    began_micros: u64,
    from: Point,
    through: Vec<(f32, f32, f32)>,
}

thread_local! {
    /// The last such walk of each creature. A failed call leaves its own here, which matches no leg.
    static WALKS: RefCell<FxHashMap<u64, Tested>> = RefCell::default();
}

pub(super) fn began(guid: u64, began_micros: u64, from: Point, through: Vec<(f32, f32, f32)>) {
    let walk = Tested {
        began_micros,
        from,
        through,
    };
    WALKS.with_borrow_mut(|walks| {
        if walks.len() >= MOST {
            walks.clear();
        }
        walks.insert(guid, walk);
    });
}

fn holds(leg: &LegInFlight) -> bool {
    WALKS.with_borrow(|walks| {
        walks.get(&leg.guid).is_some_and(|walk| {
            walk.began_micros == leg.started_micros
                && walk.from == leg.start
                && walk.through == leg.waypoints
        })
    })
}

/// What to ask about the way ahead. The full question again could stop such a walk at nothing: asked
/// from the middle of a segment, a line along the corner of a blocked node can round to its other side.
pub(super) fn question<Q>(leg: &LegInFlight, objects: Q, everything: Q) -> Q {
    if holds(leg) {
        objects
    } else {
        everything
    }
}

pub(super) fn start_over() {
    WALKS.with_borrow_mut(FxHashMap::clear);
}

#[cfg(test)]
mod tests {
    use super::*;

    const FROM: Point = Point {
        x: 1.0,
        y: 2.0,
        z: 3.0,
    };
    const THROUGH: [(f32, f32, f32); 2] = [(4.0, 2.0, 3.0), (4.0, 6.0, 3.0)];

    fn walk(guid: u64) -> LegInFlight {
        began(guid, 1_000, FROM, THROUGH.to_vec());
        LegInFlight {
            guid,
            start: FROM,
            started_micros: 1_000,
            ..crate::creatures::cycle::drawn_heading_tests::path_leg(THROUGH.to_vec())
        }
    }

    #[test]
    fn only_the_leg_with_the_tested_route_counts() {
        let leg = walk(1);
        assert!(holds(&leg));
        let differs = |change: fn(&mut LegInFlight)| {
            let mut other = leg.clone();
            change(&mut other);
            !holds(&other)
        };
        assert!(differs(|leg| leg.guid = 2));
        assert!(differs(|leg| leg.start.x += 0.5));
        assert!(differs(|leg| leg.waypoints[0].1 += 0.5));
        assert!(differs(|leg| leg.waypoints.truncate(1)));
    }

    #[test]
    fn a_failed_call_leaves_no_claim_on_the_leg_that_goes_on() {
        let going_on = walk(1);
        began(1, 2_000, FROM, THROUGH.to_vec());
        assert!(!holds(&going_on));
    }

    #[test]
    fn a_patch_and_a_write_from_outside_drop_every_claim() {
        let leg = walk(1);
        crate::outside_writes::lyracore_forget();
        assert!(!holds(&leg));
    }

    type Place = (f32, f32, f32);

    /// Walkable ground but for the node beside the diagonal of [`a_diagonal`].
    fn on_the_grid(from: Place, to: Place) -> bool {
        use lyracore_shared::nav::{walk_set, walkable_prefix, NavCellData, WALK_BYTES};
        let mut walk = vec![0xff; WALK_BYTES];
        walk_set(&mut walk, 32, 27, false);
        let mut fetch = |cx, cy| {
            (cx, cy).eq(&(824, 483)).then(|| NavCellData {
                base_z: 0.0,
                walk: walk.clone(),
                obs: Vec::new(),
            })
        };
        walkable_prefix(&mut fetch, (from.0, from.1), (to.0, to.1)) == (to.0, to.1)
    }

    fn a_diagonal(guid: u64) -> LegInFlight {
        let z = 38.188972;
        let route = vec![
            (-10416.406, 953.38574, z),
            (-10417.447, 952.34375, z),
            (-10417.447, 950.26074, z),
            (-10416.193, 950.4584, z),
        ];
        LegInFlight {
            guid,
            start: Point {
                x: -10415.941,
                y: 953.1395,
                z,
            },
            dur_ms: 2_140,
            ..crate::creatures::cycle::drawn_heading_tests::path_leg(route)
        }
    }

    #[test]
    fn rounding_beside_a_blocked_node_does_not_stop_a_tested_walk() {
        let leg = a_diagonal(1);
        let start = (leg.start.x, leg.start.y, leg.start.z);
        let mut from = start;
        for &to in &leg.waypoints {
            assert!(on_the_grid(from, to), "the route was clear at {to:?}");
            from = to;
        }
        let blocked = |clear: fn(Place, Place) -> bool| {
            leg.first_blocked(1_000_000, leg.rendered_segment(1_000_000), clear)
        };
        assert!(blocked(on_the_grid).is_some(), "no rounding, no test");
        let no_object = |_, _| true;
        assert!(blocked(question(&leg, no_object, on_the_grid)).is_some());
        began(1, 0, leg.start, leg.waypoints.clone());
        assert!(blocked(question(&leg, no_object, on_the_grid)).is_none());
    }

    #[test]
    fn the_memory_has_a_bound() {
        for guid in 0..=MOST as u64 {
            began(guid, 1_000, FROM, THROUGH.to_vec());
        }
        assert_eq!(WALKS.with_borrow(FxHashMap::len), 1);
    }
}
