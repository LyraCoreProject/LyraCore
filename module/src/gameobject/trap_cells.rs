//! The traps that could start for a body in a cell, held until a write to their rows.

use std::cell::RefCell;

use lyracore_shared::spatial::GRID_CELL_SIZE;
use lyracore_shared::spatial::{cell_center, cell_id_at, grid_cell_id, grid_cell_of_id};
use rustc_hash::FxHashMap;
use spacetimedb::{ReducerContext, Table};

use super::environment::OBJECT_RADIUS;
use super::environment::{dedicated, proximity_radius, proximity_trap, within_radius};
use super::wide::{self, game_wide_trap, NEAR_RADIUS};
use super::{
    banded_local_id, game_gameobject, game_gameobject_query, game_gameobject_template,
    game_gameobject_trap, GameObject, HUNTER_TRAP_BAND,
};
use crate::aoi::objects::in_cell;
use crate::outside_writes::Watched;

/// A larger body gets no `false`.
const MOST_REACH_YD: f32 = 9.;
/// The largest body and the trap itself, and a yard for rounding.
const PADDING_YD: f32 = OBJECT_RADIUS + MOST_REACH_YD + 1.;

/// Map, Instance and cell.
type Cell = (u32, u64, i64);

/// A body that does not touch this starts no trap. The full search decides about one that does.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Disc {
    guid: u64,
    x: f32,
    y: f32,
    radius: f32,
}

impl Disc {
    /// For a wide trap, whose rows name only the cell that it stands in.
    const EVERYWHERE: Self = Self {
        guid: 0,
        x: 0.,
        y: 0.,
        radius: f32::INFINITY,
    };

    fn touches(&self, x: f32, y: f32, reach: f32) -> bool {
        let delta = [x - self.x, y - self.y, 0.];
        within_radius(delta, self.radius, OBJECT_RADIUS + reach)
    }

    /// Whether it could start for some body in the cell.
    fn touches_cell(&self, cell: i64) -> bool {
        let (x, y) = cell_center(cell);
        let outside = |from: f32, to: f32| ((from - to).abs() - GRID_CELL_SIZE / 2.).max(0.);
        let delta = [outside(self.x, x), outside(self.y, y), 0.];
        within_radius(delta, self.radius, PADDING_YD)
    }
}

#[derive(Default)]
struct TrapCells {
    watched: Watched,
    cells: FxHashMap<Cell, Box<[Disc]>>,
}

thread_local! {
    static HELD: RefCell<TrapCells> = RefCell::default();
}

/// `false` is certain, except for Hunter Traps: only their timer starts them. `reach` is a radius.
pub(crate) fn trap_may_start_near(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    x: f32,
    y: f32,
    reach: f32,
) -> bool {
    HELD.with_borrow_mut(|held| {
        if held.watched.register(|| watch(ctx)) {
            held.cells.clear();
        }
        if !held.watched.holds() || reach > MOST_REACH_YD {
            return true;
        }
        let cell = (map, instance, cell_id_at(x, y));
        let read = || traps_for(ctx, cell);
        let traps = held.cells.entry(cell).or_insert_with(read);
        crate::pass::audit("the traps of a cell", || traps.clone(), read);
        traps.iter().any(|trap| trap.touches(x, y, reach))
    })
}

/// The cells from which a trap that is not wide can reach into this one.
fn around((map, instance, cell): Cell) -> impl Iterator<Item = Cell> {
    const { assert!(NEAR_RADIUS as f32 + PADDING_YD <= GRID_CELL_SIZE) };
    let (gx, gy) = grid_cell_of_id(cell);
    (gx - 1..=gx + 1)
        .flat_map(move |gx| (gy - 1..=gy + 1).map(move |gy| (map, instance, grid_cell_id(gx, gy))))
}

fn traps_for(ctx: &ReducerContext, cell: Cell) -> Box<[Disc]> {
    let (map, instance, at) = cell;
    if wide::reaches_cell(ctx, map, instance, at, PADDING_YD) {
        return Box::new([Disc::EVERYWHERE]);
    }
    let near = around(cell).flat_map(|(map, instance, at)| in_cell(ctx, map, instance, at));
    let mut traps: Vec<Disc> = near
        .filter(|spot| !spot.despawned && !dedicated(map, spot.entry))
        .filter(|spot| banded_local_id(HUNTER_TRAP_BAND, spot.guid).is_none())
        .filter_map(|spot| {
            let radius = proximity_radius(spot.entry, proximity_trap(ctx, spot.entry)?.radius);
            Some(Disc {
                guid: spot.guid,
                x: spot.x,
                y: spot.y,
                radius,
            })
        })
        .filter(|trap| trap.touches_cell(at))
        .collect();
    traps.sort_unstable_by_key(|trap| trap.guid);
    traps.into()
}

fn watch(ctx: &ReducerContext) -> bool {
    let db = &ctx.db;
    db.game_gameobject().on_write(object_written)
        && db.game_wide_trap().on_write(|_, _| start_over())
        && db.game_gameobject_template().on_write(|_, _| start_over())
        && db.game_gameobject_query().on_write(|_, _| start_over())
        && db.game_gameobject_trap().on_write(|_, _| start_over())
}

fn start_over() {
    HELD.with_borrow_mut(|held| held.cells.clear());
}

fn object_written(before: Option<&GameObject>, after: Option<&GameObject>) {
    HELD.with_borrow_mut(|held| {
        let written = before.into_iter().chain(after);
        held.forget(written.map(|object| (object.map_id, object.instance_id, object.cell)));
    });
}

impl TrapCells {
    /// An undone call and a clear name no cell.
    fn forget(&mut self, written: impl Iterator<Item = Cell>) {
        let mut written = written.peekable();
        if written.peek().is_none() {
            self.cells.clear();
        }
        for cell in written.flat_map(around) {
            if self.cells.is_empty() {
                return;
            }
            self.cells.remove(&cell);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trap(x: f32, y: f32, radius: f32) -> Disc {
        Disc {
            guid: 1,
            x,
            y,
            radius,
        }
    }

    #[test]
    fn every_place_where_a_trap_starts_lies_in_a_cell_that_lists_it() {
        // Around a corner of four cells, next to edges and far from the middle of the map.
        for (x, y) in [(16.0, 16.0), (17.0, -33.4), (-8_917.3, 416.65), (3.3, 0.1)] {
            for radius in [1., 2.5, 5., NEAR_RADIUS as f32] {
                let trap = trap(x, y, radius);
                let home = (0, 0, cell_id_at(x, y));
                for degree in 0..360 {
                    let (sin, cos) = (degree as f32).to_radians().sin_cos();
                    let far = radius + OBJECT_RADIUS + MOST_REACH_YD - 0.01;
                    let (x, y) = (x + far * cos, y + far * sin);
                    let cell = cell_id_at(x, y);
                    assert!(trap.touches(x, y, MOST_REACH_YD));
                    assert!(trap.touches_cell(cell), "{trap:?} at {x} {y}");
                    assert!(around(home).any(|(.., near)| near == cell));
                }
            }
        }
    }

    #[test]
    fn a_trap_starts_at_its_radius_from_the_edge_of_the_body() {
        let trap = trap(100., 100., 5.);
        assert!(trap.touches(105.8, 100., 0.5));
        assert!(!trap.touches(105.9, 100., 0.5));
        assert!(!self::trap(100., 100., 0.).touches(100., 100., 0.5));
        assert!(Disc::EVERYWHERE.touches(-12_000., 9_000., 0.));
    }

    #[test]
    fn a_written_object_ends_the_lists_that_can_name_it_and_no_others() {
        let cell = |gx, gy| (0, 0, grid_cell_id(gx, gy));
        let lists = || TrapCells {
            cells: [
                cell(10, 10),
                cell(11, 9),
                cell(12, 10),
                (1, 0, cell(10, 10).2),
            ]
            .into_iter()
            .map(|cell| (cell, Box::default()))
            .collect(),
            ..TrapCells::default()
        };
        let mut held = lists();
        held.forget([cell(10, 10)].into_iter());
        let mut left: Vec<Cell> = held.cells.into_keys().collect();
        left.sort_unstable();
        assert_eq!(left, [cell(12, 10), (1, 0, cell(10, 10).2)]);
        let mut held = lists();
        held.forget([cell(40, 40), cell(12, 10)].into_iter());
        assert!(!held.cells.contains_key(&cell(11, 9)));
        assert!(held.cells.contains_key(&cell(10, 10)));
        held.forget(std::iter::empty());
        assert!(held.cells.is_empty());
    }
}
