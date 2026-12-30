//! The targets of an aggro pass, by the cell they stand in.

use lyracore_shared::spatial::{cell_id_at, column_ranges, grid_cell_of_id, GRID_CELL_SIZE};

use super::{dist_sq, looks_yd, AggroTarget, Point, Sensor};
use crate::creatures::herd::Cell;

/// How far a creature can be from what [`Targets::near`] leaves out. The rest of a cell's width is for
/// a creature on a leg, whose row can name the cell it just left.
pub(super) const NEAR_YD: f32 = GRID_CELL_SIZE - 5.0;

pub(crate) struct Targets<'a> {
    all: &'a [AggroTarget],
    /// In order, each cell with the index of a target in it.
    by_cell: Vec<(Cell, u32)>,
}

fn cell_at((map, instance): (u32, u64), at: Point) -> Cell {
    (map, instance, cell_id_at(at.x, at.y))
}

impl<'a> Targets<'a> {
    pub(crate) fn new(all: &'a [AggroTarget]) -> Self {
        let cell = |p: &AggroTarget| cell_at((p.map_id, p.instance_id), p.at);
        let mut by_cell: Vec<_> = all.iter().map(cell).zip(0..).collect();
        by_cell.sort_unstable();
        Self { all, by_cell }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    fn in_cells_around(&self, (map, instance, cell): Cell) -> impl Iterator<Item = u32> + '_ {
        let (gx, gy) = grid_cell_of_id(cell);
        let columns = (gx - 1..=gx + 1).flat_map(move |gx| column_ranges(gx, gy - 1, gy + 1));
        columns
            .flat_map(move |cells| {
                let last = (map, instance, *cells.end());
                let first = self
                    .by_cell
                    .partition_point(|(cell, _)| *cell < (map, instance, *cells.start()));
                let there = self.by_cell[first..].iter();
                there.take_while(move |(cell, _)| *cell <= last)
            })
            .map(|(_, target)| *target)
    }

    /// The targets that the creature may notice, in their order.
    pub(super) fn of(&self, s: &Sensor) -> Vec<&'a AggroTarget> {
        match looks_yd(s.map_id, s.entry, s.guard_range) {
            None => self.all.iter().collect(),
            Some(_) => self.near(cell_at((s.map_id, s.instance_id), s.at)),
        }
    }

    /// Whether [`Self::near`] finds any target.
    pub(crate) fn any_near(&self, cell: Cell) -> bool {
        self.in_cells_around(cell).next().is_some()
    }

    /// All targets within [`NEAR_YD`] of a creature in `cell`, and some further ones, in their order.
    fn near(&self, cell: Cell) -> Vec<&'a AggroTarget> {
        let mut near: Vec<u32> = self.in_cells_around(cell).collect();
        near.sort_unstable();
        near.into_iter()
            .map(|target| &self.all[target as usize])
            .collect()
    }

    /// Whether a target is nearer to a creature at `at` than `reach`, which [`NEAR_YD`] limits.
    pub(crate) fn any_within(&self, place: (u32, u64), at: Point, reach: f32) -> bool {
        self.in_cells_around(cell_at(place, at))
            .any(|target| dist_sq(at, self.all[target as usize].at) < reach * reach)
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
            let near: Vec<u64> = (targets.near(cell_at((1, 0), at)).iter())
                .map(|p| p.guid)
                .collect();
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
