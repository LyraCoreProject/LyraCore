//! Geometry Generations for terrain and navigation. The lifecycle and its costs are in
//! docs/data-ingestion.md#geometry-generations; read it before changing a state or a reducer.

use std::cell::RefCell;

use spacetimedb::{reducer, table, ReducerContext, Table};

/// The rows a generation holds, stored as its `kind` code so a new kind adds a code, not a
/// variant of a published type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GeometryKind {
    Terrain,
    Navigation,
}

impl GeometryKind {
    const TERRAIN: u8 = 0;
    const NAVIGATION: u8 = 1;

    pub(crate) fn code(self) -> u8 {
        match self {
            Self::Terrain => Self::TERRAIN,
            Self::Navigation => Self::NAVIGATION,
        }
    }

    fn from_code(code: u8) -> Result<Self, String> {
        match code {
            Self::TERRAIN => Ok(Self::Terrain),
            Self::NAVIGATION => Ok(Self::Navigation),
            _ => Err(format!(
                "geometry kind {code} is not one this Module stores"
            )),
        }
    }
}

/// Takes rows; nothing reads it.
pub(crate) const STAGING: u8 = 0;
/// What readers of its map and kind read; at most one per map and kind.
pub(crate) const ACTIVE: u8 = 1;
/// Replaced or abandoned; nothing reads it, and removal deletes its rows.
pub(crate) const DISCARDED: u8 = 2;

/// The `source_identity` of a generation a debug fixture creates, which only fixtures write into.
pub(crate) const FIXTURE_SOURCE: &str = "fixture";

#[table(
    accessor = game_geometry_generation,
    index(accessor = by_map, btree(columns = [map_id]))
)]
pub struct GeometryGeneration {
    #[primary_key]
    pub id: u64,
    pub kind: u8,
    pub map_id: u32,
    pub state: u8,
    pub expected_cells: u32,
    /// Rows the generation holds now; activation needs it to equal `expected_cells`.
    pub stored_cells: u32,
    pub manifest_digest: Vec<u8>,
    pub source_identity: String,
}

crate::outside_table_catalog!(game_geometry_generation);

type ActiveKey = (u8, u32);
/// Each (kind, map) read in the scope with its active generation; `None` outside a scope.
type Memo = Option<Vec<(ActiveKey, Option<u64>)>>;

thread_local! {
    static ACTIVE_MEMO: RefCell<Memo> = const { RefCell::new(None) };
}

/// Runs `query` with each map's active generation read at most once. Only another reducer
/// changes which generation is active.
pub(crate) fn with_active_generations<T>(query: impl FnOnce() -> T) -> T {
    struct Restore(Memo);
    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE_MEMO.with(|memo| *memo.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(ACTIVE_MEMO.with(|memo| memo.replace(Some(Vec::new()))));
    query()
}

/// The active generation of `kind` for `map_id`, if one was ever activated.
pub(crate) fn active(ctx: &ReducerContext, kind: GeometryKind, map_id: u32) -> Option<u64> {
    let key = (kind.code(), map_id);
    if let Some(hit) = ACTIVE_MEMO.with(|memo| {
        memo.borrow()
            .as_ref()?
            .iter()
            .find(|(at, _)| *at == key)
            .map(|(_, id)| *id)
    }) {
        return hit;
    }
    let id = ctx
        .db
        .game_geometry_generation()
        .by_map()
        .filter(map_id)
        .find(|g| g.kind == kind.code() && g.state == ACTIVE)
        .map(|g| g.id);
    ACTIVE_MEMO.with(|memo| {
        if let Some(memo) = memo.borrow_mut().as_mut() {
            memo.push((key, id));
        }
    });
    id
}

pub(crate) fn active_maps(ctx: &ReducerContext, kind: GeometryKind) -> Vec<u32> {
    ctx.db
        .game_geometry_generation()
        .iter()
        .filter(|g| g.kind == kind.code() && g.state == ACTIVE)
        .map(|g| g.map_id)
        .collect()
}

/// The staging generation `generation_id` of `kind`, which takes rows.
pub(crate) fn staging(
    ctx: &ReducerContext,
    generation_id: u64,
    kind: GeometryKind,
) -> Result<GeometryGeneration, String> {
    let generation = ctx
        .db
        .game_geometry_generation()
        .id()
        .find(generation_id)
        .ok_or_else(|| format!("unknown geometry generation {generation_id}"))?;
    if generation.kind != kind.code() {
        return Err(format!(
            "geometry generation {generation_id} holds kind {} rows, not {kind:?}",
            generation.kind
        ));
    }
    if generation.state != STAGING {
        return Err(format!(
            "geometry generation {generation_id} is in state {}, not staging",
            generation.state
        ));
    }
    Ok(generation)
}

/// Records `added` new rows in a staging generation and refuses more than it expects.
pub(crate) fn record_stored(
    ctx: &ReducerContext,
    mut generation: GeometryGeneration,
    added: u32,
) -> Result<(), String> {
    generation.stored_cells = generation
        .stored_cells
        .checked_add(added)
        .filter(|&stored| stored <= generation.expected_cells)
        .ok_or_else(|| {
            format!(
                "geometry generation {} received more than its {} expected cells",
                generation.id, generation.expected_cells
            )
        })?;
    ctx.db.game_geometry_generation().id().update(generation);
    Ok(())
}

/// Stages an empty generation, or accepts a repeated request for the same staging generation so
/// an interrupted import resumes. The importer derives `generation_id` from the manifest.
#[reducer]
pub fn stage_geometry_generation(
    ctx: &ReducerContext,
    generation_id: u64,
    kind: u8,
    map_id: u32,
    expected_cells: u32,
    manifest_digest: Vec<u8>,
    source_identity: String,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    GeometryKind::from_code(kind)?;
    if expected_cells == 0 {
        return Err("a geometry generation needs at least one cell".to_string());
    }
    if manifest_digest.len() != 32 {
        return Err("a geometry generation manifest digest is 32 bytes".to_string());
    }
    if source_identity.is_empty() || source_identity == FIXTURE_SOURCE {
        return Err(format!(
            "a staged geometry generation needs a source identity other than {FIXTURE_SOURCE:?}"
        ));
    }
    let generations = ctx.db.game_geometry_generation();
    match generations.id().find(generation_id) {
        None => {
            generations.insert(GeometryGeneration {
                id: generation_id,
                kind,
                map_id,
                state: STAGING,
                expected_cells,
                stored_cells: 0,
                manifest_digest,
                source_identity,
            });
            Ok(())
        }
        Some(row)
            if row.state == STAGING
                && row.kind == kind
                && row.map_id == map_id
                && row.expected_cells == expected_cells
                && row.manifest_digest == manifest_digest
                && row.source_identity == source_identity =>
        {
            Ok(())
        }
        Some(row) => Err(format!(
            "geometry generation {generation_id} already exists in state {} as kind {} of map {}",
            row.state, row.kind, row.map_id
        )),
    }
}

/// Makes a complete staging generation the one its map reads, and discards the one it replaces,
/// in one transaction. Running creatures see the change once, here.
#[reducer]
pub fn activate_geometry_generation(
    ctx: &ReducerContext,
    generation_id: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let generations = ctx.db.game_geometry_generation();
    let mut generation = generations
        .id()
        .find(generation_id)
        .ok_or_else(|| format!("unknown geometry generation {generation_id}"))?;
    match generation.state {
        ACTIVE => return Ok(()),
        STAGING => {}
        _ => return Err(format!("geometry generation {generation_id} is discarded")),
    }
    if generation.stored_cells != generation.expected_cells {
        return Err(format!(
            "geometry generation {generation_id} has {}/{} cells",
            generation.stored_cells, generation.expected_cells
        ));
    }
    let replaced: Vec<_> = generations
        .by_map()
        .filter(generation.map_id)
        .filter(|g| g.kind == generation.kind && g.state == ACTIVE)
        .collect();
    for mut row in replaced {
        row.state = DISCARDED;
        generations.id().update(row);
    }
    let (kind, map_id) = (generation.kind, generation.map_id);
    generation.state = ACTIVE;
    generations.id().update(generation);
    if kind == GeometryKind::Terrain.code() {
        crate::vmap::invalidate_nav_coverage(ctx, map_id);
    }
    crate::nav::record_change(ctx)
}

/// Whether `map_id` reads an imported generation of `kind`, not a fixture's.
pub(crate) fn imported_active(ctx: &ReducerContext, kind: GeometryKind, map_id: u32) -> bool {
    active(ctx, kind, map_id)
        .and_then(|id| ctx.db.game_geometry_generation().id().find(id))
        .is_some_and(|generation| generation.source_identity != FIXTURE_SOURCE)
}

/// Discards a generation that is not active and deletes one bounded batch of its rows; repeat
/// until its row is gone. A generation that no longer exists is already removed.
#[reducer]
pub fn discard_geometry_generation(ctx: &ReducerContext, generation_id: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let generations = ctx.db.game_geometry_generation();
    let Some(mut generation) = generations.id().find(generation_id) else {
        return Ok(());
    };
    if generation.state == ACTIVE {
        return Err(format!(
            "geometry generation {generation_id} is active; activate its replacement instead"
        ));
    }
    generation.state = DISCARDED;
    let removal = match GeometryKind::from_code(generation.kind)? {
        GeometryKind::Terrain => crate::terrain::remove_generation_batch(ctx, &generation),
        GeometryKind::Navigation => crate::nav::remove_generation_batch(ctx, &generation),
    };
    generation.stored_cells = generation.stored_cells.saturating_sub(removal.removed);
    if removal.finished {
        generations.id().delete(generation_id);
    } else {
        generations.id().update(generation);
    }
    Ok(())
}

/// Decodes the BSATN of `Vec<R>` and refuses bytes after the last row.
pub(crate) fn decode_rows<R: spacetimedb::DeserializeOwned>(
    bytes: &[u8],
) -> Result<Vec<R>, String> {
    let mut reader = bytes;
    let rows = spacetimedb::sats::bsatn::from_reader(&mut reader)
        .map_err(|e| format!("the rows do not decode: {e}"))?;
    if !reader.is_empty() {
        return Err(format!("{} bytes follow the last row", reader.len()));
    }
    Ok(rows)
}

/// Refuses a key that is not `cell_key(map_id, x, y)` of a cell on the map grid.
pub(crate) fn check_cell_key(kind: GeometryKind, map_id: u32, key: u64) -> Result<(), String> {
    let (cell_map, cell_x, cell_y) = ((key >> 32) as u32, (key >> 16) as u16, key as u16);
    if cell_map != map_id || cell_x >= 1024 || cell_y >= 1024 {
        return Err(format!(
            "{kind:?} cell key {key} is not a cell of map {map_id}"
        ));
    }
    Ok(())
}

/// What one removal batch deleted, and whether the generation holds no row after it.
pub(crate) struct Removal {
    pub(crate) removed: u32,
    pub(crate) finished: bool,
}

/// Map columns one removal range covers. A full band of four columns is 4,096 cells.
pub(crate) const REMOVAL_BAND_COLUMNS: u16 = 4;

/// Deletes whole bands of columns `0..1024` through `delete_band` until about `budget` rows are
/// gone. `delete_band` deletes the rows of columns `first..=last` and returns how many it deleted.
pub(crate) fn remove_in_bands(
    budget: u32,
    mut delete_band: impl FnMut(u16, u16) -> u32,
) -> Removal {
    let mut removed = 0u32;
    for first in (0..1024u16).step_by(REMOVAL_BAND_COLUMNS as usize) {
        if removed >= budget {
            return Removal {
                removed,
                finished: false,
            };
        }
        removed = removed.saturating_add(delete_band(first, first + REMOVAL_BAND_COLUMNS - 1));
    }
    Removal {
        removed,
        finished: true,
    }
}

/// The fixture generation of `kind` for `map_id`, created when missing. Refuses a Shard that holds
/// legacy rows of `kind` (`has_legacy_rows`) or any imported generation of `kind`, so a fixture
/// never writes on a Shard that imported that kind. An Instance Shard of a split Realm imports
/// neither terrain nor navigation, so a fixture can still write there.
#[cfg(feature = "debug_reducers")]
pub(crate) fn fixture_generation(
    ctx: &ReducerContext,
    kind: GeometryKind,
    map_id: u32,
    has_legacy_rows: bool,
) -> Result<GeometryGeneration, String> {
    let generations = ctx.db.game_geometry_generation();
    if has_legacy_rows {
        return Err(format!(
            "the Shard still holds {kind:?} rows from before Geometry Generations; a fixture generation of map {map_id} would hide them"
        ));
    }
    if let Some(imported) = generations
        .iter()
        .find(|g| g.kind == kind.code() && g.source_identity != FIXTURE_SOURCE)
    {
        return Err(format!(
            "the Shard holds imported {kind:?} generation {} of map {}; a fixture writes only on a Shard that never imported {kind:?}",
            imported.id, imported.map_id
        ));
    }
    if let Some(active) = active(ctx, kind, map_id).and_then(|id| generations.id().find(id)) {
        return Ok(active);
    }
    generations
        .try_insert(GeometryGeneration {
            id: fixture_generation_id(kind, map_id),
            kind: kind.code(),
            map_id,
            state: ACTIVE,
            expected_cells: 0,
            stored_cells: 0,
            manifest_digest: vec![0; 32],
            source_identity: FIXTURE_SOURCE.to_string(),
        })
        .map_err(|e| format!("cannot create the fixture generation of map {map_id}: {e}"))
}

/// The id of a map's fixture generation of `kind` (docs/schema.md); imports take theirs from
/// their manifest digest.
#[cfg(feature = "debug_reducers")]
fn fixture_generation_id(kind: GeometryKind, map_id: u32) -> u64 {
    u64::MAX - (u64::from(kind.code()) << 32 | u64::from(map_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_code_reads_back_and_an_unknown_code_is_refused() {
        assert_eq!(
            GeometryKind::from_code(GeometryKind::Terrain.code()),
            Ok(GeometryKind::Terrain)
        );
        assert_eq!(
            GeometryKind::from_code(GeometryKind::Navigation.code()),
            Ok(GeometryKind::Navigation)
        );
        assert!(GeometryKind::from_code(2).is_err());
    }

    #[test]
    fn a_removal_stops_after_the_band_that_reaches_its_budget() {
        let mut bands = Vec::new();
        let removal = remove_in_bands(5, |first, last| {
            bands.push((first, last));
            3
        });
        assert_eq!(bands, vec![(0, 3), (4, 7)]);
        assert_eq!(removal.removed, 6);
        assert!(!removal.finished);
    }

    #[test]
    fn a_removal_that_sweeps_every_band_under_its_budget_finishes() {
        let mut swept = 0;
        let removal = remove_in_bands(5, |first, last| {
            assert_eq!(last - first + 1, REMOVAL_BAND_COLUMNS);
            swept += 1;
            u32::from(first == 1020)
        });
        assert_eq!(swept, 256);
        assert_eq!(removal.removed, 1);
        assert!(removal.finished);
    }
}
