use crate::game_area;
use crate::geometry_generation::{self, GeometryKind};
use lyracore_shared::movement_flags::{ON_TRANSPORT, SWIMMING};
use lyracore_shared::terrain::{cell_index, cell_key};
use spacetimedb::{reducer, table, ReducerContext, Table};

// Collision height in yards.
const UNDERWATER_HEAD_HEIGHT: f32 = 2.0;

pub(crate) fn is_submerged(player_z: f32, liquid_level: Option<f32>, movement_flags: u32) -> bool {
    liquid_level.is_some_and(|level| {
        movement_flags & SWIMMING != 0 && player_z + UNDERWATER_HEAD_HEIGHT < level
    })
}

// Deep water still counts this many yards above its surface.
const DEEP_WATER_SURFACE_REACH: f32 = 2.0;

pub(crate) fn is_in_deep_water(
    player_z: f32,
    deep_water_level: Option<f32>,
    movement_flags: u32,
) -> bool {
    deep_water_level.is_some_and(|level| {
        movement_flags & ON_TRANSPORT == 0 && player_z <= level + DEEP_WATER_SURFACE_REACH
    })
}

/// Heights of one MCNK cell in a terrain Geometry Generation. `key` is `cell_key(map, x, y)`.
// MCVT stores 145 absolute heights, interleaving nine outer and eight inner points per row pair.
#[table(
    accessor = game_terrain_cell,
    index(accessor = by_generation_cell, btree(columns = [generation_id, key]))
)]
pub struct TerrainCell {
    pub generation_id: u64,
    pub key: u64,
    pub heights: Vec<f32>,
    pub liquid_level: f32,
    pub has_liquid: bool,
    pub area_id: u32,
    /// One bit per MCLQ tile with deep water.
    pub deep_water_tiles: u64,
}

crate::outside_table_catalog!(game_terrain_cell);

/// Legacy terrain, read only for a map with no active terrain generation. Only a debug fixture
/// writes it; the importer empties a map's rows once that map has one
/// (docs/danger-zones.md#legacy-terrain).
#[table(accessor = game_terrain_chunk, public)]
pub struct TerrainChunk {
    #[primary_key]
    pub key: u64,
    pub map_id: u32,
    pub cell_x: u16,
    pub cell_y: u16,
    pub heights: Vec<f32>,
    pub liquid_level: f32,
    pub has_liquid: bool,
    pub holes: u32,
    pub area_id: u32,
}

/// Legacy deep water beside `game_terrain_chunk`; each bit is one MCLQ tile.
#[table(accessor = game_terrain_deep_water)]
pub struct TerrainDeepWater {
    #[primary_key]
    pub key: u64,
    pub tiles: u64,
}

crate::outside_table_catalog!(game_terrain_deep_water);

const CELL_HEIGHTS: usize = 145;

/// The terrain cell under (x, y): the active generation's, or the legacy row while the map has
/// none. The second value is true for a legacy row, whose deep water sits in its own table.
fn cell_at(
    ctx: &ReducerContext,
    map_id: u32,
    x: f32,
    y: f32,
) -> Option<(u16, u16, TerrainCell, bool)> {
    let (cx, cy) = (cell_index(x)?, cell_index(y)?);
    let key = cell_key(map_id, cx, cy);
    match geometry_generation::active(ctx, GeometryKind::Terrain, map_id) {
        Some(generation_id) => ctx
            .db
            .game_terrain_cell()
            .by_generation_cell()
            .filter((generation_id, key))
            .next()
            .map(|cell| (cx, cy, cell, false)),
        None => ctx.db.game_terrain_chunk().key().find(key).map(|chunk| {
            let cell = TerrainCell {
                generation_id: 0,
                key,
                heights: chunk.heights,
                liquid_level: chunk.liquid_level,
                has_liquid: chunk.has_liquid,
                area_id: chunk.area_id,
                deep_water_tiles: 0,
            };
            (cx, cy, cell, true)
        }),
    }
}

pub(crate) fn has_terrain_cell(ctx: &ReducerContext, map_id: u32, x: f32, y: f32) -> bool {
    cell_at(ctx, map_id, x, y).is_some()
}

/// The heights of one cell of `map_id`, for Navigation Coverage to derive from.
pub(crate) fn cell_heights(
    ctx: &ReducerContext,
    map_id: u32,
    cell_x: u16,
    cell_y: u16,
) -> Option<Vec<f32>> {
    let key = cell_key(map_id, cell_x, cell_y);
    match geometry_generation::active(ctx, GeometryKind::Terrain, map_id) {
        Some(generation_id) => ctx
            .db
            .game_terrain_cell()
            .by_generation_cell()
            .filter((generation_id, key))
            .next()
            .map(|cell| cell.heights),
        None => ctx
            .db
            .game_terrain_chunk()
            .key()
            .find(key)
            .map(|chunk| chunk.heights),
    }
}

/// The maps whose terrain readers find rows: an active generation or legacy rows.
pub(crate) fn imported_maps(ctx: &ReducerContext) -> std::collections::HashSet<u32> {
    geometry_generation::active_maps(ctx, GeometryKind::Terrain)
        .into_iter()
        .chain(ctx.db.game_terrain_chunk().iter().map(|chunk| chunk.map_id))
        .collect()
}

pub(crate) fn ground_z(ctx: &ReducerContext, map_id: u32, x: f32, y: f32) -> Option<f32> {
    let (cx, cy, cell, _) = cell_at(ctx, map_id, x, y)?;
    lyracore_shared::terrain::interpolate(&cell.heights, cx, cy, x, y)
}

pub(crate) fn snap_z(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    x: f32,
    y: f32,
    fallback: f32,
) -> f32 {
    let base = ground_z(ctx, map_id, x, y).unwrap_or(fallback);
    match crate::vmap::floor_z(ctx, map_id, instance_id, x, y, fallback) {
        Some(floor) => base.max(floor),
        None => base,
    }
}

pub(crate) fn walking_z(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    x: f32,
    y: f32,
    previous_z: f32,
    fallback: f32,
) -> f32 {
    match (
        ground_z(ctx, map_id, x, y),
        crate::vmap::walking_floor_z(ctx, map_id, instance_id, x, y, previous_z),
    ) {
        (Some(ground), Some(floor)) => ground.max(floor),
        (Some(z), None) | (None, Some(z)) => z,
        (None, None) => fallback,
    }
}

pub(crate) fn area_id_at(ctx: &ReducerContext, map_id: u32, x: f32, y: f32) -> Option<u32> {
    let (_, _, cell, _) = cell_at(ctx, map_id, x, y)?;
    (cell.area_id != 0).then_some(cell.area_id)
}

pub(crate) fn liquid_level_at(ctx: &ReducerContext, map_id: u32, x: f32, y: f32) -> Option<f32> {
    let (_, _, cell, _) = cell_at(ctx, map_id, x, y)?;
    cell.has_liquid.then_some(cell.liquid_level)
}

pub(crate) fn deep_water_level_at(
    ctx: &ReducerContext,
    map_id: u32,
    x: f32,
    y: f32,
) -> Option<f32> {
    let (cx, cy, cell, legacy) = cell_at(ctx, map_id, x, y)?;
    let tiles = if legacy {
        ctx.db.game_terrain_deep_water().key().find(cell.key)?.tiles
    } else {
        cell.deep_water_tiles
    };
    (cell.has_liquid && lyracore_shared::terrain::is_deep_water_at(tiles, cx, cy, x, y))
        .then_some(cell.liquid_level)
}

#[cfg(feature = "debug_reducers")]
#[reducer]
#[expect(
    clippy::disallowed_fields,
    reason = "a debug probe reports the stored position"
)]
pub fn debug_check_submerged(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    let entity = crate::helpers::live_entity(ctx, guid)?;
    if !entity.is_player() {
        return Err(format!("guid {guid} is not a player"));
    }
    let liquid_level = liquid_level_at(ctx, entity.map_id, entity.x, entity.y);
    let submerged = is_submerged(entity.z, liquid_level, entity.movement_flags);
    spacetimedb::log::info!(
        "submerged probe guid {guid} at map {} ({:.2},{:.2},{:.2}): liquid_level={liquid_level:?} movement_flags=0x{:08x} submerged={submerged}",
        entity.map_id,
        entity.x,
        entity.y,
        entity.z,
        entity.movement_flags,
    );
    Ok(())
}

pub(crate) fn zone_id_at(ctx: &ReducerContext, map_id: u32, x: f32, y: f32) -> Option<u32> {
    area_at(ctx, map_id, x, y).map(|area| zone_of(&area))
}

pub(crate) fn area_at(
    ctx: &ReducerContext,
    map_id: u32,
    x: f32,
    y: f32,
) -> Option<crate::GameArea> {
    if ctx.db.game_area().count() == 0 {
        return None;
    }
    let area_id = area_id_at(ctx, map_id, x, y)?;
    ctx.db.game_area().id().find(area_id)
}

pub(crate) fn zone_of(area: &crate::GameArea) -> u32 {
    if area.parent_area_id != 0 {
        area.parent_area_id
    } else {
        area.id
    }
}

fn same_cell(a: &TerrainCell, b: &TerrainCell) -> bool {
    let bits = |cell: &TerrainCell| cell.heights.iter().map(|h| h.to_bits()).collect::<Vec<_>>();
    bits(a) == bits(b)
        && a.liquid_level.to_bits() == b.liquid_level.to_bits()
        && a.has_liquid == b.has_liquid
        && a.area_id == b.area_id
        && a.deep_water_tiles == b.deep_water_tiles
}

fn check_cell(map_id: u32, cell: &TerrainCell) -> Result<(), String> {
    let (cell_map, cell_x, cell_y) = (
        (cell.key >> 32) as u32,
        (cell.key >> 16) as u16,
        cell.key as u16,
    );
    if cell_map != map_id || cell_x >= 1024 || cell_y >= 1024 {
        return Err(format!(
            "terrain cell key {} is not a cell of map {map_id}",
            cell.key
        ));
    }
    if cell.heights.len() != CELL_HEIGHTS {
        return Err(format!(
            "terrain cell {} has {} heights, not {CELL_HEIGHTS}",
            cell.key,
            cell.heights.len()
        ));
    }
    Ok(())
}

/// Stages terrain cells: `rows` is the BSATN of `Vec<TerrainCell>` for generation
/// `generation_id`. A cell the generation already holds unchanged is a resumed batch and skipped.
#[reducer]
pub fn append_terrain_cells(
    ctx: &ReducerContext,
    generation_id: u64,
    rows: Vec<u8>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let generation = geometry_generation::staging(ctx, generation_id, GeometryKind::Terrain)?;
    let cells = ctx.db.game_terrain_cell();
    let mut added = 0u32;
    for cell in decode_rows::<TerrainCell>(&rows)? {
        if cell.generation_id != generation_id {
            return Err(format!(
                "terrain cell {} names generation {}, not {generation_id}",
                cell.key, cell.generation_id
            ));
        }
        check_cell(generation.map_id, &cell)?;
        match cells
            .by_generation_cell()
            .filter((generation_id, cell.key))
            .next()
        {
            Some(stored) if same_cell(&stored, &cell) => {}
            Some(_) => {
                return Err(format!(
                    "terrain cell {} differs from the one generation {generation_id} already holds",
                    cell.key
                ))
            }
            None => {
                cells.insert(cell);
                added += 1;
            }
        }
    }
    geometry_generation::record_stored(ctx, generation, added)
}

/// Decodes the BSATN of `Vec<R>` and refuses bytes after the last row.
fn decode_rows<R: spacetimedb::DeserializeOwned>(bytes: &[u8]) -> Result<Vec<R>, String> {
    let mut reader = bytes;
    let rows = spacetimedb::sats::bsatn::from_reader(&mut reader)
        .map_err(|e| format!("the rows do not decode: {e}"))?;
    if !reader.is_empty() {
        return Err(format!("{} bytes follow the last row", reader.len()));
    }
    Ok(rows)
}

// About 3.7 MB; a call ends with the band that reaches it, so it deletes at most 6.3 MB.
const REMOVAL_BUDGET_CELLS: u32 = 6_000;

pub(crate) fn remove_generation_batch(
    ctx: &ReducerContext,
    generation: &geometry_generation::GeometryGeneration,
) -> geometry_generation::Removal {
    let cells = ctx.db.game_terrain_cell().by_generation_cell();
    geometry_generation::remove_in_bands(REMOVAL_BUDGET_CELLS, |first, last| {
        let range = cell_key(generation.map_id, first, 0)..=cell_key(generation.map_id, last, 1023);
        cells.delete((generation.id, range)) as u32
    })
}

const LEGACY_SWEEP_COLUMNS: u16 = 16;

/// Deletes the legacy terrain rows of `map_id` in columns `first_column..first_column + 16`, once
/// the map has an active terrain generation that replaces them.
#[reducer]
pub fn remove_legacy_terrain(
    ctx: &ReducerContext,
    map_id: u32,
    first_column: u16,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if geometry_generation::active(ctx, GeometryKind::Terrain, map_id).is_none() {
        return Err(format!(
            "map {map_id} has no active terrain generation, so its legacy terrain is still read"
        ));
    }
    let chunks = ctx.db.game_terrain_chunk();
    let deep_water = ctx.db.game_terrain_deep_water();
    let last_column = first_column.saturating_add(LEGACY_SWEEP_COLUMNS).min(1024);
    for cell_x in first_column..last_column {
        for cell_y in 0..1024 {
            let key = cell_key(map_id, cell_x, cell_y);
            chunks.key().delete(key);
            deep_water.key().delete(key);
        }
    }
    Ok(())
}

/// A flat terrain cell for a fixture.
#[cfg(feature = "debug_reducers")]
#[derive(spacetimedb::SpacetimeType)]
pub struct TerrainFixtureCell {
    pub cell_x: u16,
    pub cell_y: u16,
    pub height: f32,
    pub liquid_level: f32,
    pub has_liquid: bool,
    pub area_id: u32,
    pub deep_water_tiles: u64,
}

/// Writes fixture cells into the active terrain generation of `map_id`, which it creates when the
/// map has none, so a test changes one cell without an import.
#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_put_terrain_cells(
    ctx: &ReducerContext,
    map_id: u32,
    cells: Vec<TerrainFixtureCell>,
) -> Result<(), String> {
    use geometry_generation::{game_geometry_generation, GenerationState, GeometryGeneration};
    crate::helpers::require_operator(ctx)?;
    let generations = ctx.db.game_geometry_generation();
    let mut generation = match geometry_generation::active(ctx, GeometryKind::Terrain, map_id)
        .and_then(|id| generations.id().find(id))
    {
        Some(generation) => generation,
        None => generations
            .try_insert(GeometryGeneration {
                id: u64::MAX - u64::from(map_id),
                kind: GeometryKind::Terrain,
                map_id,
                state: GenerationState::Active,
                expected_cells: 0,
                stored_cells: 0,
                manifest_digest: vec![0; 32],
                source_identity: "fixture".to_string(),
            })
            .map_err(|e| {
                format!("cannot create the fixture terrain generation of map {map_id}: {e}")
            })?,
    };
    let rows = ctx.db.game_terrain_cell();
    for fixture in cells {
        let key = cell_key(map_id, fixture.cell_x, fixture.cell_y);
        let cell = TerrainCell {
            generation_id: generation.id,
            key,
            heights: vec![fixture.height; CELL_HEIGHTS],
            liquid_level: fixture.liquid_level,
            has_liquid: fixture.has_liquid,
            area_id: fixture.area_id,
            deep_water_tiles: fixture.deep_water_tiles,
        };
        check_cell(map_id, &cell)?;
        if rows.by_generation_cell().delete((generation.id, key)) == 0 {
            generation.stored_cells += 1;
        }
        rows.insert(cell);
    }
    generation.expected_cells = generation.stored_cells;
    generations.id().update(generation);
    crate::nav::record_change(ctx)
}

/// Writes fixture cells into the legacy terrain tables, as a Shard imported before Geometry
/// Generations holds them.
#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_put_legacy_terrain(
    ctx: &ReducerContext,
    map_id: u32,
    cells: Vec<TerrainFixtureCell>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    for fixture in cells {
        let key = cell_key(map_id, fixture.cell_x, fixture.cell_y);
        ctx.db.game_terrain_chunk().key().delete(key);
        ctx.db.game_terrain_deep_water().key().delete(key);
        ctx.db.game_terrain_chunk().insert(TerrainChunk {
            key,
            map_id,
            cell_x: fixture.cell_x,
            cell_y: fixture.cell_y,
            heights: vec![fixture.height; CELL_HEIGHTS],
            liquid_level: fixture.liquid_level,
            has_liquid: fixture.has_liquid,
            holes: 0,
            area_id: fixture.area_id,
        });
        if fixture.deep_water_tiles != 0 {
            ctx.db.game_terrain_deep_water().insert(TerrainDeepWater {
                key,
                tiles: fixture.deep_water_tiles,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submerged_requires_swimming_liquid_and_head_below_surface() {
        let surface = 10.0;
        let swimming = SWIMMING;

        assert!(!is_submerged(8.0, Some(surface), swimming));
        assert!(is_submerged(7.99, Some(surface), swimming));
        assert!(!is_submerged(8.01, Some(surface), swimming));
        assert!(!is_submerged(0.0, None, swimming));
        assert!(!is_submerged(0.0, Some(surface), 0));
    }

    #[test]
    fn deep_water_counts_below_and_just_above_the_surface_but_not_on_a_transport() {
        assert!(is_in_deep_water(-30.0, Some(0.0), SWIMMING));
        assert!(is_in_deep_water(2.0, Some(0.0), 0));
        assert!(!is_in_deep_water(2.01, Some(0.0), 0));
        assert!(!is_in_deep_water(-1.0, None, SWIMMING));
        assert!(!is_in_deep_water(-1.0, Some(0.0), ON_TRANSPORT));
    }

    fn cell(key: u64, heights: usize) -> TerrainCell {
        TerrainCell {
            generation_id: 7,
            key,
            heights: vec![1.5; heights],
            liquid_level: 0.0,
            has_liquid: false,
            area_id: 12,
            deep_water_tiles: 0,
        }
    }

    #[test]
    fn a_staged_cell_must_belong_to_the_generation_map_and_hold_every_height() {
        assert!(check_cell(1, &cell(cell_key(1, 1023, 0), 145)).is_ok());
        assert!(check_cell(0, &cell(cell_key(1, 5, 5), 145)).is_err());
        assert!(check_cell(1, &cell(cell_key(1, 1024, 5), 145)).is_err());
        assert!(check_cell(1, &cell(cell_key(1, 5, 1024), 145)).is_err());
        assert!(check_cell(1, &cell(cell_key(1, 5, 5), 144)).is_err());
    }

    #[test]
    fn a_resumed_cell_matches_only_its_exact_stored_values() {
        let stored = cell(1, 145);
        assert!(same_cell(&stored, &cell(1, 145)));
        let mut changed = cell(1, 145);
        changed.heights[144] = 1.25;
        assert!(!same_cell(&stored, &changed));
        let mut deep = cell(1, 145);
        deep.deep_water_tiles = 1;
        assert!(!same_cell(&stored, &deep));
    }
}
