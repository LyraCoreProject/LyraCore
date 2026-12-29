use crate::game_area;
use crate::geometry_generation::{self, GeometryKind};
use lyracore_shared::terrain::{cell_index, cell_key};
use spacetimedb::{reducer, table, ReducerContext, Table};
use std::rc::Rc;

// Player::UpdateTerainEnvironmentFlags samples just above the feet. GridMap
// truncates depth to tenths before testing for underwater status.
const LIQUID_SAMPLE_OFFSET: f32 = 0.01;

pub(crate) fn is_submerged(player_z: f32, liquid_level: Option<f32>, height: f32) -> bool {
    liquid_level.is_some_and(|level| {
        let depth = level - (player_z + LIQUID_SAMPLE_OFFSET);
        (depth * 10.0) as i32 > 20 && level > player_z + height
    })
}

fn has_liquid_at(level: f32, ground: f32, player_z: f32) -> bool {
    level >= ground && player_z + LIQUID_SAMPLE_OFFSET >= ground - 2.0
}

pub(crate) struct Liquid {
    pub level: f32,
    pub floor: f32,
    pub deep: bool,
    pub magma: bool,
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
    /// Empty for scalar surfaces, otherwise 8x8 levels with f32::MIN for dry tiles.
    #[default(None::<Vec<f32>>)]
    pub liquid_samples: Option<Vec<f32>>,
    #[default(0u64)]
    pub magma_tiles: u64,
}

crate::outside_table_catalog!(game_terrain_cell);

/// Legacy terrain, read only for a map with no active terrain generation. Only a test fixture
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

fn read_cell(ctx: &ReducerContext, generation: Option<u64>, key: u64) -> Option<Rc<TerrainCell>> {
    match generation {
        Some(generation_id) => ctx
            .db
            .game_terrain_cell()
            .by_generation_cell()
            .filter((generation_id, key))
            .shared()
            .next(),
        None => {
            let chunk = ctx.db.game_terrain_chunk().key().find(key)?;
            Some(Rc::new(TerrainCell {
                generation_id: 0,
                key,
                heights: chunk.heights,
                liquid_level: chunk.liquid_level,
                has_liquid: chunk.has_liquid,
                area_id: chunk.area_id,
                deep_water_tiles: 0,
                liquid_samples: None,
                magma_tiles: 0,
            }))
        }
    }
}

/// The last argument tells the sampler to read deep water from the separate legacy table.
fn sample_at<T>(
    ctx: &ReducerContext,
    map_id: u32,
    x: f32,
    y: f32,
    sample: impl FnOnce(&TerrainCell, u16, u16, bool) -> Option<T>,
) -> Option<T> {
    let (cx, cy) = (cell_index(x)?, cell_index(y)?);
    let key = cell_key(map_id, cx, cy);
    let generation = geometry_generation::active(ctx, GeometryKind::Terrain, map_id);
    crate::nav::sample_terrain(
        generation,
        key,
        || {
            let _timer = crate::creatures::cycle::profile::span("idle.terrain_read");
            read_cell(ctx, generation, key)
        },
        |cell| sample(cell, cx, cy, generation.is_none()),
    )
}

pub(crate) fn has_terrain_cell(ctx: &ReducerContext, map_id: u32, x: f32, y: f32) -> bool {
    sample_at(ctx, map_id, x, y, |_, _, _, _| Some(())).is_some()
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
    sample_at(ctx, map_id, x, y, |cell, cx, cy, _| {
        lyracore_shared::terrain::interpolate(&cell.heights, cx, cy, x, y)
    })
}

pub(crate) fn snap_z(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    x: f32,
    y: f32,
    fallback: f32,
) -> f32 {
    let ground = ground_z(ctx, map_id, x, y);
    supported_height(
        ground,
        crate::vmap::snap_floor_z(ctx, map_id, instance_id, x, y, fallback, ground),
        fallback,
        fallback,
    )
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
    supported_height(
        ground_z(ctx, map_id, x, y),
        crate::vmap::walking_floor_z(ctx, map_id, instance_id, x, y, previous_z),
        previous_z,
        fallback,
    )
}

// TerrainInfo::GetHeightStatic keeps the model floor when the mover is
// below the outdoor terrain. A higher model can also be a bridge.
fn supported_height(ground: Option<f32>, floor: Option<f32>, z: f32, fallback: f32) -> f32 {
    match (ground, floor) {
        (Some(ground), Some(floor)) if z + 1.0 < ground || floor > ground => floor,
        (Some(ground), Some(_)) => ground,
        (Some(z), None) | (None, Some(z)) => z,
        (None, None) => fallback,
    }
}

pub(crate) fn area_id_at(ctx: &ReducerContext, map_id: u32, x: f32, y: f32) -> Option<u32> {
    sample_at(ctx, map_id, x, y, |cell, _, _, _| {
        (cell.area_id != 0).then_some(cell.area_id)
    })
}

/// TerrainInfo::IsSwimmable samples the floor and water from the same cell.
/// A missing terrain cell is distinct from a known dry destination.
pub(crate) fn swimmable_at(
    ctx: &ReducerContext,
    map: u32,
    x: f32,
    y: f32,
    z: Option<f32>,
) -> Option<bool> {
    sample_at(ctx, map, x, y, |cell, cx, cy, _| {
        if !cell.has_liquid {
            return Some(false);
        }
        let ground = lyracore_shared::terrain::interpolate(&cell.heights, cx, cy, x, y)?;
        Some(swimmable(ground, cell.liquid_level, z))
    })
}

pub(crate) fn swimmable(ground: f32, surface: f32, z: Option<f32>) -> bool {
    // Unit::GetMinSwimDepth uses 75% of collision height. Without model
    // collision data use Unit's default two-yard height and GridMap's jump allowance.
    surface - ground > 1.5
        && z.is_none_or(|height| has_liquid_at(surface, ground, height) && height <= surface + 0.6)
}

#[test]
fn swimming_requires_depth_and_allows_a_jump_above_the_surface() {
    assert!(!swimmable(2.5, 4.0, None));
    assert!(swimmable(2.4, 4.0, None));
    assert!(swimmable(1.0, 4.0, Some(4.6)));
    assert!(!swimmable(1.0, 4.0, Some(4.7)));
    assert!(!swimmable(1.0, 4.0, Some(-2.0)));
}

pub(crate) fn liquid_level_at(ctx: &ReducerContext, map_id: u32, x: f32, y: f32) -> Option<f32> {
    sample_at(ctx, map_id, x, y, |cell, cx, cy, _| {
        surface(cell, cx, cy, x, y)
    })
}

fn surface(cell: &TerrainCell, cx: u16, cy: u16, x: f32, y: f32) -> Option<f32> {
    if !cell.has_liquid {
        return None;
    }
    let samples = cell.liquid_samples.as_deref().unwrap_or_default();
    if samples.is_empty() {
        return Some(cell.liquid_level);
    }
    let tile = lyracore_shared::terrain::liquid_tile(cx, cy, x, y)?;
    samples.get(tile).copied().filter(|v| *v != f32::MIN)
}

pub(crate) fn liquid_at(
    ctx: &ReducerContext,
    map_id: u32,
    at: crate::world::Position,
) -> Option<Liquid> {
    let (x, y, z) = at.point();
    if let Some((level, floor, magma)) =
        crate::vmap::model_liquid(ctx, map_id, x, y, z + LIQUID_SAMPLE_OFFSET)
    {
        return Some(Liquid {
            level,
            floor,
            deep: false,
            magma: magma && ((level - (z + LIQUID_SAMPLE_OFFSET)) * 10.0) as i32 >= 0,
        });
    }
    sample_at(ctx, map_id, x, y, |cell, cx, cy, legacy| {
        if !cell.has_liquid {
            return None;
        }
        let tiles = if legacy {
            ctx.db
                .game_terrain_deep_water()
                .key()
                .find(cell.key)
                .map_or(0, |row| row.tiles)
        } else {
            cell.deep_water_tiles
        };
        terrain_liquid(cell, (cx, cy), (x, y, z), tiles)
    })
}

fn terrain_liquid(
    cell: &TerrainCell,
    (cx, cy): (u16, u16),
    (x, y, z): (f32, f32, f32),
    tiles: u64,
) -> Option<Liquid> {
    let level = surface(cell, cx, cy, x, y)?;
    let ground = lyracore_shared::terrain::interpolate(&cell.heights, cx, cy, x, y)?;
    if !has_liquid_at(level, ground, z) {
        return None;
    }
    Some(Liquid {
        level,
        floor: ground,
        magma: ((level - (z + LIQUID_SAMPLE_OFFSET)) * 10.0) as i32 >= 0
            && lyracore_shared::terrain::is_deep_water_at(cell.magma_tiles, cx, cy, x, y),
        deep: lyracore_shared::terrain::is_deep_water_at(tiles, cx, cy, x, y),
    })
}

#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_check_submerged(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let entity = crate::helpers::live_entity(ctx, guid)?;
    if !entity.is_player() {
        return Err(format!("guid {guid} is not a player"));
    }
    let at = crate::world::position(ctx, &entity);
    let liquid_level = liquid_at(ctx, entity.map_id, at).map(|water| water.level);
    let submerged = is_submerged(
        at.z,
        liquid_level,
        crate::combat::reach::collision_height(ctx, &entity),
    );
    spacetimedb::log::info!(
        "submerged probe guid {guid} at map {} ({:.2},{:.2},{:.2}): liquid_level={liquid_level:?} movement_flags=0x{:08x} submerged={submerged}",
        entity.map_id,
        at.x,
        at.y,
        at.z,
        entity.movement_flags,
    );
    Ok(())
}

pub(crate) fn zone_id_at(ctx: &ReducerContext, map_id: u32, x: f32, y: f32) -> Option<u32> {
    area_at(ctx, map_id, x, y).map(|area| zone_of(&area))
}

pub(crate) fn zone_id_at_height(
    ctx: &ReducerContext,
    map_id: u32,
    x: f32,
    y: f32,
    z: f32,
) -> Option<u32> {
    area_at_height(ctx, map_id, x, y, z).map(|area| zone_of(&area))
}

/// Use the nearest WMO group only when its area exists in this world slice.
pub(crate) fn area_at_height(
    ctx: &ReducerContext,
    map_id: u32,
    x: f32,
    y: f32,
    z: f32,
) -> Option<Rc<crate::GameArea>> {
    crate::vmap::area_override(ctx, map_id, x, y, z)
        .and_then(|id| ctx.db.game_area().id().find_shared(id))
        .or_else(|| area_at(ctx, map_id, x, y))
}

pub(crate) fn area_id_at_height(
    ctx: &ReducerContext,
    map_id: u32,
    x: f32,
    y: f32,
    z: f32,
) -> Option<u32> {
    crate::vmap::area_override(ctx, map_id, x, y, z)
        .filter(|id| ctx.db.game_area().id().find_shared(*id).is_some())
        .or_else(|| area_id_at(ctx, map_id, x, y))
}

pub(crate) fn area_at(
    ctx: &ReducerContext,
    map_id: u32,
    x: f32,
    y: f32,
) -> Option<Rc<crate::GameArea>> {
    if ctx.db.game_area().count() == 0 {
        return None;
    }
    use crate::game_map;
    if let Some(area_id) = area_id_at(ctx, map_id, x, y) {
        return ctx.db.game_area().id().find_shared(area_id);
    }
    // An empty GridMap has flag zero. AreaEntry::GetByAreaFlagAndMap
    // resolves that flag through linkedZone, but Player::CheckAreaExplore
    // marks the original flag. Only the sample carries this override.
    let zone = ctx.db.game_map().id().find(map_id)?.linked_zone;
    if zone == 0 {
        return None;
    }
    let mut area = ctx.db.game_area().id().find(zone)?;
    area.area_bit = 0;
    Some(Rc::new(area))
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
        && a.liquid_samples == b.liquid_samples
        && a.magma_tiles == b.magma_tiles
}

fn check_cell(map_id: u32, cell: &TerrainCell) -> Result<(), String> {
    geometry_generation::check_cell_key(GeometryKind::Terrain, map_id, cell.key)?;
    let samples = cell.liquid_samples.as_deref().unwrap_or_default();
    if !matches!(samples.len(), 0 | 64) || samples.iter().any(|v| !v.is_finite()) {
        return Err(format!(
            "terrain cell {} has invalid liquid samples",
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
    for cell in geometry_generation::decode_rows::<TerrainCell>(&rows)? {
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
    if !geometry_generation::imported_active(ctx, GeometryKind::Terrain, map_id) {
        return Err(format!(
            "map {map_id} has no active imported terrain generation, so its legacy terrain is still read"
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

/// One terrain cell a fixture writes: 145 MCVT heights and the cell's liquid, area and deep water.
#[cfg(feature = "debug_reducers")]
#[derive(spacetimedb::SpacetimeType, Clone, Debug)]
pub struct TerrainFixtureCell {
    pub cell_x: u16,
    pub cell_y: u16,
    pub heights: Vec<f32>,
    pub liquid_level: f32,
    pub has_liquid: bool,
    pub area_id: u32,
    pub deep_water_tiles: u64,
}

/// Writes `cells` into the fixture terrain generation of `map_id`, replacing a cell it already
/// holds. Refuses a Shard that imported terrain or still holds legacy terrain.
#[cfg(feature = "debug_reducers")]
pub(crate) fn put_fixture_cells(
    ctx: &ReducerContext,
    map_id: u32,
    cells: Vec<TerrainFixtureCell>,
) -> Result<(), String> {
    use geometry_generation::game_geometry_generation;
    if cells.is_empty() {
        return Ok(());
    }
    let has_legacy_rows = ctx.db.game_terrain_chunk().count() > 0;
    let mut generation = geometry_generation::fixture_generation(
        ctx,
        GeometryKind::Terrain,
        map_id,
        has_legacy_rows,
    )?;
    let rows = ctx.db.game_terrain_cell();
    for fixture in cells {
        let cell = TerrainCell {
            generation_id: generation.id,
            key: cell_key(map_id, fixture.cell_x, fixture.cell_y),
            heights: fixture.heights,
            liquid_level: fixture.liquid_level,
            has_liquid: fixture.has_liquid,
            area_id: fixture.area_id,
            deep_water_tiles: fixture.deep_water_tiles,
            liquid_samples: None,
            magma_tiles: 0,
        };
        check_cell(map_id, &cell)?;
        if rows.by_generation_cell().delete((generation.id, cell.key)) == 0 {
            generation.stored_cells += 1;
        }
        rows.insert(cell);
    }
    generation.expected_cells = generation.stored_cells;
    ctx.db.game_geometry_generation().id().update(generation);
    crate::nav::record_change(ctx)
}

/// Writes fixture cells into the fixture terrain generation of `map_id`; see `put_fixture_cells`.
#[cfg(feature = "package_test_fixture")]
#[reducer]
pub fn debug_put_terrain_cells(
    ctx: &ReducerContext,
    map_id: u32,
    cells: Vec<TerrainFixtureCell>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    put_fixture_cells(ctx, map_id, cells)
}

/// Writes fixture cells into the legacy terrain tables, as a Shard imported before Geometry
/// Generations holds them.
#[cfg(feature = "package_test_fixture")]
#[reducer]
pub fn debug_put_legacy_terrain(
    ctx: &ReducerContext,
    map_id: u32,
    cells: Vec<TerrainFixtureCell>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    for fixture in cells {
        let key = cell_key(map_id, fixture.cell_x, fixture.cell_y);
        if fixture.heights.len() != CELL_HEIGHTS {
            return Err(format!(
                "legacy terrain cell {key} needs {CELL_HEIGHTS} heights"
            ));
        }
        ctx.db.game_terrain_chunk().key().delete(key);
        ctx.db.game_terrain_deep_water().key().delete(key);
        ctx.db.game_terrain_chunk().insert(TerrainChunk {
            key,
            map_id,
            cell_x: fixture.cell_x,
            cell_y: fixture.cell_y,
            heights: fixture.heights,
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
    fn immersion_uses_truncated_tenths_at_the_offset_sample_without_swim_flags() {
        assert!(!is_submerged(7.95, Some(10.0), 2.0));
        assert!(!is_submerged(7.90, Some(10.0), 2.0));
        assert!(is_submerged(7.88, Some(10.0), 2.0));
        assert!(!is_submerged(0.0, None, 2.0));
    }

    #[test]
    fn a_tall_model_keeps_air_until_water_is_above_the_scaled_head() {
        assert!(!is_submerged(7.5, Some(10.0), 2.5));
        assert!(is_submerged(7.49, Some(10.0), 2.5));
        assert!(!is_submerged(8.0, Some(10.0), 1.0));
    }

    #[test]
    fn terrain_samples_reuse_tiles_and_misses_only_in_the_current_generation_and_query() {
        use crate::nav::{sample_terrain, with_cell_cache};
        let key = 123;
        let area = |tile: &TerrainCell| Some(tile.area_id);
        let fresh = || Some(Rc::new(cell(key, 145)));
        let unexpected = || -> Option<Rc<TerrainCell>> { panic!("read the same tile twice") };
        with_cell_cache(|| {
            assert_eq!(sample_terrain(None, key, || None, area), None);
            assert_eq!(sample_terrain(None, key, unexpected, area), None);
            let found = sample_terrain(Some(1), key, fresh, area);
            assert!(found.is_some());
            assert_eq!(sample_terrain(Some(1), key, unexpected, area), found);
            assert_eq!(sample_terrain(Some(2), key, || None, area), None);
            assert_eq!(sample_terrain(Some(1), key + 1, || None, area), None);
        });
        with_cell_cache(|| assert!(sample_terrain(None, key, fresh, area).is_some()));
    }

    #[test]
    fn breath_uses_the_local_surface_and_skips_dry_tiles() {
        let mut c = cell(0, 145);
        c.has_liquid = true;
        c.liquid_level = 10.;
        let mut samples = vec![10.; 64];
        samples[1] = 2.;
        samples[8] = f32::MIN;
        c.liquid_samples = Some(samples);
        assert!(is_submerged(1., surface(&c, 512, 512, -1., -1.), 2.0));
        assert!(!is_submerged(1., surface(&c, 512, 512, -1., -5.), 2.0));
        assert_eq!(surface(&c, 512, 512, -5., -1.), None);
    }

    #[test]
    fn one_terrain_cell_can_hold_dry_ground_shallows_and_deep_water() {
        let mut c = cell(0, 145);
        c.has_liquid = true;
        let mut samples = vec![f32::MIN; 64];
        samples[1] = 2.;
        samples[8] = 6.;
        c.liquid_samples = Some(samples);
        // One query reads the cell once and samples each point of it.
        let (shallow, deep) = crate::nav::with_cell_cache(|| {
            let mut stored = Some(c);
            let mut sample = |x, y| {
                let read = || stored.take().map(Rc::new);
                crate::nav::sample_terrain(None, 0, read, |cell| {
                    terrain_liquid(cell, (512, 512), (x, y, 1.5), 1 << 8)
                })
            };
            assert!(sample(-1., -1.).is_none());
            (sample(-1., -5.).unwrap(), sample(-5., -1.).unwrap())
        });
        assert!(!shallow.deep && !crate::breath::swimming_depth(1.5, shallow.level, 2.));
        assert!(deep.deep && is_submerged(1.5, Some(deep.level), 2.));
    }

    #[test]
    fn magma_contact_uses_the_tile_surface_below_the_cell_maximum() {
        let mut c = cell(0, 145);
        c.has_liquid = true;
        c.liquid_level = 10.0;
        c.magma_tiles = u64::MAX;
        let mut samples = vec![10.0; 64];
        samples[1] = 3.0;
        c.liquid_samples = Some(samples);
        let contact = |z| {
            terrain_liquid(&c, (512, 512), (-1.0, -5.0, z), 0)
                .unwrap()
                .magma
        };
        assert!(!contact(4.0));
        assert!(contact(3.0));
    }

    #[test]
    fn model_floor_wins_below_terrain_or_on_a_bridge() {
        let height = |z, floor| super::supported_height(Some(12.0), floor, z, z);
        assert_eq!(height(5.0, Some(5.2)), 5.2);
        assert_eq!(height(11.0, Some(5.2)), 12.0);
        assert_eq!(height(14.0, Some(14.5)), 14.5);
        assert_eq!(height(5.0, None), 12.0);
    }

    #[test]
    fn liquid_survives_surfacing_but_not_a_dry_floor_or_a_lower_cave() {
        assert!(has_liquid_at(10.0, 5.0, 15.0));
        assert!(has_liquid_at(10.0, 5.0, 3.0));
        assert!(!has_liquid_at(10.0, 5.0, 2.98));
        assert!(!has_liquid_at(10.0, 11.0, 11.0));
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
            liquid_samples: None,
            magma_tiles: 0,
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
