mod random;
mod search;
use crate::geometry_generation::{self, GeometryKind};
use lyracore_shared::movement_path::{chase_step, Point as PathPoint};
#[cfg(feature = "debug_reducers")]
use lyracore_shared::nav::OBS_DIM;
use lyracore_shared::nav::{self, OBS_BYTES, WALK_BYTES, WALK_DIM};
use lyracore_shared::terrain::{cell_index, cell_key};
pub(crate) use random::{
    attack_point, deck_path, ground_point, mapped_wander, point_path_available, walk_hit, Slopes,
};
use spacetimedb::{reducer, table, ReducerContext, Table};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Walkability and obstruction of one cell in a navigation Geometry Generation. `key` is
/// `cell_key(map, x, y)`; `walk` holds `WALK_BYTES`, and `obs` is empty or holds `OBS_BYTES`.
#[table(
    accessor = game_navigation_cell,
    index(accessor = by_generation_cell, btree(columns = [generation_id, key]))
)]
pub struct NavigationCell {
    pub generation_id: u64,
    pub key: u64,
    pub base_z: f32,
    pub walk: Vec<u8>,
    pub obs: Vec<u8>,
    /// None without a mesh, otherwise format version followed by whole polygons.
    #[default(None::<Vec<u8>>)]
    pub polygons: Option<Vec<u8>>,
}

crate::outside_table_catalog!(game_navigation_cell);

/// Legacy navigation, read only for a map with no active navigation generation. Only a test
/// fixture writes it; the importer empties a map's rows once that map has one
/// (docs/danger-zones.md#legacy-navigation).
#[table(accessor = game_nav_chunk, public)]
pub struct NavChunk {
    #[primary_key]
    pub key: u64,
    pub map_id: u32,
    pub cell_x: u16,
    pub cell_y: u16,
    pub base_z: f32,
    pub walk: Vec<u8>,
    pub obs: Vec<u8>,
}

#[table(accessor = game_navigation_revision, public)]
pub struct NavigationRevision {
    #[primary_key]
    pub id: u8,
    pub revision: u64,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavigationInputs {
    pub imported_revision: Option<u64>,
    pub navigation_enabled: bool,
    pub collision_enabled: bool,
    pub coverage_enabled: bool,
    pub static_generation: Option<u64>,
    pub coverage_generation: Option<u64>,
}

fn imported_revision(ctx: &ReducerContext) -> Option<u64> {
    let revision = || {
        ctx.db
            .game_navigation_revision()
            .id()
            .find(0)
            .map(|r| r.revision)
    };
    CELL_CACHE.with(|cache| match cache.borrow().as_ref() {
        Some(cache) => *cache.revision.get_or_init(revision),
        None => revision(),
    })
}

pub(crate) fn inputs(ctx: &ReducerContext, map_id: u32) -> NavigationInputs {
    NavigationInputs {
        imported_revision: imported_revision(ctx),
        navigation_enabled: nav_enabled(ctx),
        collision_enabled: crate::vmap::rays_enabled(ctx),
        coverage_enabled: nav_coverage_enabled(ctx),
        static_generation: crate::vmap::active_generation_id(ctx, map_id),
        coverage_generation: coverage_generation(ctx, map_id),
    }
}

pub(crate) fn record_change(ctx: &ReducerContext) -> Result<(), String> {
    let rows = ctx.db.game_navigation_revision();
    if let Some(mut row) = rows.id().find(0) {
        row.revision = row
            .revision
            .checked_add(1)
            .ok_or("navigation revision exhausted")?;
        rows.id().update(row);
    } else {
        rows.insert(NavigationRevision { id: 0, revision: 1 });
    }
    Ok(())
}

/// The navigation cell readers see: the active generation's, or the legacy row while the map has
/// none.
fn stored_cell(ctx: &ReducerContext, map_id: u32, cx: u16, cy: u16) -> Option<NavCellData> {
    let key = cell_key(map_id, cx, cy);
    match geometry_generation::active(ctx, GeometryKind::Navigation, map_id) {
        Some(generation_id) => ctx
            .db
            .game_navigation_cell()
            .by_generation_cell()
            .filter((generation_id, key))
            .next()
            .map(|cell| NavCellData {
                base_z: cell.base_z,
                walk: cell.walk,
                obs: cell.obs,
            }),
        None => ctx
            .db
            .game_nav_chunk()
            .key()
            .find(key)
            .map(|chunk| NavCellData {
                base_z: chunk.base_z,
                walk: chunk.walk,
                obs: chunk.obs,
            }),
    }
}

pub(crate) fn has_navigation_cell(ctx: &ReducerContext, map_id: u32, cx: u16, cy: u16) -> bool {
    stored_cell(ctx, map_id, cx, cy).is_some()
}

/// The maps whose navigation readers find rows: an active generation or legacy rows.
pub(crate) fn imported_maps(ctx: &ReducerContext) -> std::collections::HashSet<u32> {
    geometry_generation::active_maps(ctx, GeometryKind::Navigation)
        .into_iter()
        .chain(ctx.db.game_nav_chunk().iter().map(|chunk| chunk.map_id))
        .collect()
}

// A missing cell means unimported or fully clear terrain, so it does not prove coverage.
pub(crate) fn walkable(ctx: &ReducerContext, map_id: u32, x: f32, y: f32) -> Option<bool> {
    let (cx, cy) = (cell_index(x)?, cell_index(y)?);
    let chunk = stored_cell(ctx, map_id, cx, cy)?;
    let (nx, ny) = (
        nav::sub_index(x, cx, WALK_DIM)?,
        nav::sub_index(y, cy, WALK_DIM)?,
    );
    Some(nav::walk_get(&chunk.walk, nx, ny))
}

fn floor_along(
    from: PathPoint,
    to: PathPoint,
    max_drop: f32,
    mut floor: impl FnMut(PathPoint) -> Option<f32>,
) -> Option<f32> {
    let allowed = -max_drop..=nav::WALK_STEP_UP;
    let (dx, dy, dz) = (to.0 - from.0, to.1 - from.1, to.2 - from.2);
    let steps = (dx.hypot(dy) / nav::NAV_RES).ceil().max(1.) as u32;
    let mut z = from.2;
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let sample = floor((from.0 + dx * t, from.1 + dy * t, z))?;
        let expected = from.2 + dz * t;
        if !allowed.contains(&(sample - z)) || !allowed.contains(&(sample - expected)) {
            return None;
        }
        z = sample;
    }
    Some(z)
}

fn contact_spot(
    fetch: &mut impl FnMut(u16, u16) -> Option<NavCellData>,
    target: PathPoint,
    mut floor: impl FnMut(PathPoint) -> Option<f32>,
    mut clear: impl FnMut(PathPoint, PathPoint) -> bool,
) -> Option<PathPoint> {
    // We sample out from the victim. The mover can stop below a ledge without climbing it.
    const MAX_LEDGE_HEIGHT: f32 = 1.1;
    let target = (target.0, target.1, floor(target)?);
    nav::nearby_walkable(fetch, (target.0, target.1), 4.0, |(x, y)| {
        let z = floor_along(target, (x, y, target.2), MAX_LEDGE_HEIGHT, &mut floor)?;
        clear(target, (x, y, z)).then_some((x, y, z))
    })
}

pub(crate) fn charge_movement(
    actual: PathPoint,
    projected: PathPoint,
    route: impl Fn(PathPoint) -> RoutePath,
) -> (PathPoint, RoutePath) {
    let lead = route(projected);
    if projected != actual
        && matches!(
            lead.step.status,
            RouteStatus::Partial | RouteStatus::Blocked
        )
    {
        return (actual, route(actual));
    }
    (projected, lead)
}

pub(crate) fn charge_path(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    start: PathPoint,
    target: PathPoint,
) -> RoutePath {
    pursuit_path(
        ctx,
        map_id,
        instance_id,
        start,
        target,
        Pursuit::Charge,
        LEG_MAX_EXPANSIONS,
    )
}

pub(crate) enum Pursuit {
    Charge,
    Chase(Option<PathPoint>),
}

pub(crate) fn pursuit_path(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    start: PathPoint,
    aim: PathPoint,
    pursuit: Pursuit,
    budget: u32,
) -> RoutePath {
    let route = |to| route_path_with_budget(ctx, map_id, instance_id, start, to, 0., budget);
    let floor = |(x, y, z)| {
        let height = crate::terrain::walking_z(ctx, map_id, instance_id, x, y, z, f32::NAN);
        height.is_finite().then_some(height)
    };
    let clear = |from, to| clear_contact(ctx, map_id, instance_id, from, to);
    let mut exact = route(aim);
    if exact.step.status != RouteStatus::Blocked {
        if let Pursuit::Charge = pursuit {
            exact.step.status = exact.charge_status(aim, floor, clear);
        }
        return exact;
    }
    if exact.step.expansions != 0 {
        return exact;
    }
    let target = match pursuit {
        Pursuit::Charge => aim,
        Pursuit::Chase(Some(victim)) => victim,
        Pursuit::Chase(None) => return exact,
    };
    let spot = contact_spot(&mut fetcher(ctx, map_id), target, floor, clear);
    let Some(spot) = spot else {
        return exact;
    };
    let fallback = route(spot);
    if !fallback.reaches(spot) {
        exact.step.expansions = fallback.step.expansions;
        return exact;
    }
    fallback
}

pub(crate) fn clear_contact(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    from: PathPoint,
    to: PathPoint,
) -> bool {
    let a = [from.0, from.1, from.2 + nav::WALK_STEP_UP];
    let b = [to.0, to.1, to.2 + nav::WALK_STEP_UP];
    crate::vmap::collision_ray(ctx, map_id, instance_id, a, b).is_none()
        && grid_los(ctx, map_id, from, to)
}

/// See `nav::walkable_spot`; `clear` means that no wall stands between `from` and the node.
pub(crate) fn walkable_spot(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    from: (f32, f32, f32),
    to: (f32, f32),
    radius: f32,
) -> (f32, f32) {
    if !nav_enabled(ctx) {
        return to;
    }
    let clear = |(x, y)| clear_contact(ctx, map_id, instance_id, from, (x, y, from.2));
    nav::walkable_spot(
        &mut fetcher(ctx, map_id),
        (from.0, from.1),
        to,
        radius,
        clear,
    )
}

#[cfg(feature = "debug_reducers")]
pub(crate) fn obstruction_top(ctx: &ReducerContext, map_id: u32, x: f32, y: f32) -> Option<f32> {
    let (cx, cy) = (cell_index(x)?, cell_index(y)?);
    let chunk = stored_cell(ctx, map_id, cx, cy)?;
    let (ox, oy) = (
        nav::sub_index(x, cx, OBS_DIM)?,
        nav::sub_index(y, cy, OBS_DIM)?,
    );
    nav::obs_top(&chunk.obs, chunk.base_z, ox, oy)
}

fn same_cell(a: &NavigationCell, b: &NavigationCell) -> bool {
    a.base_z.to_bits() == b.base_z.to_bits()
        && a.walk == b.walk
        && a.obs == b.obs
        && a.polygons == b.polygons
}

fn check_cell(map_id: u32, key: u64, walk: &[u8], obs: &[u8]) -> Result<(), String> {
    geometry_generation::check_cell_key(GeometryKind::Navigation, map_id, key)?;
    if walk.len() != WALK_BYTES || !(obs.is_empty() || obs.len() == OBS_BYTES) {
        return Err(format!(
            "navigation cell {key} has walk {} and obs {} bytes, not {WALK_BYTES} and 0 or {OBS_BYTES}",
            walk.len(),
            obs.len()
        ));
    }
    Ok(())
}

/// Stages navigation cells: `rows` is the BSATN of `Vec<NavigationCell>` for generation
/// `generation_id`. A cell the generation already holds unchanged is a resumed batch and skipped.
#[reducer]
pub fn append_navigation_cells(
    ctx: &ReducerContext,
    generation_id: u64,
    rows: Vec<u8>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let generation = geometry_generation::staging(ctx, generation_id, GeometryKind::Navigation)?;
    let cells = ctx.db.game_navigation_cell();
    let mut added = 0u32;
    for cell in geometry_generation::decode_rows::<NavigationCell>(&rows)? {
        if cell.generation_id != generation_id {
            return Err(format!(
                "navigation cell {} names generation {}, not {generation_id}",
                cell.key, cell.generation_id
            ));
        }
        check_cell(generation.map_id, cell.key, &cell.walk, &cell.obs)?;
        if let Some(polygons) = &cell.polygons {
            let (ordinary, steep) = lyracore_shared::nav::polygon::cell_sections(polygons)
                .ok_or("invalid polygon format")?;
            for mut bytes in [ordinary, steep] {
                while !bytes.is_empty() {
                    lyracore_shared::nav::polygon::Polygon::read(&mut bytes)
                        .ok_or("invalid navigation polygon")?;
                }
            }
        }
        match cells
            .by_generation_cell()
            .filter((generation_id, cell.key))
            .next()
        {
            Some(stored) if same_cell(&stored, &cell) => {}
            Some(_) => {
                return Err(format!(
                "navigation cell {} differs from the one generation {generation_id} already holds",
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

// A full cell is about 1.6 KB, so about 3.9 MB; a call ends with the band that reaches it, so at
// most 10.3 MB.
const REMOVAL_BUDGET_CELLS: u32 = 2_500;

pub(crate) fn remove_generation_batch(
    ctx: &ReducerContext,
    generation: &geometry_generation::GeometryGeneration,
) -> geometry_generation::Removal {
    let cells = ctx.db.game_navigation_cell().by_generation_cell();
    geometry_generation::remove_in_bands(REMOVAL_BUDGET_CELLS, |first, last| {
        let range = cell_key(generation.map_id, first, 0)..=cell_key(generation.map_id, last, 1023);
        cells.delete((generation.id, range)) as u32
    })
}

// Four full columns of legacy rows are about 6.4 MB.
const LEGACY_SWEEP_COLUMNS: u16 = 4;

/// Deletes the legacy navigation rows of `map_id` in columns `first_column..first_column + 4`,
/// once the map has an active imported navigation generation that replaces them.
#[reducer]
pub fn remove_legacy_navigation(
    ctx: &ReducerContext,
    map_id: u32,
    first_column: u16,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if !geometry_generation::imported_active(ctx, GeometryKind::Navigation, map_id) {
        return Err(format!(
            "map {map_id} has no active imported navigation generation, so its legacy navigation is still read"
        ));
    }
    let chunks = ctx.db.game_nav_chunk();
    let last_column = first_column.saturating_add(LEGACY_SWEEP_COLUMNS).min(1024);
    for cell_x in first_column..last_column {
        for cell_y in 0..1024 {
            chunks.key().delete(cell_key(map_id, cell_x, cell_y));
        }
    }
    Ok(())
}

/// One navigation cell a fixture writes or reads: `walk` holds `WALK_BYTES`, and `obs` is empty
/// or holds `OBS_BYTES`.
#[cfg(feature = "debug_reducers")]
#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq)]
pub struct NavigationFixtureCell {
    pub cell_x: u16,
    pub cell_y: u16,
    pub base_z: f32,
    pub walk: Vec<u8>,
    pub obs: Vec<u8>,
}

/// The navigation cell readers of `map_id` see at (`cell_x`, `cell_y`).
#[cfg(feature = "debug_reducers")]
pub(crate) fn fixture_cell(
    ctx: &ReducerContext,
    map_id: u32,
    cell_x: u16,
    cell_y: u16,
) -> Option<NavigationFixtureCell> {
    stored_cell(ctx, map_id, cell_x, cell_y).map(|cell| NavigationFixtureCell {
        cell_x,
        cell_y,
        base_z: cell.base_z,
        walk: cell.walk,
        obs: cell.obs,
    })
}

#[cfg(feature = "debug_reducers")]
fn fixture_generation(
    ctx: &ReducerContext,
    map_id: u32,
) -> Result<geometry_generation::GeometryGeneration, String> {
    let has_legacy_rows = ctx.db.game_nav_chunk().count() > 0;
    geometry_generation::fixture_generation(ctx, GeometryKind::Navigation, map_id, has_legacy_rows)
}

/// Writes `cells` into the fixture navigation generation of `map_id`, replacing a cell it already
/// holds, and leaves the navigation revision to the caller. Refuses a Shard that imported
/// navigation or still holds legacy navigation.
#[cfg(feature = "debug_reducers")]
pub(crate) fn put_fixture_cells(
    ctx: &ReducerContext,
    map_id: u32,
    cells: Vec<NavigationFixtureCell>,
) -> Result<(), String> {
    use geometry_generation::game_geometry_generation;
    if cells.is_empty() {
        return Ok(());
    }
    let mut generation = fixture_generation(ctx, map_id)?;
    let rows = ctx.db.game_navigation_cell();
    for fixture in cells {
        let key = cell_key(map_id, fixture.cell_x, fixture.cell_y);
        check_cell(map_id, key, &fixture.walk, &fixture.obs)?;
        if rows.by_generation_cell().delete((generation.id, key)) == 0 {
            generation.stored_cells += 1;
        }
        rows.insert(NavigationCell {
            generation_id: generation.id,
            key,
            base_z: fixture.base_z,
            walk: fixture.walk,
            obs: fixture.obs,
            polygons: None,
        });
    }
    generation.expected_cells = generation.stored_cells;
    ctx.db.game_geometry_generation().id().update(generation);
    Ok(())
}

/// Deletes `cells` from the fixture navigation generation of `map_id`, and the generation once it
/// holds none, so the map reads as one without navigation; leaves the navigation revision to the
/// caller. Refuses as `put_fixture_cells` does.
#[cfg(feature = "debug_reducers")]
pub(crate) fn remove_fixture_cells(
    ctx: &ReducerContext,
    map_id: u32,
    cells: &[(u16, u16)],
) -> Result<(), String> {
    use geometry_generation::game_geometry_generation;
    let mut generation = fixture_generation(ctx, map_id)?;
    let rows = ctx.db.game_navigation_cell();
    for &(cell_x, cell_y) in cells {
        let key = cell_key(map_id, cell_x, cell_y);
        let removed = rows.by_generation_cell().delete((generation.id, key)) as u32;
        generation.stored_cells = generation.stored_cells.saturating_sub(removed);
    }
    generation.expected_cells = generation.stored_cells;
    if generation.stored_cells == 0 {
        ctx.db.game_geometry_generation().id().delete(generation.id);
    } else {
        ctx.db.game_geometry_generation().id().update(generation);
    }
    Ok(())
}

/// Deletes every cell of the fixture navigation generation of `map_id`, and the generation, so the
/// map reads as one without navigation; leaves the navigation revision to the caller. Refuses as
/// `put_fixture_cells` does.
#[cfg(feature = "debug_reducers")]
pub(crate) fn clear_fixture_cells(ctx: &ReducerContext, map_id: u32) -> Result<(), String> {
    use geometry_generation::game_geometry_generation;
    let generation = fixture_generation(ctx, map_id)?;
    ctx.db
        .game_navigation_cell()
        .by_generation_cell()
        .delete(generation.id);
    ctx.db.game_geometry_generation().id().delete(generation.id);
    Ok(())
}

/// Clears the fixture navigation of `map_id` and changes the navigation revision once; see
/// `clear_fixture_cells`.
#[cfg(feature = "package_test_fixture")]
#[reducer]
pub fn debug_clear_navigation_cells(ctx: &ReducerContext, map_id: u32) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    clear_fixture_cells(ctx, map_id)?;
    record_change(ctx)
}

/// Writes fixture cells into the fixture navigation generation of `map_id` and changes the
/// navigation revision once; see `put_fixture_cells`.
#[cfg(feature = "package_test_fixture")]
#[reducer]
pub fn debug_put_navigation_cells(
    ctx: &ReducerContext,
    map_id: u32,
    cells: Vec<NavigationFixtureCell>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    put_fixture_cells(ctx, map_id, cells)?;
    record_change(ctx)
}

/// Writes fixture cells into the legacy navigation table, as a Shard imported before Geometry
/// Generations holds them.
#[cfg(feature = "package_test_fixture")]
#[reducer]
pub fn debug_put_legacy_navigation(
    ctx: &ReducerContext,
    map_id: u32,
    cells: Vec<NavigationFixtureCell>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    for fixture in cells {
        let key = cell_key(map_id, fixture.cell_x, fixture.cell_y);
        check_cell(map_id, key, &fixture.walk, &fixture.obs)?;
        ctx.db.game_nav_chunk().key().delete(key);
        ctx.db.game_nav_chunk().insert(NavChunk {
            key,
            map_id,
            cell_x: fixture.cell_x,
            cell_y: fixture.cell_y,
            base_z: fixture.base_z,
            walk: fixture.walk,
            obs: fixture.obs,
        });
    }
    Ok(())
}

use crate::vmap::game_vmap_nav_coverage;
use lyracore_shared::nav::NavCellData;

pub(crate) fn nav_enabled(ctx: &ReducerContext) -> bool {
    settings(ctx).nav_enabled
}

pub(crate) fn nav_coverage_enabled(ctx: &ReducerContext) -> bool {
    settings(ctx).nav_coverage_enabled
}

pub(crate) fn coverage_generation(ctx: &ReducerContext, map_id: u32) -> Option<u64> {
    if !nav_coverage_enabled(ctx) {
        return None;
    }
    let load =
        || crate::vmap::active_vmap_nav_coverage_manifest(ctx, map_id).map(|m| m.generation_id);
    CELL_CACHE.with(|cache| match cache.borrow_mut().as_mut() {
        Some(cache) => *cache.coverage.entry(map_id).or_insert_with(load),
        None => load(),
    })
}

fn merged_cell(terrain: Option<NavCellData>, coverage: Option<NavCellData>) -> Option<NavCellData> {
    match (terrain, coverage) {
        (Some(terrain), Some(coverage)) => Some(nav::merge_cells(&terrain, &coverage)),
        (Some(cell), None) | (None, Some(cell)) => Some(cell),
        (None, None) => None,
    }
}

fn fetcher(ctx: &ReducerContext, map_id: u32) -> impl FnMut(u16, u16) -> Option<NavCellData> + '_ {
    let generation = coverage_generation(ctx, map_id);
    move |cx, cy| cached_cell(ctx, map_id, generation, cx, cy).0
}

type CellKey = (u32, Option<u64>, u16, u16);

const CELL_CACHE_CELLS: usize = 4_096;

#[derive(Clone, Copy)]
pub(crate) struct Settings {
    nav_enabled: bool,
    nav_coverage_enabled: bool,
    pub vmap_enabled: bool,
}

#[derive(Default)]
struct CellCache {
    // The same immutable inputs guard both existing legs and new plans.
    // A missing revision or manifest is also stable for this query.
    revision: std::cell::OnceCell<Option<u64>>,
    coverage: HashMap<u32, Option<u64>>,
    settings: Option<Settings>,
    cells: HashMap<CellKey, (Option<NavCellData>, bool)>,
    terrain: HashMap<(Option<u64>, u64), Option<Rc<crate::terrain::TerrainCell>>>,
}

// A route samples the floor, collision and walkability at each step.
// These switches cannot change during the query, even on maps without data.
pub(crate) fn settings(ctx: &ReducerContext) -> Settings {
    let load = || {
        let config = crate::config::server_config(ctx);
        Settings {
            nav_enabled: config.nav_enabled,
            nav_coverage_enabled: config.nav_coverage_enabled,
            vmap_enabled: config.vmap_enabled,
        }
    };
    CELL_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        match cache.as_mut() {
            Some(cache) => *cache.settings.get_or_insert_with(load),
            None => crate::pass::with_catalogue(|c| *c.settings.get_or_insert_with(load))
                .unwrap_or_else(load),
        }
    })
}

thread_local! {
    static CELL_CACHE: RefCell<Option<CellCache>> =
        const { RefCell::new(None) };
}

// Only another reducer writes navigation cells or coverage or changes the active generation, so a
// cell or an active generation read once stays valid for the scope.
pub(crate) fn with_cell_cache<T>(query: impl FnOnce() -> T) -> T {
    struct RestoreCache(Option<CellCache>);
    impl Drop for RestoreCache {
        fn drop(&mut self) {
            CELL_CACHE.with(|cache| *cache.borrow_mut() = self.0.take());
        }
    }
    let _restore = RestoreCache(CELL_CACHE.with(|cache| cache.replace(Some(CellCache::default()))));
    crate::geometry_generation::with_active_generations(query)
}

// A terrain import, fixture change or generation switch runs in another
// reducer. Cache the raw tile, including absence, but sample each coordinate
// separately. Dynamic model floors and collisions never enter this cache.
pub(crate) fn sample_terrain<T>(
    generation: Option<u64>,
    key: u64,
    load: impl FnOnce() -> Option<Rc<crate::terrain::TerrainCell>>,
    sample: impl FnOnce(&crate::terrain::TerrainCell) -> Option<T>,
) -> Option<T> {
    CELL_CACHE.with_borrow_mut(|cache| {
        let Some(cache) = cache else {
            return sample(&*load()?);
        };
        let tiles = &mut cache.terrain;
        if tiles.len() >= CELL_CACHE_CELLS && !tiles.contains_key(&(generation, key)) {
            return sample(&*load()?);
        }
        let tile = tiles.entry((generation, key)).or_insert_with(load);
        sample(tile.as_ref()?)
    })
}

fn cached_cell(
    ctx: &ReducerContext,
    map_id: u32,
    generation: Option<u64>,
    cx: u16,
    cy: u16,
) -> (Option<NavCellData>, bool) {
    let key = (map_id, generation, cx, cy);
    if let Some(hit) = CELL_CACHE.with(|cache| cache.borrow().as_ref()?.cells.get(&key).cloned()) {
        return hit;
    }
    let cell = fetch_cell(ctx, map_id, generation, cx, cy);
    CELL_CACHE.with(|cache| {
        if let Some(cache) = cache.borrow_mut().as_mut() {
            let cells = &mut cache.cells;
            if cells.len() == CELL_CACHE_CELLS {
                cells.clear();
            }
            cells.insert(key, cell.clone());
        }
    });
    cell
}

fn fetch_cell(
    ctx: &ReducerContext,
    map_id: u32,
    generation: Option<u64>,
    cx: u16,
    cy: u16,
) -> (Option<NavCellData>, bool) {
    let key = cell_key(map_id, cx, cy);
    let terrain = stored_cell(ctx, map_id, cx, cy);
    let coverage = generation.and_then(|generation_id| {
        ctx.db
            .game_vmap_nav_coverage()
            .by_generation_cell()
            .filter((generation_id, key))
            .next()
    });
    let matching = coverage.as_ref().is_some_and(|c| {
        c.map_id == map_id
            && c.cell_x == cx
            && c.cell_y == cy
            && c.walk.len() == WALK_BYTES
            && (c.obs.is_empty() || c.obs.len() == OBS_BYTES)
    });
    let coverage = coverage.map(|c| NavCellData {
        base_z: c.base_z,
        walk: c.walk,
        obs: c.obs,
    });
    (merged_cell(terrain, coverage), matching)
}

// WorldObject::IsWithinLOSInMap aims at GetLosCheckPosition. Point
// destinations instead use IsWithinLOS's default two-yard target height.
fn sight_ray(
    from: (f32, f32, f32),
    to: (f32, f32, f32),
    height: f32,
    unit_target: bool,
) -> ([f32; 3], [f32; 3]) {
    (
        [from.0, from.1, from.2 + height],
        [to.0, to.1, to.2 + if unit_target { 1.0 } else { 2.0 }],
    )
}

pub(crate) fn unit_los(
    ctx: &ReducerContext,
    source: &crate::WorldEntity,
    from: (f32, f32, f32),
    target: u64,
    to: (f32, f32, f32),
) -> bool {
    use crate::combat::reach::{bounding_radius, collision_height};
    let clear = raised_los(
        ctx,
        source.map_id,
        source.instance_id,
        from,
        to,
        || collision_height(ctx, source),
        target != 0,
    );
    // Overlapping units see each other. Defer model reads until a ray
    // actually fails, so clear sight doesn't require both bounding radii.
    clear
        || target != 0
            && crate::pass::unit(ctx, target).is_some_and(|other| {
                let radii = bounding_radius(ctx, source) + bounding_radius(ctx, &other);
                (from.0 - to.0).powi(2) + (from.1 - to.1).powi(2) + (from.2 - to.2).powi(2)
                    < radii * radii
            })
}

/// Dynamic objects and game objects have a one-yard eye height.
pub(crate) fn object_to_unit_los(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    from: (f32, f32, f32),
    to: (f32, f32, f32),
) -> bool {
    raised_los(ctx, map, instance, from, to, || 1.0, true)
}

fn raised_los(
    ctx: &ReducerContext,
    map: u32,
    instance: u64,
    from: (f32, f32, f32),
    to: (f32, f32, f32),
    height: impl FnOnce() -> f32,
    unit_target: bool,
) -> bool {
    if crate::vmap::rays_enabled(ctx) {
        let (a, b) = sight_ray(from, to, height(), unit_target);
        if crate::vmap::los_ray(ctx, map, instance, a, b).is_some() {
            return false;
        }
    }
    grid_los(ctx, map, from, to)
}

pub(crate) fn has_los(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    a: (f32, f32, f32),
    b: (f32, f32, f32),
) -> bool {
    if crate::vmap::los_ray(ctx, map_id, instance_id, [a.0, a.1, a.2], [b.0, b.1, b.2]).is_some() {
        return false;
    }
    grid_los(ctx, map_id, a, b)
}

// The legacy grid adds its own eye height to ground coordinates.
fn grid_los(ctx: &ReducerContext, map_id: u32, a: (f32, f32, f32), b: (f32, f32, f32)) -> bool {
    if crate::vmap::vmap_enabled(ctx, map_id) || !nav_enabled(ctx) {
        return true;
    }
    lyracore_shared::nav::has_los(&mut fetcher(ctx, map_id), a, b)
}

pub(crate) const LEG_MAX_EXPANSIONS: u32 = 16_384;

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub enum RouteStatus {
    Complete,
    Partial,
    Blocked,
    Direct,
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(has_packages),
    allow(dead_code, reason = "retained Package API route value")
)]
pub enum CoverageEvidence {
    Unknown,
    VerifiedCells(VerifiedRouteCells),
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub struct VerifiedRouteCells {
    pub generation_id: u64,
    pub checked_cells: u32,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy, Debug, PartialEq)]
pub struct RoutePoint {
    pub x: f32,
    pub y: f32,
}

impl From<(f32, f32)> for RoutePoint {
    fn from((x, y): (f32, f32)) -> Self {
        Self { x, y }
    }
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq)]
pub struct RouteClip {
    pub attempted: RoutePoint,
    pub hit: RoutePoint,
}

#[derive(spacetimedb::SpacetimeType, Clone, Debug, PartialEq)]
#[cfg_attr(
    not(has_packages),
    allow(dead_code, reason = "retained Package API route value")
)]
pub struct RouteStep {
    pub from: RoutePoint,
    pub endpoint: RoutePoint,
    pub first_waypoint: Option<RoutePoint>,
    pub status: RouteStatus,
    pub expansions: u32,
    pub clipping: Option<RouteClip>,
    pub coverage: CoverageEvidence,
}

#[cfg_attr(
    not(has_packages),
    allow(dead_code, reason = "retained Package API route value")
)]
pub struct RoutePath {
    pub step: RouteStep,
    pub points: Vec<(f32, f32, f32)>,
}

impl RoutePath {
    fn charge_status(
        &self,
        target: PathPoint,
        mut floor: impl FnMut(PathPoint) -> Option<f32>,
        clear: impl FnOnce(PathPoint, PathPoint) -> bool,
    ) -> RouteStatus {
        let goal = (target.0, target.1, floor(target).unwrap_or(target.2));
        // A complete grid plan can lose its end during collision, floor or wire sampling.
        if self.reaches(goal) {
            return self.step.status.clone();
        }
        let Some(&end) = self.points.last() else {
            return RouteStatus::Blocked;
        };
        if clear(goal, end)
            && ((end.2 - goal.2).abs() <= nav::WALK_STEP_UP
                || floor_along(goal, end, nav::WALK_STEP_UP, floor).is_some())
        {
            RouteStatus::Partial
        } else {
            RouteStatus::Blocked
        }
    }

    /// Whether nothing stopped the points from `start` before they were as long as one walk can be.
    pub(crate) fn fills_a_walk(&self, start: PathPoint) -> bool {
        use lyracore_shared::movement_path::{length, MAX_DISTANCE, MAX_POINTS};
        // On a slope the last sample can be too long for what is left.
        let least = MAX_DISTANCE - 2.0 * lyracore_shared::terrain::QUAD;
        let full = self.points.len() == MAX_POINTS || length(start, &self.points) >= least;
        self.step.status != RouteStatus::Blocked && self.step.clipping.is_none() && full
    }

    /// Whether the points end at `goal`, on its floor.
    pub(crate) fn reaches(&self, goal: PathPoint) -> bool {
        matches!(
            self.step.status,
            RouteStatus::Complete | RouteStatus::Direct
        ) && self.step.clipping.is_none()
            && self.points.last().is_some_and(|&(x, y, z)| {
                (x - goal.0).hypot(y - goal.1) < 0.01 && (z - goal.2).abs() <= nav::WALK_STEP_UP
            })
    }
}

impl RouteStep {
    pub(crate) fn unmoved(at: (f32, f32)) -> Self {
        Self {
            from: at.into(),
            endpoint: at.into(),
            first_waypoint: None,
            status: RouteStatus::Blocked,
            expansions: 0,
            clipping: None,
            coverage: CoverageEvidence::Unknown,
        }
    }
}

/// Finite inputs, a non-negative `stop_dist`, and both ends on the navigation grid.
fn route_query_is_valid(cur: (f32, f32), dest: (f32, f32), stop_dist: f32, values: &[f32]) -> bool {
    [cur.0, cur.1, dest.0, dest.1, stop_dist]
        .iter()
        .chain(values)
        .all(|value| value.is_finite())
        && stop_dist >= 0.0
        && [cur.0, cur.1, dest.0, dest.1]
            .iter()
            .all(|&value| cell_index(value).is_some())
}

/// The cells one route query reads, and whether verified coverage backs all of them.
struct RouteCells<'a> {
    ctx: &'a ReducerContext,
    map_id: u32,
    generation: Option<u64>,
    checked: std::collections::BTreeSet<(u16, u16)>,
    all_covered: bool,
}

impl<'a> RouteCells<'a> {
    fn new(ctx: &'a ReducerContext, map_id: u32, nav_enabled: bool) -> Self {
        let generation = nav_enabled
            .then(|| coverage_generation(ctx, map_id))
            .flatten();
        Self {
            ctx,
            map_id,
            generation,
            checked: std::collections::BTreeSet::new(),
            all_covered: generation.is_some(),
        }
    }

    fn fetch(&mut self, cx: u16, cy: u16) -> Option<NavCellData> {
        let (cell, covered) = cached_cell(self.ctx, self.map_id, self.generation, cx, cy);
        self.checked.insert((cx, cy));
        self.all_covered &= covered;
        cell
    }

    /// Plans a leg from `cur`, reading its own cell first.
    fn search(
        &mut self,
        cur: (f32, f32),
        dest: (f32, f32),
        stop_dist: f32,
        max_expansions: u32,
    ) -> (RouteStatus, u32, Vec<(f32, f32)>) {
        if let (Some(cx), Some(cy)) = (cell_index(cur.0), cell_index(cur.1)) {
            self.fetch(cx, cy);
        }
        let search = search::plan(
            self.map_id,
            &mut |cx, cy| self.fetch(cx, cy),
            cur,
            dest,
            stop_dist,
            max_expansions,
        );
        match search.outcome {
            nav::LegOutcome::Complete(path) => (RouteStatus::Complete, search.expansions, path),
            nav::LegOutcome::Partial(path) => (RouteStatus::Partial, search.expansions, path),
            nav::LegOutcome::Blocked => (RouteStatus::Blocked, search.expansions, Vec::new()),
        }
    }

    fn evidence(&self) -> CoverageEvidence {
        match self.generation {
            Some(generation_id) if self.all_covered && !self.checked.is_empty() => {
                CoverageEvidence::VerifiedCells(VerifiedRouteCells {
                    generation_id,
                    checked_cells: self.checked.len() as u32,
                })
            }
            _ => CoverageEvidence::Unknown,
        }
    }
}

#[cfg_attr(
    not(has_packages),
    allow(dead_code, reason = "retained Package API operation")
)]
pub(crate) fn route_path(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    start: (f32, f32, f32),
    destination: (f32, f32, f32),
    stop_dist: f32,
) -> RoutePath {
    route_path_with_budget(
        ctx,
        map_id,
        instance_id,
        start,
        destination,
        stop_dist,
        LEG_MAX_EXPANSIONS,
    )
}

#[cfg_attr(
    not(has_packages),
    allow(dead_code, reason = "retained Package API operation")
)]
pub(crate) fn route_path_with_budget(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    start: (f32, f32, f32),
    destination: (f32, f32, f32),
    stop_dist: f32,
    max_expansions: u32,
) -> RoutePath {
    sample_route(
        ctx,
        map_id,
        instance_id,
        start,
        destination,
        stop_dist,
        Sampling::Walk(max_expansions),
    )
}

enum Sampling {
    Walk(u32),
    Wander,
    Scripted(Slopes),
}

pub(crate) fn scripted_path(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    start: (f32, f32, f32),
    destination: (f32, f32, f32),
    slopes: Slopes,
) -> RoutePath {
    sample_route(
        ctx,
        map_id,
        instance_id,
        start,
        destination,
        0.0,
        Sampling::Scripted(slopes),
    )
}

// PathFinder::getSteerTarget keeps the current Z for the steering vector.
// findSmoothPath advances four two-yard steps at distance, one near the
// corner, and snaps to the end inside SMOOTH_PATH_SLOP.
fn steering_stride(distance: f32) -> f32 {
    if distance < 8.0 {
        2.0
    } else {
        8.0
    }
}

fn script_step(distance: f32) -> f32 {
    let step = steering_stride(distance);
    if distance - step < 0.4 {
        distance
    } else {
        step
    }
}

#[test]
fn point_paths_keep_unpacked_vertices_until_the_packet_is_written() {
    assert_eq!(script_step(14.35), 8.0);
    assert_eq!(script_step(6.35), 2.0);
    assert_eq!(script_step(2.35), 2.35);
    let raw = [(1.1, 1.1, 0.0), (3.0, 0.0, 0.0)];
    let from = (0.0, 0.0, 0.0);
    let fitted = fit_wire_path(from, &raw, true, |_, _| true).unwrap();
    assert_eq!(fitted, raw);
    assert_ne!(fit_wire_path(from, &raw, false, |_, _| true).unwrap(), raw);
}

fn sample_route(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    start: (f32, f32, f32),
    destination: (f32, f32, f32),
    stop_dist: f32,
    sampling: Sampling,
) -> RoutePath {
    let max_expansions = match sampling {
        Sampling::Walk(budget) => budget,
        Sampling::Scripted(_) | Sampling::Wander => LEG_MAX_EXPANSIONS,
    };
    use lyracore_shared::movement_path::{self, MAX_DISTANCE, MAX_POINTS};
    let cur = (start.0, start.1);
    let dest = (destination.0, destination.1);
    let mut result = RoutePath {
        step: RouteStep::unmoved(cur),
        points: Vec::new(),
    };
    if !route_query_is_valid(cur, dest, stop_dist, &[start.2, destination.2]) {
        return result;
    }
    let enabled = nav_enabled(ctx);
    let mut cells = RouteCells::new(ctx, map_id, enabled);
    let mut planned = if enabled {
        let _timer = crate::creatures::cycle::profile::span("idle.search");
        let (status, expansions, points) =
            cells.search(cur, dest, stop_dist, max_expansions.min(LEG_MAX_EXPANSIONS));
        result.step.status = status;
        result.step.expansions = expansions;
        points
    } else {
        result.step.status = RouteStatus::Direct;
        vec![chase_step(
            cur.0,
            cur.1,
            dest.0,
            dest.1,
            MAX_DISTANCE,
            stop_dist,
        )]
    };
    // A clear coarse grid can still cross a hole in the polygon mesh.
    // Grid-only imports and long legs outside the polygon query budget
    // keep their grid route. Missing endpoint tiles already take the
    // PathFinder.cpp:99–105 shortcut in creatures::leg::route_to.
    let mut fallback_end = destination;
    let mut steered = 0;
    if enabled && planned.as_slice() == [dest] {
        if let Sampling::Scripted(slopes) = sampling {
            if let Some(corridor) =
                random::corners(ctx, map_id, start.into(), destination.into(), slopes)
            {
                result.step.status = corridor.status;
                fallback_end = corridor.end.into();
                // Intermediate vertices are already full steering steps.
                // Do not subdivide a rounded 7.999-yard stride into four.
                steered = corridor.points.len().saturating_sub(1);
                planned = corridor.points;
            }
        }
    }
    result.step.first_waypoint = planned.first().copied().map(RoutePoint::from);
    let mut fetch = |cx, cy| cells.fetch(cx, cy);
    let mut from = start;
    let mut remaining = MAX_DISTANCE;
    'route: for (index, point) in planned.into_iter().enumerate() {
        while (point.0 - from.0).hypot(point.1 - from.1) >= 0.01 {
            if result.points.len() == MAX_POINTS || remaining < 0.01 {
                break 'route;
            }
            let spacing = match sampling {
                Sampling::Scripted(_) if index < steered => remaining,
                Sampling::Walk(_) => lyracore_shared::terrain::QUAD,
                Sampling::Scripted(_) | Sampling::Wander => {
                    script_step((point.0 - from.0).hypot(point.1 - from.1))
                }
            };
            let sample =
                sample_walking_step((from.0, from.1), point, remaining.min(spacing), |stepped| {
                    let floor = crate::creatures::cycle::profile::span("idle.floor");
                    let attempted_z = crate::terrain::walking_z(
                        ctx,
                        map_id,
                        instance_id,
                        stepped.0,
                        stepped.1,
                        from.2,
                        height_on_segment(start, fallback_end, stepped),
                    );
                    crate::creatures::cycle::profile::end(floor);
                    let _timer = crate::creatures::cycle::profile::span("idle.collision");
                    let attempted = (stepped.0, stepped.1, attempted_z);
                    let (endpoint, clipping) =
                        step_gate_with_fetch(ctx, map_id, instance_id, from, attempted, &mut fetch);
                    WalkingStep {
                        attempted,
                        endpoint,
                        clipping,
                    }
                });
            let stepped = (sample.attempted.0, sample.attempted.1);
            let attempted_z = sample.attempted.2;
            let endpoint = sample.endpoint;
            let clipping = sample.clipping;
            let endpoint = if enabled {
                nav::walkable_prefix(&mut fetch, (from.0, from.1), endpoint)
            } else {
                endpoint
            };
            result.step.clipping = clipping;
            if (endpoint.0 - from.0).hypot(endpoint.1 - from.1) < 0.01 {
                break 'route;
            }
            let z = height_on_segment(from, (stepped.0, stepped.1, attempted_z), endpoint);
            let next = (endpoint.0, endpoint.1, z);
            let travelled = movement_path::distance(from, next);
            if !travelled.is_finite() || travelled > remaining + 0.01 {
                break 'route;
            }
            remaining -= travelled;
            result.points.push(next);
            from = next;
            let shortened = endpoint != stepped || result.step.clipping.is_some();
            if shortened {
                break 'route;
            }
        }
    }
    if let Some(points) = fit_wire_path(
        start,
        &result.points,
        matches!(sampling, Sampling::Scripted(_) | Sampling::Wander),
        |from, to| {
            segment_clear_with_fetch(ctx, map_id, instance_id, from, to, enabled, &mut fetch)
        },
    ) {
        result.points = points;
    } else {
        result.points.truncate(1);
    }
    if let Some(last) = result.points.last() {
        result.step.endpoint = (last.0, last.1).into();
    }
    result.step.coverage = cells.evidence();
    result
}

#[cfg_attr(
    not(has_packages),
    allow(dead_code, reason = "retained Package API route value")
)]
struct WalkingStep {
    attempted: (f32, f32, f32),
    endpoint: (f32, f32),
    clipping: Option<RouteClip>,
}

// A shortened probe must clear the original collision point to avoid eroding walls.
#[cfg_attr(
    not(has_packages),
    allow(dead_code, reason = "retained Package API operation")
)]
fn sample_walking_step(
    from: (f32, f32),
    towards: (f32, f32),
    max_reach: f32,
    mut sample: impl FnMut((f32, f32)) -> WalkingStep,
) -> WalkingStep {
    let distance = (towards.0 - from.0).hypot(towards.1 - from.1);
    let mut reach = max_reach.min(distance);
    let point = |reach| {
        if reach >= distance {
            towards
        } else {
            chase_step(from.0, from.1, towards.0, towards.1, reach, 0.0)
        }
    };
    let original = sample(point(reach));
    let Some(clip) = &original.clipping else {
        return original;
    };
    let hit_distance = (clip.hit.x - from.0).hypot(clip.hit.y - from.1);
    let minimum = lyracore_shared::nav::NAV_RES * 0.5;
    while reach > minimum {
        reach = (reach * 0.5).max(minimum);
        let stepped = point(reach);
        if (stepped.0 - from.0).hypot(stepped.1 - from.1) <= hit_distance + 0.01 {
            break;
        }
        let shorter = sample(stepped);
        if shorter.clipping.is_none() {
            return shorter;
        }
    }
    original
}

#[cfg_attr(
    not(has_packages),
    allow(dead_code, reason = "retained Package API operation")
)]
fn fit_wire_path(
    start: (f32, f32, f32),
    raw: &[(f32, f32, f32)],
    keep_vertices: bool,
    mut clear: impl FnMut((f32, f32, f32), (f32, f32, f32)) -> bool,
) -> Option<Vec<(f32, f32, f32)>> {
    use lyracore_shared::movement_path;
    let points = movement_path::wire_points(raw)?;
    let destination = *points.last()?;
    let mut checks = 0;
    let mut gate = |from, to| {
        checks += 1;
        checks <= 512 && clear(from, to)
    };
    // Raw vertices go straight to the encoder. A normalized or fitted
    // route must instead clear the position produced by re-encoding.
    let keep_raw = keep_vertices && raw.len() == points.len();
    let mut from = start;
    if points.iter().enumerate().all(|(i, &to)| {
        let to = if keep_raw && i + 1 < raw.len() {
            let Some(decoded) = movement_path::decoded_point(destination, raw[i]) else {
                return false;
            };
            decoded
        } else {
            to
        };
        let accepted = gate(from, to);
        from = to;
        accepted
    }) {
        // MoveSpline times the original vertices when their packed copy
        // clears collision checks without needing a different route.
        return Some(if keep_raw { raw.to_vec() } else { points });
    }
    let offsets = [
        (0.0, 0.0),
        (0.25, 0.0),
        (-0.25, 0.0),
        (0.0, 0.25),
        (0.0, -0.25),
        (0.25, 0.25),
        (0.25, -0.25),
        (-0.25, 0.25),
        (-0.25, -0.25),
    ];
    let mut routes = vec![(vec![start], 0.0f32)];
    for point in &points[..points.len() - 1] {
        let mut next_routes = Vec::new();
        for (x, y) in offsets {
            let candidate = (point.0 + x, point.1 + y, point.2);
            if candidate == destination {
                continue;
            }
            let Some(candidate) = movement_path::wire_point(destination, candidate) else {
                continue;
            };
            if let Some((route, cost)) = routes.iter().find(|(route, _)| {
                gate(
                    *route.last().expect("a fitted route includes its start"),
                    candidate,
                )
            }) {
                let mut route = route.clone();
                route.push(candidate);
                next_routes.push((route, cost + x * x + y * y));
            }
        }
        if next_routes.is_empty() {
            return None;
        }
        next_routes.sort_by(|a, b| a.1.total_cmp(&b.1));
        routes = next_routes;
    }
    let (mut route, _) = routes.into_iter().find(|(route, _)| {
        gate(
            *route.last().expect("a fitted route includes its start"),
            destination,
        )
    })?;
    route.remove(0);
    route.push(destination);
    Some(route)
}

fn segment_clear_with_fetch(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    from: (f32, f32, f32),
    to: (f32, f32, f32),
    enabled: bool,
    fetch: &mut impl FnMut(u16, u16) -> Option<NavCellData>,
) -> bool {
    let end = (to.0, to.1);
    let start = (from.0, from.1);
    let (stepped, clipping) = step_gate_with_fetch(ctx, map_id, instance_id, from, to, fetch);
    clipping.is_none()
        && stepped == end
        && (!enabled || nav::walkable_prefix(fetch, start, end) == end)
}

pub(crate) fn route_segment_clear(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    from: (f32, f32, f32),
    to: (f32, f32, f32),
) -> bool {
    segment_clear_with_fetch(
        ctx,
        map_id,
        instance_id,
        from,
        to,
        nav_enabled(ctx),
        &mut fetcher(ctx, map_id),
    )
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(
    not(has_packages),
    allow(dead_code, reason = "retained Package API operation")
)]
pub(crate) fn route_step(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    cur: (f32, f32),
    dest: (f32, f32),
    max_step: f32,
    stop_dist: f32,
    z: f32,
) -> RouteStep {
    let mut result = RouteStep::unmoved(cur);
    if !route_query_is_valid(cur, dest, stop_dist, &[max_step, z]) || max_step < 0.0 {
        return result;
    }
    let enabled = nav_enabled(ctx);
    let mut cells = RouteCells::new(ctx, map_id, enabled);
    let attempted = if enabled {
        let (status, expansions, path) = cells.search(cur, dest, stop_dist, LEG_MAX_EXPANSIONS);
        result.status = status;
        result.expansions = expansions;
        result.first_waypoint = path.first().copied().map(RoutePoint::from);
        result.first_waypoint.map_or(cur, |wp| {
            chase_step(cur.0, cur.1, wp.x, wp.y, max_step, 0.0)
        })
    } else {
        result.status = RouteStatus::Direct;
        chase_step(cur.0, cur.1, dest.0, dest.1, max_step, stop_dist)
    };
    let mut fetch = |cx, cy| cells.fetch(cx, cy);
    let (endpoint, clipping) = step_gate_with_fetch(
        ctx,
        map_id,
        instance_id,
        (cur.0, cur.1, z),
        (attempted.0, attempted.1, z),
        &mut fetch,
    );
    result.endpoint = if enabled {
        nav::walkable_prefix(&mut fetch, cur, endpoint)
    } else {
        endpoint
    }
    .into();
    result.clipping = clipping;
    result.coverage = cells.evidence();
    result
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn nav_step(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    cur: (f32, f32),
    dest: (f32, f32),
    max_step: f32,
    stop_dist: f32,
    z: f32,
) -> (f32, f32) {
    nav_step_within(
        ctx,
        map_id,
        instance_id,
        cur,
        dest,
        (max_step, stop_dist),
        z,
        LEG_MAX_EXPANSIONS,
    )
    .0
}

/// Steps toward `dest` with at most `max_expansions` path-search nodes; returns the nodes spent.
#[allow(clippy::too_many_arguments)]
pub(crate) fn nav_step_within(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    cur: (f32, f32),
    dest: (f32, f32),
    (max_step, stop_dist): (f32, f32),
    z: f32,
    max_expansions: u32,
) -> ((f32, f32), u32) {
    let (stepped, expansions) = if !nav_enabled(ctx) {
        (
            chase_step(cur.0, cur.1, dest.0, dest.1, max_step, stop_dist),
            0,
        )
    } else {
        let _timer = crate::creatures::cycle::profile::span("idle.step_search");
        let search = lyracore_shared::nav::find_leg_in_range_ex(
            &mut fetcher(ctx, map_id),
            cur,
            dest,
            stop_dist,
            max_expansions,
        );
        let stepped = match search.outcome {
            nav::LegOutcome::Complete(path) | nav::LegOutcome::Partial(path) => {
                let wp = path[0];
                chase_step(cur.0, cur.1, wp.0, wp.1, max_step, 0.0)
            }
            nav::LegOutcome::Blocked => {
                chase_step(cur.0, cur.1, dest.0, dest.1, max_step, stop_dist)
            }
        };
        (stepped, search.expansions)
    };
    let _timer = crate::creatures::cycle::profile::span("idle.step_collision");
    (
        step_gate(ctx, map_id, instance_id, cur, stepped, z),
        expansions,
    )
}

const GATE_CLEARANCE_YD: f32 = 1.0;

fn step_gate(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    cur: (f32, f32),
    stepped: (f32, f32),
    z: f32,
) -> (f32, f32) {
    let mut fetch = None;
    step_gate_with_fetch(
        ctx,
        map_id,
        instance_id,
        (cur.0, cur.1, z),
        (stepped.0, stepped.1, z),
        &mut |cx, cy| fetch.get_or_insert_with(|| fetcher(ctx, map_id))(cx, cy),
    )
    .0
}

fn step_gate_with_fetch(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    cur: (f32, f32, f32),
    stepped: (f32, f32, f32),
    fetch: &mut impl FnMut(u16, u16) -> Option<NavCellData>,
) -> ((f32, f32), Option<RouteClip>) {
    gate_step(cur, stepped, |from, to| {
        let exact = crate::vmap::collision_ray(ctx, map_id, instance_id, from, to);
        let grid = if !crate::vmap::vmap_enabled(ctx, map_id) && nav_enabled(ctx) {
            // The grid query adds eye height itself; pass foot height here.
            lyracore_shared::nav::step_hit(fetch, cur, stepped)
                .map(|p| [p.0, p.1, height_on_segment(from.into(), to.into(), p)])
        } else {
            None
        };
        crate::vmap::nearest_hit(from, exact, grid).map(|p| (p[0], p[1]))
    })
}

fn height_on_segment(from: (f32, f32, f32), to: (f32, f32, f32), at: (f32, f32)) -> f32 {
    let length = (to.0 - from.0).hypot(to.1 - from.1);
    let fraction = ((at.0 - from.0).hypot(at.1 - from.1) / length.max(0.001)).min(1.0);
    from.2 + (to.2 - from.2) * fraction
}

fn gate_step(
    cur: (f32, f32, f32),
    stepped: (f32, f32, f32),
    mut collision: impl FnMut([f32; 3], [f32; 3]) -> Option<(f32, f32)>,
) -> ((f32, f32), Option<RouteClip>) {
    if stepped == cur {
        return ((stepped.0, stepped.1), None);
    }
    let probe_height = lyracore_shared::nav::WALK_STEP_UP;
    let hit = collision(
        [cur.0, cur.1, cur.2 + probe_height],
        [stepped.0, stepped.1, stepped.2 + probe_height],
    );
    match hit {
        Some((hx, hy)) => {
            let (dx, dy) = (hx - cur.0, hy - cur.1);
            let hit_dist = (dx * dx + dy * dy).sqrt();
            let land_dist = hit_dist - GATE_CLEARANCE_YD;
            let endpoint = if land_dist <= 0.0 {
                (cur.0, cur.1)
            } else {
                (
                    cur.0 + dx / hit_dist * land_dist,
                    cur.1 + dy / hit_dist * land_dist,
                )
            };
            (
                endpoint,
                Some(RouteClip {
                    attempted: (stepped.0, stepped.1).into(),
                    hit: (hx, hy).into(),
                }),
            )
        }
        None => ((stepped.0, stepped.1), None),
    }
}

#[cfg(feature = "debug_reducers")]
pub(crate) fn debug_find_leg(
    ctx: &ReducerContext,
    map_id: u32,
    from: (f32, f32),
    to: (f32, f32),
) -> String {
    let coverage = match coverage_generation(ctx, map_id) {
        Some(generation_id) => format!("coverage=generation:{generation_id}"),
        None => "coverage=off".to_string(),
    };
    match lyracore_shared::nav::find_leg_ex(&mut fetcher(ctx, map_id), from, to, LEG_MAX_EXPANSIONS)
    {
        None => format!("{coverage} budget={LEG_MAX_EXPANSIONS} None(fallback straight)"),
        Some((path, expanded, complete)) => {
            let pts: Vec<String> = path
                .iter()
                .map(|p| format!("({:.1},{:.1})", p.0, p.1))
                .collect();
            format!(
                "{coverage} budget={LEG_MAX_EXPANSIONS} path[{}] expansions={} complete={} {}",
                path.len(),
                expanded,
                complete,
                pts.join(" ")
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::nav::{walk_get, walk_set, OBS_BYTES, OBS_NONE, WALK_BYTES};

    #[test]
    fn sight_clears_the_floor_but_still_hits_a_wall() {
        use lyracore_shared::vmap::segment_tri_hit;
        let floor = [[-1., -1., 0.], [4., -1., 0.], [-1., 4., 0.]];
        let wall = [[1., -2., 0.], [1., 2., 0.], [1., 0., 3.]];
        let from = (0., 0., -0.02);
        let to = (2., 0., 0.06);
        assert!(segment_tri_hit(from.into(), to.into(), floor).is_some());
        let (eye, aim) = sight_ray(from, to, 1.5, true);
        assert_eq!(eye[2], 1.48);
        assert_eq!(aim[2], 1.06);
        assert!(segment_tri_hit(eye, aim, floor).is_none());
        assert!(segment_tri_hit(eye, aim, wall).is_some());
        assert_eq!(sight_ray(from, to, 1.5, false).1[2], 2.06);
    }

    #[test]
    fn walking_samples_climb_close_stairs_without_reducing_wall_clearance() {
        use lyracore_shared::vmap::{cast_ray, RayFlavor, TriClass, VmapTri};
        let from = (1200.0, 1200.0, 50.0);
        for wall in [false, true] {
            let mut triangles = Vec::new();
            for (x, height) in [(1200.125, 0.8), (1200.375, if wall { 4.0 } else { 1.6 })] {
                for verts in [
                    [
                        [x, 1199.0, 50.0],
                        [x, 1201.0, 50.0],
                        [x, 1201.0, 50.0 + height],
                    ],
                    [
                        [x, 1199.0, 50.0],
                        [x, 1201.0, 50.0 + height],
                        [x, 1199.0, 50.0 + height],
                    ],
                ] {
                    triangles.push(VmapTri {
                        verts,
                        class: TriClass::M2,
                    });
                }
            }
            let sample = |point: (f32, f32)| {
                let z = if !wall && point.0 >= 1200.375 {
                    51.6
                } else if point.0 >= 1200.125 && point.0 < 1200.375 {
                    50.8
                } else {
                    50.0
                };
                let attempted = (point.0, point.1, z);
                let (endpoint, clipping) = gate_step(from, attempted, |a, b| {
                    cast_ray(
                        &mut |_, _| Some(triangles.clone()),
                        a,
                        b,
                        RayFlavor::Collision,
                    )
                    .map(|hit| (hit[0], hit[1]))
                });
                WalkingStep {
                    attempted,
                    endpoint,
                    clipping,
                }
            };
            let step = sample_walking_step((from.0, from.1), (1204.0, 1200.0), 4.0, sample);
            if wall {
                assert_eq!(step.endpoint, (from.0, from.1));
                assert!(step.clipping.is_some());
            } else {
                assert!(step.endpoint.0 > 1200.375);
                assert_eq!(step.attempted.2, 51.6);
                assert!(step.clipping.is_none());
            }
        }
    }

    #[test]
    fn blocked_walking_samples_retain_the_original_collision_and_progress() {
        let step = sample_walking_step((1200.0, 1200.0), (1204.0, 1200.0), 4.0, |point| {
            let attempted = (point.0, point.1, 50.0);
            let (endpoint, clipping) = gate_step((1200.0, 1200.0, 50.0), attempted, |_, _| {
                Some((1203.0, 1200.0))
            });
            WalkingStep {
                attempted,
                endpoint,
                clipping,
            }
        });
        assert_eq!(step.endpoint, (1202.0, 1200.0));
        assert_eq!(step.clipping.unwrap().attempted, (1204.0, 1200.0).into());
    }

    #[test]
    fn collision_evidence_retains_the_attempt_when_the_step_cannot_advance() {
        let from = (0.0, 0.0);
        let attempted = (5.0, 0.0);
        let hit = (0.5, 0.0);
        let (endpoint, clipping) = gate_step(
            (from.0, from.1, 80.0),
            (attempted.0, attempted.1, 80.0),
            |_, _| Some(hit),
        );
        assert_eq!(endpoint, from);
        assert_eq!(
            clipping,
            Some(RouteClip {
                attempted: attempted.into(),
                hit: hit.into()
            })
        );
    }

    #[test]
    fn collision_evidence_retains_progress_before_the_hit() {
        let from = (0.0, 0.0);
        let attempted = (5.0, 0.0);
        let hit = (3.0, 0.0);
        let (endpoint, clipping) = gate_step(
            (from.0, from.1, 80.0),
            (attempted.0, attempted.1, 82.0),
            |_, _| Some(hit),
        );
        assert_eq!(endpoint, (2.0, 0.0));
        let height = height_on_segment((0.0, 0.0, 80.0), (5.0, 0.0, 82.0), endpoint);
        assert!((height - 80.8).abs() < 0.001);
        assert_eq!(
            clipping,
            Some(RouteClip {
                attempted: attempted.into(),
                hit: hit.into()
            })
        );
    }

    #[test]
    fn a_shortened_segment_keeps_height_within_its_endpoints() {
        assert_eq!(
            height_on_segment((0.0, 0.0, 80.0), (0.0, 0.0, 82.0), (0.0, 0.0)),
            80.0
        );
        assert_eq!(
            height_on_segment((0.0, 0.0, 80.0), (5.0, 0.0, 82.0), (6.0, 0.0)),
            82.0
        );
        assert_eq!(
            height_on_segment((0.0, 0.0, 82.0), (5.0, 0.0, 80.0), (2.5, 0.0)),
            81.0
        );
    }

    #[test]
    fn an_unclipped_step_has_no_collision_evidence() {
        let attempted = (5.0, 0.0);
        let (endpoint, clipping) = gate_step(
            (0.0, 0.0, 80.0),
            (attempted.0, attempted.1, 80.0),
            |_, _| None,
        );
        assert_eq!(endpoint, attempted);
        assert_eq!(clipping, None);
    }

    #[test]
    fn movement_steps_over_a_low_riser_but_stops_before_a_wall() {
        use lyracore_shared::vmap::{cast_ray, RayFlavor, TriClass, VmapTri};
        let cur = (-8910.0, -180.0);
        let dest = (-8915.0, -180.0);
        for (height, expected) in [(0.5, dest), (4.0, (-8911.5, -180.0))] {
            let x = -8912.5;
            let tris = vec![
                VmapTri {
                    verts: [
                        [x, -190.0, 80.0],
                        [x, -170.0, 80.0],
                        [x, -170.0, 80.0 + height],
                    ],
                    class: TriClass::Wmo {
                        group_id: 0,
                        mogp_flags: 0,
                    },
                },
                VmapTri {
                    verts: [
                        [x, -190.0, 80.0],
                        [x, -170.0, 80.0 + height],
                        [x, -190.0, 80.0 + height],
                    ],
                    class: TriClass::Wmo {
                        group_id: 0,
                        mogp_flags: 0,
                    },
                },
            ];
            let (stepped, _) =
                gate_step((cur.0, cur.1, 80.0), (dest.0, dest.1, 80.0), |from, to| {
                    cast_ray(
                        &mut |_, _| Some(tris.clone()),
                        from,
                        to,
                        RayFlavor::Collision,
                    )
                    .map(|h| (h[0], h[1]))
                });
            assert_eq!(stepped, expected, "height={height}");
        }
    }

    fn open(base_z: f32) -> NavCellData {
        NavCellData {
            base_z,
            walk: vec![0xFF; WALK_BYTES],
            obs: vec![OBS_NONE; OBS_BYTES],
        }
    }

    fn charge_route(end: PathPoint, status: RouteStatus) -> RoutePath {
        let mut step = RouteStep::unmoved((0., 0.));
        step.status = status;
        RoutePath {
            step,
            points: vec![end],
        }
    }

    #[test]
    fn charge_checks_the_floor_under_the_victim_even_during_a_jump() {
        let route = charge_route((20., 0., 8.), RouteStatus::Complete);
        for z in [9.6, 14.] {
            assert_eq!(
                route.charge_status((20., 0., z), |_| Some(8.), |_, _| true),
                RouteStatus::Complete
            );
        }
        assert_eq!(
            route.charge_status((20., 0., 18.), |_| Some(18.), |_, _| true),
            RouteStatus::Blocked
        );
    }

    #[test]
    fn charge_retries_the_actual_position_if_the_lead_is_unreachable() {
        let actual = (20., 0., 8.);
        let lead = (24., 0., 8.);
        for status in [RouteStatus::Partial, RouteStatus::Blocked] {
            let (aim, route) = charge_movement(actual, lead, |to| {
                if to == lead {
                    charge_route((21., 0., 8.), status.clone())
                } else {
                    charge_route(to, RouteStatus::Complete)
                }
            });
            assert_eq!(aim, actual);
            assert_eq!(route.points, [actual]);
        }
    }

    #[test]
    fn a_charge_without_a_strict_path_check_can_still_move_partway() {
        let goal = (20., 0., 8.);
        let path = charge_route((14., 0., 8.), RouteStatus::Partial);
        assert_eq!(
            path.charge_status(goal, |_| Some(8.), |_, _| true),
            RouteStatus::Partial
        );
        assert_eq!(
            path.charge_status(goal, |_| Some(8.), |_, _| false),
            RouteStatus::Blocked
        );
        let slope = |(x, _, _): PathPoint| Some(8. + (20. - x) * 0.5);
        let uphill = charge_route((14., 0., 11.), RouteStatus::Partial);
        assert_eq!(
            uphill.charge_status(goal, slope, |_, _| true),
            RouteStatus::Partial
        );
        let below = charge_route((14., 0., -27.), RouteStatus::Partial);
        assert_eq!(
            below.charge_status(goal, |_| Some(8.), |_, _| true),
            RouteStatus::Blocked
        );
    }

    #[test]
    fn a_complete_grid_route_can_stop_short_or_on_another_floor() {
        let mut route = RoutePath {
            step: RouteStep::unmoved((0., 0.)),
            points: vec![(20., 0., 7.5)],
        };
        route.step.status = RouteStatus::Complete;
        assert!(route.reaches((20., 0., 7.5)));
        assert!(!route.reaches((20., 0., 42.5)));
        assert!(!route.reaches((25., 0., 7.5)));
    }

    #[test]
    fn contact_can_stop_below_a_one_yard_ledge() {
        let at = |i| nav::sub_center(510, i, WALK_DIM);
        let mut cell = open(8.);
        cell.walk.fill(0);
        walk_set(&mut cell.walk, 33, 30, true);
        let mut fetch = |_, _| Some(cell.clone());
        let mut contact = |height: f32, clear| {
            let target = (at(30), at(30), 8. + height);
            let floor = |(x, _, _)| Some(if x > at(31) { target.2 } else { 8. });
            contact_spot(&mut fetch, target, floor, |_, _| clear)
        };
        assert_eq!(contact(1., true).map(|p| p.2), Some(8.));
        assert_eq!(contact(1.2, true), None);
        assert_eq!(contact(-1., true), None);
        assert_eq!(contact(1., false), None);
    }

    #[test]
    fn contact_stays_on_the_victims_floor_and_side_of_a_wall() {
        let at = |i| nav::sub_center(510, i, WALK_DIM);
        let target = (at(30), at(30), 9.6);
        let mut cell = open(8.);
        cell.walk.fill(0);
        for (x, y) in [(29, 30), (30, 32), (33, 30), (34, 30)] {
            walk_set(&mut cell.walk, x, y, true);
        }
        let mut fetch = |_, _| Some(cell.clone());
        let near_side = |from: PathPoint, (x, _, _)| from.2 == 8. && x < target.0 + 0.1;
        let floor = |(_, y, _)| Some(if y < at(31) { -20. } else { 8. });
        let (x, y, z) = contact_spot(&mut fetch, target, floor, near_side).unwrap();
        assert!((x - at(33)).hypot(y - at(30)) < 0.01);
        assert_eq!(z, 8.);
        assert_eq!(contact_spot(&mut fetch, target, floor, |_, _| false), None);
        let gap = |(x, _, _): PathPoint| ((x - at(31)).abs() > 0.3).then_some(8.);
        assert_eq!(
            contact_spot(&mut fetch, target, gap, |_, (x, _, _)| x < at(32)),
            None
        );
    }

    #[test]
    fn movement_follows_an_incline_without_hitting_the_floor() {
        use lyracore_shared::vmap::{cast_ray, RayFlavor, TriClass, VmapTri};
        let triangles = vec![
            VmapTri {
                verts: [
                    [1200.0, 1198.0, 50.0],
                    [1205.0, 1198.0, 52.0],
                    [1200.0, 1202.0, 50.0],
                ],
                class: TriClass::M2,
            },
            VmapTri {
                verts: [
                    [1205.0, 1198.0, 52.0],
                    [1205.0, 1202.0, 52.0],
                    [1200.0, 1202.0, 50.0],
                ],
                class: TriClass::M2,
            },
        ];
        let (endpoint, clipping) = gate_step(
            (1200.0, 1200.0, 50.0),
            (1205.0, 1200.0, 52.0),
            |from, to| {
                cast_ray(
                    &mut |_, _| Some(triangles.clone()),
                    from,
                    to,
                    RayFlavor::Collision,
                )
                .map(|hit| (hit[0], hit[1]))
            },
        );
        assert_eq!(endpoint, (1205.0, 1200.0));
        assert_eq!(clipping, None);
    }

    #[test]
    fn rising_movement_stops_before_crossing_an_overhead_surface() {
        use lyracore_shared::vmap::{cast_ray, RayFlavor, TriClass, VmapTri};
        let triangles = vec![
            VmapTri {
                verts: [
                    [1200.0, 1198.0, 51.5],
                    [1206.0, 1198.0, 51.5],
                    [1200.0, 1202.0, 51.5],
                ],
                class: TriClass::M2,
            },
            VmapTri {
                verts: [
                    [1206.0, 1198.0, 51.5],
                    [1206.0, 1202.0, 51.5],
                    [1200.0, 1202.0, 51.5],
                ],
                class: TriClass::M2,
            },
        ];
        for (from, to, expected_x) in [
            ((1200.0, 1200.0, 49.0), (1205.0, 1200.0, 51.0), 1203.0),
            ((1201.0, 1200.0, 49.0), (1201.0, 1200.0, 51.0), 1201.0),
        ] {
            let (endpoint, clipping) = gate_step(from, to, |from, to| {
                cast_ray(
                    &mut |_, _| Some(triangles.clone()),
                    from,
                    to,
                    RayFlavor::Collision,
                )
                .map(|hit| (hit[0], hit[1]))
            });
            assert!((endpoint.0 - expected_x).abs() < 0.01, "{endpoint:?}");
            assert_eq!(endpoint.1, 1200.0);
            assert!(clipping.is_some());
        }
    }

    #[test]
    fn either_side_can_block_and_a_lone_side_passes_through_unchanged() {
        let mut terrain = open(80.0);
        walk_set(&mut terrain.walk, 5, 5, false);
        let mut coverage = open(80.0);
        walk_set(&mut coverage.walk, 9, 9, false);

        let merged = merged_cell(Some(terrain.clone()), Some(coverage.clone())).unwrap();
        assert!(!walk_get(&merged.walk, 5, 5) && !walk_get(&merged.walk, 9, 9));

        let terrain_only = merged_cell(Some(terrain), None).unwrap();
        assert!(!walk_get(&terrain_only.walk, 5, 5) && walk_get(&terrain_only.walk, 9, 9));

        let coverage_only = merged_cell(None, Some(coverage)).unwrap();
        assert!(walk_get(&coverage_only.walk, 5, 5) && !walk_get(&coverage_only.walk, 9, 9));

        assert!(merged_cell(None, None).is_none());
    }
}

#[test]
fn clearance_follows_the_final_encoder_at_a_nonzero_origin() {
    let start = (1., 0., 0.);
    let end = (0.001, 0., 0.);
    let raw = [(0.301, 0., 0.), end];
    let above = |_: (f32, f32, f32), p: (f32, f32, f32)| p.2 >= 0.;
    assert_eq!(fit_wire_path(start, &raw, true, above).unwrap(), raw);
    assert!(fit_wire_path(start, &raw, false, above).is_none());
    // The only lateral detour allowed is the unstable quarter-yard point.
    let detour = [(0.501, 0., 0.), end];
    assert!(fit_wire_path(start, &detour, false, |_, p| {
        p.1 == 0. && p.0 < 0.3 && p.2 >= 0.
    })
    .is_none());
}

#[test]
fn a_short_final_stride_keeps_its_clock_only_after_checking_the_wire_height() {
    let end = (0., 0., 0.);
    let raw = [(0.01, 0., 0.1), end];
    let start = (1., 0., 0.);
    assert_eq!(fit_wire_path(start, &raw, true, |_, _| true).unwrap(), raw);
    // The near-zero wire offset places the intermediate point below
    // the destination. No lateral adjustment clears this floor.
    assert!(fit_wire_path(start, &raw, true, |_, p| p.2 >= 0.).is_none());
}

#[test]
fn wire_rounding_keeps_clearance_at_a_tight_corner() {
    let clear = |from: (f32, f32, f32), to: (f32, f32, f32)| {
        let t = (1.125 - from.0) / (to.0 - from.0);
        !(0.0..=1.0).contains(&t) || from.1 + (to.1 - from.1) * t > 1.05
    };
    let points = fit_wire_path(
        (0.0, 0.0, 0.0),
        &[(1.1, 1.1, 0.0), (3.0, 0.0, 0.0)],
        false,
        clear,
    )
    .unwrap();
    assert_eq!(points, vec![(1.0, 1.25, 0.0), (3.0, 0.0, 0.0)]);
    assert_eq!(
        lyracore_shared::movement_path::wire_points(&points),
        Some(points)
    );
}

#[test]
fn wire_fitting_can_move_a_later_point_before_checking_its_predecessor() {
    let clear = |from: (f32, f32, f32), to: (f32, f32, f32)| {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let t = (((2.0 - from.0) * dx - from.1 * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        (from.0 + dx * t - 2.0).hypot(from.1 + dy * t) > 0.03
    };
    let points = fit_wire_path(
        (0.0, 0.0, 0.0),
        &[(1.0, 0.0, 0.0), (2.1, 0.1, 0.0), (4.0, 0.0, 0.0)],
        false,
        clear,
    )
    .unwrap();
    assert_eq!(
        points,
        vec![(1.0, 0.0, 0.0), (2.0, 0.25, 0.0), (4.0, 0.0, 0.0)]
    );
}
