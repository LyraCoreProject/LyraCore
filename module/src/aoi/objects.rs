//! What sight and traps ask of the GameObjects around a point, held per grid column between calls.
//! The table stays the record. Every write to a GameObject row names it here ([`changed`]).

use std::rc::Rc;

use spacetimedb::Timestamp;

use super::grants::{ColumnKey, Index};
use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Spot {
    pub(crate) guid: u64,
    pub(crate) entry: u32,
    cell: i64,
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) z: f32,
    pub(crate) despawned: bool,
}

impl From<&GameObject> for Spot {
    fn from(object: &GameObject) -> Self {
        Self {
            guid: object.guid,
            entry: object.template_entry,
            cell: object.cell,
            x: object.x,
            y: object.y,
            z: object.z,
            despawned: object.despawned,
        }
    }
}

thread_local! {
    static COLUMNS: RefCell<Index<ColumnKey, Vec<Spot>>> = RefCell::default();
}

pub(super) fn start_over() {
    COLUMNS.take();
}

pub(super) fn forget(now: Timestamp) {
    COLUMNS.with_borrow_mut(|columns| columns.clear(now));
}

pub(crate) fn changed(ctx: &ReducerContext, object: &GameObject) {
    let (column, _) = grid_cell_of_id(object.cell);
    let key = (object.map_id, object.instance_id, column);
    COLUMNS.with_borrow_mut(|columns| columns.changed(ctx.timestamp, key));
}

/// The objects of cells that lie in one column, cell by cell in the order of the index.
pub(crate) fn in_cells(
    ctx: &ReducerContext,
    (map, instance, cells): (u32, u64, RangeInclusive<i64>),
) -> impl Iterator<Item = Spot> {
    let (x, _) = grid_cell_of_id(*cells.start());
    let load = || {
        // Row -1 has the highest id of a column.
        let column = grid_cell_id(x, 0)..=grid_cell_id(x, -1);
        let rows = ctx
            .db
            .game_gameobject()
            .by_cell()
            .filter((map, instance, column));
        let mut spots: Vec<Spot> = rows.map(|row| (&row).into()).collect();
        // The rows that this call wrote come first, whatever their cell is.
        spots.sort_by_key(|spot| spot.cell);
        spots
    };
    let column: Rc<Vec<Spot>> = COLUMNS
        .with_borrow_mut(|columns| columns.read(ctx.timestamp, (map, instance, x), load, Vec::len));
    let low = column.partition_point(|spot| spot.cell < *cells.start());
    let high = column.partition_point(|spot| spot.cell <= *cells.end());
    (low..high).map(move |at| column[at])
}
