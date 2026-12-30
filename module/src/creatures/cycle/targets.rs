//! The targets of an aggro pass, by the cell they stand in.

use lyracore_shared::spatial::{cell_id_at, grid_cell_id, grid_cell_of_id, GRID_CELL_SIZE};
use rustc_hash::FxHashMap;

use super::{dist_sq, looks_yd, AggroTarget, Point, Sensor};
use crate::creatures::herd::Cell;

/// How far a creature can be from what [`Targets::near`] leaves out. The rest of a cell's width is for
/// a creature on a leg, whose row can name the cell it just left.
pub(super) const NEAR_YD: f32 = GRID_CELL_SIZE - 5.0;

pub(crate) struct Targets<'a> {
    all: &'a [AggroTarget],
    /// For each cell with a target in it or next to it, the first of `entries`.
    first: FxHashMap<Cell, u32>,
    /// A target, and the next entry of the same cell.
    entries: Vec<(u32, Option<u32>)>,
}

fn cell_at((map, instance): (u32, u64), at: Point) -> Cell {
    (map, instance, cell_id_at(at.x, at.y))
}

impl<'a> Targets<'a> {
    pub(crate) fn new(all: &'a [AggroTarget]) -> Self {
        let mut first = FxHashMap::with_capacity_and_hasher(all.len() * 9, Default::default());
        let mut entries = Vec::with_capacity(all.len() * 9);
        // The last target comes first, so that a cell has its targets in their order.
        for (target, p) in all.iter().enumerate().rev() {
            let (gx, gy) = grid_cell_of_id(cell_id_at(p.at.x, p.at.y));
            for (x, y) in (gx - 1..=gx + 1).flat_map(|x| (gy - 1..=gy + 1).map(move |y| (x, y))) {
                let cell = (p.map_id, p.instance_id, grid_cell_id(x, y));
                let next = first.insert(cell, entries.len() as u32);
                entries.push((target as u32, next));
            }
        }
        Self {
            all,
            first,
            entries,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// The targets that the creature may notice, in their order.
    pub(super) fn of(&self, s: &Sensor) -> Vec<&'a AggroTarget> {
        match looks_yd(s.map_id, s.entry, s.guard_range) {
            None => self.all.iter().collect(),
            Some(_) => self
                .near(cell_at((s.map_id, s.instance_id), s.at))
                .collect(),
        }
    }

    /// Whether [`Self::near`] finds any target.
    pub(crate) fn any_near(&self, cell: Cell) -> bool {
        self.first.contains_key(&cell)
    }

    /// All targets within [`NEAR_YD`] of a creature in `cell`, and some further ones, in their order.
    fn near(&self, cell: Cell) -> impl Iterator<Item = &'a AggroTarget> + '_ {
        let entry = |at: u32| self.entries[at as usize];
        std::iter::successors(
            self.first.get(&cell).map(|&at| entry(at)),
            move |&(_, next)| next.map(entry),
        )
        .map(|(target, _)| &self.all[target as usize])
    }

    /// Whether a target is nearer to a creature at `at` than `reach`, which [`NEAR_YD`] limits.
    pub(crate) fn any_within(&self, place: (u32, u64), at: Point, reach: f32) -> bool {
        self.near(cell_at(place, at))
            .any(|target| dist_sq(at, target.at) < reach * reach)
    }

    /// Asks each target, for the conformance build.
    pub(crate) fn count_within(&self, place: (u32, u64), at: Point, reach: f32) -> usize {
        let there = |p: &&AggroTarget| (p.map_id, p.instance_id) == place;
        let near = |p: &&AggroTarget| dist_sq(at, p.at) < reach * reach;
        self.all.iter().filter(there).filter(near).count()
    }
}

#[cfg(test)]
mod tests {
    use lyracore_shared::spatial::MAP_COORD_MAX;

    use super::*;

    fn target(guid: u64, x: f32, y: f32) -> AggroTarget {
        AggroTarget {
            is_player: true,
            guid,
            at: Point { x, y, z: 0. },
            level: 1,
            faction_template: 1,
            map_id: 1,
            instance_id: 0,
            dead: false,
            godmode: false,
            taxi_flying: false,
            contested: false,
            unit_flags: 0,
            stealth: None,
            moving: false,
            detected_range_mod: 0.,
            bounding_radius: 0.,
        }
    }

    #[test]
    fn no_target_within_reach_is_left_out_wherever_the_creature_stands_in_its_cell() {
        // One target every five yards, the later ones first.
        let all: Vec<_> = (0..1600u16)
            .map(|n| {
                let (x, y) = (f32::from(n % 40) * 5., f32::from(n / 40) * 5.);
                target(1600 - u64::from(n), x - 100., y - 100.)
            })
            .collect();
        let targets = Targets::new(&all);
        for (x, y) in [(0., 0.), (0.1, -0.1), (24.9, -25.1), (-49.9, 49.9)] {
            let at = Point { x, y, z: 0. };
            let near = targets.near(cell_at((1, 0), at));
            let near: Vec<u64> = near.map(|p| p.guid).collect();
            let order = all
                .iter()
                .map(|p| p.guid)
                .filter(|guid| near.contains(guid));
            assert_eq!(near, order.collect::<Vec<_>>());
            assert!(near.len() < 1000);
            for p in &all {
                assert!(dist_sq(at, p.at) >= NEAR_YD * NEAR_YD || near.contains(&p.guid));
            }
            assert!(targets.any_within((1, 0), at, 40.));
            assert!(!targets.any_within((1, 7), at, 40.), "another Instance");
        }
    }

    #[test]
    fn a_creature_gets_exactly_the_targets_of_the_nine_cells_around_it_in_their_order() {
        // On both sides of each edge of the cells at the end of the map, some at one place.
        let coords: Vec<f32> = (-3..=3i8)
            .flat_map(|edge| [-0.01, 0., 0.01, 25.].map(|off| (edge, off)))
            .map(|(edge, off)| MAP_COORD_MAX - f32::from(edge) * GRID_CELL_SIZE + off)
            .collect();
        let places: Vec<_> = (coords.iter())
            .flat_map(|&x| coords.iter().map(move |&y| (x, y)))
            .collect();
        let all: Vec<_> = (1..)
            .zip(places.iter().chain(places.iter().rev()))
            .map(|(guid, &(x, y))| AggroTarget {
                instance_id: guid % 2,
                ..target(guid, x, y)
            })
            .collect();
        let targets = Targets::new(&all);
        let cell_of = |p: &AggroTarget| grid_cell_of_id(cell_id_at(p.at.x, p.at.y));
        for (instance, &(x, y)) in (0..3).flat_map(|i| places.iter().map(move |p| (i, p))) {
            let at = Point { x, y, z: 0. };
            let cell = cell_at((1, instance), at);
            let (gx, gy) = grid_cell_of_id(cell.2);
            let around = all.iter().filter(|p| {
                let (px, py) = cell_of(p);
                p.instance_id == instance && gx.abs_diff(px) <= 1 && gy.abs_diff(py) <= 1
            });
            let around: Vec<u64> = around.map(|p| p.guid).collect();
            let near: Vec<u64> = targets.near(cell).map(|p| p.guid).collect();
            assert_eq!(near, around);
            assert_eq!(targets.any_near(cell), !around.is_empty());
            let within = targets.count_within((1, instance), at, 40.) > 0;
            assert_eq!(targets.any_within((1, instance), at, 40.), within);
        }
    }

    #[test]
    fn a_target_beyond_the_reach_is_near_only_by_its_cell() {
        let all = [target(1, 41., 0.)];
        let targets = Targets::new(&all);
        let at = Point {
            x: 0.,
            y: 0.,
            z: 0.,
        };
        assert!(targets.any_near(cell_at((1, 0), at)));
        assert!(!targets.any_within((1, 0), at, 40.));
        assert_eq!(targets.count_within((1, 0), at, 40.), 0);
        assert!(targets.any_within((1, 0), at, 42.));
        assert!(!Targets::new(&[]).any_near(cell_at((1, 0), at)));
    }
}
