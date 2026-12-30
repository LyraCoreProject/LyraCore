//! What sight and traps ask of the GameObjects around a point, held per block of cells between calls.
//! The table stays the record. Every write to a GameObject row names it here ([`changed`]).

use std::rc::Rc;

use spacetimedb::Timestamp;

use super::blocks::{block_of, columns_of, BlockKey, Cells};
use super::grants::Index;
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Spot {
    pub(crate) guid: u64,
    pub(crate) entry: u32,
    /// The cell in its block.
    pub(super) cell: u8,
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) z: f32,
    pub(crate) despawned: bool,
    /// Range alone decides who sees the object, while no world mask exists.
    pub(crate) open: bool,
}

impl Spot {
    pub(crate) fn of(ctx: &ReducerContext, object: &GameObject) -> Self {
        Self {
            guid: object.guid,
            entry: object.template_entry,
            cell: block_of(object.map_id, object.instance_id, object.cell).1,
            x: object.x,
            y: object.y,
            z: object.z,
            despawned: object.despawned,
            open: !crate::hunter_trap::may_hide(ctx, object.guid, object.template_entry),
        }
    }
}

#[derive(Debug)]
struct Block {
    /// The number of the scan that read the block.
    read_at: u32,
    spots: Vec<Spot>,
}

impl PartialEq for Block {
    fn eq(&self, other: &Self) -> bool {
        self.spots == other.spots
    }
}

thread_local! {
    static BLOCKS: RefCell<Index<BlockKey, Block>> = RefCell::default();
}

pub(super) fn start_over() {
    BLOCKS.take();
}

pub(super) fn forget(now: Timestamp) {
    BLOCKS.with_borrow_mut(|blocks| blocks.clear(now));
}

pub(crate) fn changed(ctx: &ReducerContext, object: &GameObject) {
    crate::compact::object_written(object.guid);
    let (key, _) = block_of(object.map_id, object.instance_id, object.cell);
    BLOCKS.with_borrow_mut(|blocks| blocks.changed(ctx.timestamp, key));
}

/// The objects of a block, cell by cell in the order of the index.
fn block(ctx: &ReducerContext, key: BlockKey) -> Rc<Block> {
    let (map, instance, block) = key;
    let load = || {
        let table = ctx.db.game_gameobject();
        let columns = columns_of(block);
        let rows = columns.flat_map(|cells| table.by_cell().filter((map, instance, cells)));
        let mut spots: Vec<Spot> = rows.map(|row| Spot::of(ctx, &row)).collect();
        // The rows that this call wrote come first in a column, whatever their cell is.
        spots.sort_by_key(|spot| spot.cell);
        Block {
            read_at: passes::tick(),
            spots,
        }
    };
    BLOCKS
        .with_borrow_mut(|blocks| blocks.read(ctx.timestamp, key, load, |block| block.spots.len()))
}

/// The objects in some cells of a block, and the number of the scan that read the block.
pub(super) fn in_block(
    ctx: &ReducerContext,
    key: BlockKey,
    cells: Cells,
) -> (u32, impl Iterator<Item = Spot>) {
    let block = block(ctx, key);
    let read_at = block.read_at;
    let spots = (0..block.spots.len()).map(move |at| block.spots[at]);
    (read_at, spots.filter(move |spot| cells.hold(spot.cell)))
}

pub(crate) fn in_cell(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    cell: i64,
) -> impl Iterator<Item = Spot> {
    let (key, number) = block_of(map, instance, cell);
    let block = block(ctx, key);
    let first = block.spots.partition_point(|spot| spot.cell < number);
    (first..block.spots.len())
        .map(move |at| block.spots[at])
        .take_while(move |spot| spot.cell == number)
}
