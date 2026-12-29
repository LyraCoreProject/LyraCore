//! What sight and traps ask of the GameObjects around a point, held per block of cells between calls.
//! The table stays the record. Every write to a GameObject row names it here ([`changed`]).

use std::rc::Rc;

use spacetimedb::Timestamp;

use super::blocks::{block_of, columns_of, BlockKey, Cells};
use super::grants::Index;
use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Spot {
    pub(crate) guid: u64,
    pub(crate) entry: u32,
    /// The cell in its block.
    cell: u8,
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
            cell: block_of(object.map_id, object.instance_id, object.cell).1,
            x: object.x,
            y: object.y,
            z: object.z,
            despawned: object.despawned,
        }
    }
}

thread_local! {
    static BLOCKS: RefCell<Index<BlockKey, Vec<Spot>>> = RefCell::default();
}

pub(super) fn start_over() {
    BLOCKS.take();
}

pub(super) fn forget(now: Timestamp) {
    BLOCKS.with_borrow_mut(|blocks| blocks.clear(now));
}

pub(crate) fn changed(ctx: &ReducerContext, object: &GameObject) {
    let (key, _) = block_of(object.map_id, object.instance_id, object.cell);
    BLOCKS.with_borrow_mut(|blocks| blocks.changed(ctx.timestamp, key));
}

/// The objects of a block, cell by cell in the order of the index.
fn spots(ctx: &ReducerContext, key: BlockKey) -> Rc<Vec<Spot>> {
    let (map, instance, block) = key;
    let load = || {
        let table = ctx.db.game_gameobject();
        let columns = columns_of(block);
        let rows = columns.flat_map(|cells| table.by_cell().filter((map, instance, cells)));
        let mut spots: Vec<Spot> = rows.map(|row| (&row).into()).collect();
        // The rows that this call wrote come first in a column, whatever their cell is.
        spots.sort_by_key(|spot| spot.cell);
        spots
    };
    BLOCKS.with_borrow_mut(|blocks| blocks.read(ctx.timestamp, key, load, Vec::len))
}

pub(super) fn in_block(
    ctx: &ReducerContext,
    key: BlockKey,
    cells: Cells,
) -> impl Iterator<Item = Spot> {
    let spots = spots(ctx, key);
    (0..spots.len())
        .map(move |at| spots[at])
        .filter(move |spot| cells.hold(spot.cell))
}

pub(crate) fn in_cell(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    cell: i64,
) -> impl Iterator<Item = Spot> {
    let (key, number) = block_of(map, instance, cell);
    let spots = spots(ctx, key);
    let first = spots.partition_point(|spot| spot.cell < number);
    (first..spots.len())
        .map(move |at| spots[at])
        .take_while(move |spot| spot.cell == number)
}
