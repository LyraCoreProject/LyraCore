//! Decoded static geometry, held in Module memory between calls. The tables stay the record. An
//! active generation never changes, and a write to any of its tables empties this memory.

use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use rustc_hash::FxHashMap;

use super::*;
use crate::outside_writes::Derived;

/// Cells that no ray used for a while leave the memory, so it can hold twice this much.
const RECENT_BYTES: usize = 64 * 1024 * 1024;

/// Sight rays to hold, at about 50 bytes each. One more empties the list.
const SIGHTS: usize = 8 * 1024;

/// The generation and the cell key.
type CellId = (u64, u64);

/// The map and the bits of both ends.
type Segment = (u32, [u32; 3], [u32; 3]);

pub(super) struct Cell {
    id: CellId,
    indoor: OnceCell<bool>,
    liquid: OnceCell<bool>,
    triangles: OnceCell<Option<Triangles>>,
    /// The [`vertical_reach`] of each triangle.
    reach: OnceCell<Vec<[u8; 2]>>,
    columns: RefCell<BTreeMap<Column, Triangles>>,
}

#[derive(Default)]
struct Geometry {
    active: BTreeMap<u32, Option<u64>>,
    recent: FxHashMap<CellId, Rc<Cell>>,
    earlier: FxHashMap<CellId, Rc<Cell>>,
    recent_bytes: usize,
    sights: FxHashMap<Segment, Option<[f32; 3]>>,
}

thread_local! {
    static GEOMETRY: RefCell<Derived<Geometry>> = RefCell::default();
}

fn geometry<T>(ctx: &ReducerContext, read: impl FnOnce(&mut Geometry) -> T) -> T {
    let revision = [
        ctx.db.game_vmap_generation().revision(),
        ctx.db.game_vmap_generation_chunk().revision(),
        ctx.db.game_vmap_indoor_cell().revision(),
        ctx.db.game_vmap_liquid_cell().revision(),
    ];
    // Without revisions, geometry lasts for one query, which writes none.
    let revision = revision.into_iter().sum::<Option<u64>>();
    let revision = revision.or_else(|| {
        let querying = LAST_AREA.with_borrow(Option::is_some);
        querying.then(|| QUERIES.get())
    });
    GEOMETRY.with_borrow_mut(|held| read(held.at(revision)))
}

pub(super) fn active_generation(ctx: &ReducerContext, map_id: u32) -> Option<u64> {
    let load = || {
        let generations = ctx.db.game_vmap_generation();
        let mut active = generations.by_map_state().filter((map_id, ACTIVE));
        active.next().map(|generation| generation.id)
    };
    let id = geometry(ctx, |held| *held.active.entry(map_id).or_insert_with(load));
    crate::pass::audit("active vmap generation", || id, load);
    id
}

/// What a sight ray hits. Units that stand still look at each other along the same ray in each round.
pub(super) fn sight(
    ctx: &ReducerContext,
    map_id: u32,
    a: [f32; 3],
    b: [f32; 3],
) -> Option<[f32; 3]> {
    let segment = (map_id, a.map(f32::to_bits), b.map(f32::to_bits));
    let load = || cast_ray(&mut fetcher(ctx, map_id), a, b, RayFlavor::Los);
    let held = geometry(ctx, |held| held.sights.get(&segment).copied());
    let hit = held.unwrap_or_else(load);
    if held.is_none() {
        geometry(ctx, |held| {
            if held.sights.len() == SIGHTS {
                held.sights.clear();
            }
            held.sights.insert(segment, hit);
        });
    }
    crate::pass::audit("a sight ray", || hit, load);
    hit
}

pub(super) fn cell(ctx: &ReducerContext, generation_id: u64, key: u64) -> Rc<Cell> {
    geometry(ctx, |held| held.cell((generation_id, key)))
}

impl Geometry {
    fn cell(&mut self, id: CellId) -> Rc<Cell> {
        if let Some(cell) = self.recent.get(&id) {
            return cell.clone();
        }
        let cell = self
            .earlier
            .remove(&id)
            .unwrap_or_else(|| Rc::new(Cell::new(id)));
        self.grew(cell.bytes());
        self.recent.insert(id, cell.clone());
        cell
    }

    fn grew(&mut self, bytes: usize) {
        self.recent_bytes += bytes;
        if self.recent_bytes > RECENT_BYTES {
            self.recent_bytes = 0;
            self.earlier = std::mem::take(&mut self.recent);
        }
    }
}

impl Cell {
    fn new(id: CellId) -> Self {
        Self {
            id,
            indoor: OnceCell::new(),
            liquid: OnceCell::new(),
            triangles: OnceCell::new(),
            reach: OnceCell::new(),
            columns: RefCell::default(),
        }
    }

    fn bytes(&self) -> usize {
        let columns = self.columns.borrow();
        let whole = self.triangles.get().and_then(Option::as_ref);
        let lists = whole.into_iter().chain(columns.values());
        size_of::<Self>() + lists.map(|list| size_of_val(&**list)).sum::<usize>()
    }

    pub(super) fn has_indoor(&self, ctx: &ReducerContext) -> bool {
        let cells = ctx.db.game_vmap_indoor_cell();
        let load = || cells.by_generation_cell().filter(self.id).next().is_some();
        let indoor = *self.indoor.get_or_init(load);
        crate::pass::audit("indoor cell", || indoor, load);
        indoor
    }

    pub(super) fn has_liquid(&self, ctx: &ReducerContext) -> bool {
        let cells = ctx.db.game_vmap_liquid_cell();
        let load = || cells.by_generation_cell().filter(self.id).next().is_some();
        let liquid = *self.liquid.get_or_init(load);
        crate::pass::audit("liquid cell", || liquid, load);
        liquid
    }

    fn load(&self, ctx: &ReducerContext) -> Option<Triangles> {
        let (generation_id, key) = self.id;
        let chunks = ctx.db.game_vmap_generation_chunk();
        let mut triangles = None;
        for row in chunks.by_generation_cell().filter(self.id) {
            let triangles = triangles.get_or_insert_with(Vec::new);
            match decode(&row.blob) {
                Ok(mut more) => triangles.append(&mut more),
                Err(err) => spacetimedb::log::error!(
                    "vmap generation {generation_id} chunk {key} does not decode: {err:?}"
                ),
            }
        }
        triangles.map(Triangles::from)
    }

    /// `None` where the generation has no chunk.
    pub(super) fn triangles(&self, ctx: &ReducerContext) -> Option<Triangles> {
        if self.triangles.get().is_none() {
            let loaded = self.load(ctx);
            let bytes = loaded.as_deref().map_or(0, size_of_val);
            self.triangles.get_or_init(|| loaded);
            geometry(ctx, |held| held.grew(bytes));
        }
        let held = self.triangles.get().cloned().flatten();
        crate::pass::audit("vmap cell", || held.clone(), || self.load(ctx));
        held
    }

    /// What a vertical ray at a point of this cell can hit.
    pub(super) fn column(&self, ctx: &ReducerContext, x: f32, y: f32) -> Option<Triangles> {
        let place = ((self.id.1 >> 16) as u16, self.id.1 as u16);
        let column = Column::at(place, x, y);
        if let Some(held) = self.columns.borrow().get(&column) {
            return Some(held.clone());
        }
        let whole = self.triangles(ctx)?;
        let reach = || whole.iter().map(|tri| vertical_reach(place, tri)).collect();
        let reach = self.reach.get_or_init(reach);
        let triangles = Triangles::from(column.triangles(&whole, reach));
        geometry(ctx, |held| held.grew(size_of_val(&*triangles)));
        self.columns.borrow_mut().insert(column, triangles.clone());
        Some(triangles)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_leave_the_memory_after_two_turns_without_a_ray() {
        let mut held = Geometry::default();
        let first = held.cell((7, 1));
        assert!(Rc::ptr_eq(&first, &held.cell((7, 1))));
        held.grew(RECENT_BYTES);
        assert!(held.recent.is_empty());
        assert!(Rc::ptr_eq(&first, &held.cell((7, 1))));
        held.grew(RECENT_BYTES);
        held.grew(RECENT_BYTES + 1);
        assert!(!Rc::ptr_eq(&first, &held.cell((7, 1))));
    }
}
