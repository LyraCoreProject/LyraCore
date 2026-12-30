//! What never moves in one terrain cell, held in Module memory between calls: its terrain row and its
//! model triangles. The tables stay the record, and a write to any of them empties this memory.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use lyracore_shared::spatial::MAP_COORD_MAX;
use lyracore_shared::terrain::{cell_index, cell_key, CELL_SIZE};
use lyracore_shared::vmap::{decode, Mesh};
use rustc_hash::FxHashMap;
use spacetimedb::{ReducerContext, Table};

use crate::config::{game_area_trigger, game_tavern_area_trigger};
use crate::geometry_generation::game_geometry_generation;
use crate::outside_writes::{Derived, Watched};
use crate::terrain::{
    game_terrain_cell, game_terrain_chunk, game_terrain_deep_water, TerrainCell, CELL_HEIGHTS,
};
use crate::vmap::{
    game_vmap_generation, game_vmap_generation_chunk, game_vmap_indoor_cell, game_vmap_liquid_cell,
};

/// Cells that nobody used for a while leave the memory, so it can hold twice this much.
const RECENT_BYTES: usize = 64 * 1024 * 1024;

/// Sight rays to hold, at about 50 bytes each. One more empties the list.
const SIGHTS: usize = 8 * 1024;

/// The map and the bits of both ends.
type Segment = (u32, [u32; 3], [u32; 3]);

pub(crate) struct Ground {
    pub(crate) map_id: u32,
    cell: (u16, u16),
    /// The active vmap generation of the map.
    models: Option<u64>,
    terrain: OnceCell<Option<Rc<TerrainCell>>>,
    indoor: OnceCell<bool>,
    liquid: OnceCell<bool>,
    mesh: OnceCell<Option<Rc<Mesh>>>,
    tavern: OnceCell<bool>,
}

#[derive(Default)]
struct Memory {
    models: FxHashMap<u32, Option<u64>>,
    recent: FxHashMap<u64, Rc<Ground>>,
    earlier: FxHashMap<u64, Rc<Ground>>,
    recent_bytes: usize,
    sights: FxHashMap<Segment, Option<[f32; 3]>>,
}

thread_local! {
    static MEMORY: RefCell<Derived<Memory>> = RefCell::default();
    static WATCHED: Watched = Watched::default();
}

macro_rules! tables {
    ($($table:ident),+) => {
        fn revision(ctx: &ReducerContext) -> Option<u64> {
            [$(ctx.db.$table().revision()),+].into_iter().sum()
        }

        fn watch(ctx: &ReducerContext) -> bool {
            $(ctx.db.$table().on_write(|_, _| drop(MEMORY.take())))&&+
        }
    };
}

tables!(
    game_vmap_generation,
    game_vmap_generation_chunk,
    game_vmap_indoor_cell,
    game_vmap_liquid_cell,
    game_geometry_generation,
    game_terrain_cell,
    game_terrain_chunk,
    game_terrain_deep_water,
    game_area_trigger,
    game_tavern_area_trigger
);

fn memory<T>(ctx: &ReducerContext, read: impl FnOnce(&mut Memory) -> T) -> T {
    let revision = WATCHED.with(|watched| {
        watched.register(|| watch(ctx));
        watched.revision(|| crate::vmap::or_this_query(revision(ctx)))
    });
    MEMORY.with_borrow_mut(|held| read(held.at(revision)))
}

fn read_models(ctx: &ReducerContext, map_id: u32) -> Option<u64> {
    let generations = ctx.db.game_vmap_generation();
    let mut active = generations
        .by_map_state()
        .filter((map_id, crate::vmap::ACTIVE));
    active.next().map(|generation| generation.id)
}

/// The active vmap generation of `map_id`.
pub(crate) fn models(ctx: &ReducerContext, map_id: u32) -> Option<u64> {
    let load = || read_models(ctx, map_id);
    let id = memory(ctx, |held| held.models(map_id, load));
    crate::pass::audit("active vmap generation", || id, load);
    id
}

pub(crate) fn at(ctx: &ReducerContext, map_id: u32, cell: (u16, u16)) -> Rc<Ground> {
    memory(ctx, |held| {
        let models = held.models(map_id, || read_models(ctx, map_id));
        held.ground(map_id, cell, models)
    })
}

/// `None` outside of the map grid.
pub(crate) fn under(ctx: &ReducerContext, map_id: u32, x: f32, y: f32) -> Option<Rc<Ground>> {
    Some(at(ctx, map_id, (cell_index(x)?, cell_index(y)?)))
}

/// What a sight ray hits. Units that stand still look at each other along the same ray in each round.
pub(crate) fn sight(
    ctx: &ReducerContext,
    map_id: u32,
    a: [f32; 3],
    b: [f32; 3],
    cast: impl Fn() -> Option<[f32; 3]>,
) -> Option<[f32; 3]> {
    let segment = (map_id, a.map(f32::to_bits), b.map(f32::to_bits));
    let held = memory(ctx, |held| held.sights.get(&segment).copied());
    let hit = held.unwrap_or_else(&cast);
    if held.is_none() {
        memory(ctx, |held| {
            if held.sights.len() == SIGHTS {
                held.sights.clear();
            }
            held.sights.insert(segment, hit);
        });
    }
    crate::pass::audit("a sight ray", || hit, cast);
    hit
}

impl Memory {
    fn models(&mut self, map_id: u32, load: impl FnOnce() -> Option<u64>) -> Option<u64> {
        *self.models.entry(map_id).or_insert_with(load)
    }

    fn ground(&mut self, map_id: u32, cell: (u16, u16), models: Option<u64>) -> Rc<Ground> {
        let key = cell_key(map_id, cell.0, cell.1);
        if let Some(ground) = self.recent.get(&key) {
            return ground.clone();
        }
        let ground = self.earlier.remove(&key);
        let ground = ground.unwrap_or_else(|| Rc::new(Ground::new(map_id, cell, models)));
        self.grew(ground.bytes());
        self.recent.insert(key, ground.clone());
        ground
    }

    fn grew(&mut self, bytes: usize) {
        self.recent_bytes += bytes;
        if self.recent_bytes > RECENT_BYTES {
            self.recent_bytes = 0;
            self.earlier = std::mem::take(&mut self.recent);
        }
    }
}

impl Ground {
    fn new(map_id: u32, cell: (u16, u16), models: Option<u64>) -> Self {
        Self {
            map_id,
            cell,
            models,
            terrain: OnceCell::new(),
            indoor: OnceCell::new(),
            liquid: OnceCell::new(),
            mesh: OnceCell::new(),
            tavern: OnceCell::new(),
        }
    }

    /// The terrain row counts from the start, because nearly every cell in use has one.
    fn bytes(&self) -> usize {
        let mesh = self.mesh.get().and_then(Option::as_ref);
        size_of::<Self>()
            + size_of::<TerrainCell>()
            + size_of::<[f32; CELL_HEIGHTS]>()
            + mesh.map_or(0, |mesh| mesh.bytes())
    }

    fn key(&self) -> u64 {
        cell_key(self.map_id, self.cell.0, self.cell.1)
    }

    /// `None` where the map has no terrain.
    pub(crate) fn terrain(&self, ctx: &ReducerContext) -> Option<&TerrainCell> {
        let load = || crate::terrain::read_cell(ctx, self.map_id, self.key());
        let held = self.terrain.get_or_init(load);
        crate::pass::audit("terrain cell", || held.clone(), load);
        held.as_deref()
    }

    pub(crate) fn height(&self, ctx: &ReducerContext, x: f32, y: f32) -> Option<f32> {
        let (heights, (cx, cy)) = (&self.terrain(ctx)?.heights, self.cell);
        lyracore_shared::terrain::interpolate(heights, cx, cy, x, y)
    }

    pub(crate) fn has_indoor(&self, ctx: &ReducerContext) -> bool {
        let cells = ctx.db.game_vmap_indoor_cell();
        let marked = |id| cells.by_generation_cell().filter((id, self.key())).next();
        let load = || self.models.and_then(marked).is_some();
        let indoor = *self.indoor.get_or_init(load);
        crate::pass::audit("indoor cell", || indoor, load);
        indoor
    }

    pub(crate) fn has_liquid(&self, ctx: &ReducerContext) -> bool {
        let cells = ctx.db.game_vmap_liquid_cell();
        let marked = |id| cells.by_generation_cell().filter((id, self.key())).next();
        let load = || self.models.and_then(marked).is_some();
        let liquid = *self.liquid.get_or_init(load);
        crate::pass::audit("liquid cell", || liquid, load);
        liquid
    }

    /// Whether a tavern reaches into the cell.
    pub(crate) fn has_tavern(&self, ctx: &ReducerContext) -> bool {
        let middle = |cell| MAP_COORD_MAX - (f32::from(cell) + 0.5) * CELL_SIZE;
        let at = (middle(self.cell.0), middle(self.cell.1));
        let load = || crate::rest::has_tavern(ctx, self.map_id, at, CELL_SIZE / 2.);
        let tavern = *self.tavern.get_or_init(load);
        crate::pass::audit("taverns of a cell", || tavern, load);
        tavern
    }

    fn read_mesh(&self, ctx: &ReducerContext) -> Option<Rc<Mesh>> {
        let (id, key) = (self.models?, self.key());
        let chunks = ctx.db.game_vmap_generation_chunk();
        let mut triangles = None;
        for row in chunks.by_generation_cell().filter((id, key)) {
            let triangles = triangles.get_or_insert_with(Vec::new);
            match decode(&row.blob) {
                Ok(mut more) => triangles.append(&mut more),
                Err(err) => spacetimedb::log::error!(
                    "vmap generation {id} chunk {key} does not decode: {err:?}"
                ),
            }
        }
        triangles.map(|triangles| Rc::new(Mesh::of(self.cell, &triangles)))
    }

    /// The models of the cell. `None` where the generation has no chunk.
    pub(crate) fn mesh(&self, ctx: &ReducerContext) -> Option<&Rc<Mesh>> {
        let load = || self.read_mesh(ctx);
        if self.mesh.get().is_none() {
            let loaded = load();
            let bytes = loaded.as_ref().map_or(0, |mesh| mesh.bytes());
            self.mesh.get_or_init(|| loaded);
            memory(ctx, |held| held.grew(bytes));
        }
        let held = self.mesh.get()?;
        crate::pass::audit("vmap cell", || held.clone(), load);
        held.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_leave_the_memory_after_two_turns_without_a_reader() {
        let mut held = Memory::default();
        let ground = |held: &mut Memory| held.ground(0, (0, 1), Some(7));
        let first = ground(&mut held);
        assert!(Rc::ptr_eq(&first, &ground(&mut held)));
        held.grew(RECENT_BYTES);
        assert!(held.recent.is_empty());
        assert!(Rc::ptr_eq(&first, &ground(&mut held)));
        held.grew(RECENT_BYTES);
        held.grew(RECENT_BYTES + 1);
        assert!(!Rc::ptr_eq(&first, &ground(&mut held)));
    }
}
