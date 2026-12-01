//! Geometry Generations for terrain. The lifecycle and its costs are in
//! docs/data-ingestion.md#geometry-generations; read it before changing a state or a reducer.

use std::cell::RefCell;

use spacetimedb::{reducer, table, ReducerContext, SpacetimeType, Table};

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeometryKind {
    Terrain,
}

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum GenerationState {
    /// Takes rows; nothing reads it.
    Staging,
    /// What readers of its map and kind read; at most one per map and kind.
    Active,
    /// Replaced or abandoned; nothing reads it, and removal deletes its rows.
    Discarded,
}

#[table(
    accessor = game_geometry_generation,
    public,
    index(accessor = by_map, btree(columns = [map_id]))
)]
pub struct GeometryGeneration {
    #[primary_key]
    pub id: u64,
    pub kind: GeometryKind,
    pub map_id: u32,
    pub state: GenerationState,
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
    static ACTIVE: RefCell<Memo> = const { RefCell::new(None) };
}

/// Runs `query` with each map's active generation read at most once. Only activation changes it,
/// and activation is its own reducer.
pub(crate) fn with_active_generations<T>(query: impl FnOnce() -> T) -> T {
    struct Restore(Memo);
    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE.with(|memo| *memo.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(ACTIVE.with(|memo| memo.replace(Some(Vec::new()))));
    query()
}

/// The active generation of `kind` for `map_id`, if one was ever activated.
pub(crate) fn active(ctx: &ReducerContext, kind: GeometryKind, map_id: u32) -> Option<u64> {
    let key = (kind as u8, map_id);
    if let Some(hit) = ACTIVE.with(|memo| {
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
        .find(|g| g.kind == kind && g.state == GenerationState::Active)
        .map(|g| g.id);
    ACTIVE.with(|memo| {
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
        .filter(|g| g.kind == kind && g.state == GenerationState::Active)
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
    if generation.kind != kind {
        return Err(format!(
            "geometry generation {generation_id} holds {:?} rows, not {kind:?}",
            generation.kind
        ));
    }
    if generation.state != GenerationState::Staging {
        return Err(format!(
            "geometry generation {generation_id} is {:?}, not staging",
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
    kind: GeometryKind,
    map_id: u32,
    expected_cells: u32,
    manifest_digest: Vec<u8>,
    source_identity: String,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if expected_cells == 0 {
        return Err("a geometry generation needs at least one cell".to_string());
    }
    if manifest_digest.len() != 32 {
        return Err("a geometry generation manifest digest is 32 bytes".to_string());
    }
    if source_identity.is_empty() {
        return Err("a geometry generation needs a source identity".to_string());
    }
    let generations = ctx.db.game_geometry_generation();
    match generations.id().find(generation_id) {
        None => {
            generations.insert(GeometryGeneration {
                id: generation_id,
                kind,
                map_id,
                state: GenerationState::Staging,
                expected_cells,
                stored_cells: 0,
                manifest_digest,
                source_identity,
            });
            Ok(())
        }
        Some(row)
            if row.state == GenerationState::Staging
                && row.kind == kind
                && row.map_id == map_id
                && row.expected_cells == expected_cells
                && row.manifest_digest == manifest_digest
                && row.source_identity == source_identity =>
        {
            Ok(())
        }
        Some(row) => Err(format!(
            "geometry generation {generation_id} already exists as {:?} {:?} of map {}",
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
        GenerationState::Active => return Ok(()),
        GenerationState::Discarded => {
            return Err(format!("geometry generation {generation_id} is discarded"))
        }
        GenerationState::Staging => {}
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
        .filter(|g| g.kind == generation.kind && g.state == GenerationState::Active)
        .collect();
    for mut row in replaced {
        row.state = GenerationState::Discarded;
        generations.id().update(row);
    }
    generation.state = GenerationState::Active;
    generations.id().update(generation);
    crate::nav::record_change(ctx)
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
    if generation.state == GenerationState::Active {
        return Err(format!(
            "geometry generation {generation_id} is active; activate its replacement instead"
        ));
    }
    generation.state = GenerationState::Discarded;
    let removal = match generation.kind {
        GeometryKind::Terrain => crate::terrain::remove_generation_batch(ctx, &generation),
    };
    generation.stored_cells = generation.stored_cells.saturating_sub(removal.removed);
    if removal.finished {
        generations.id().delete(generation_id);
    } else {
        generations.id().update(generation);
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

#[cfg(test)]
mod tests {
    use super::*;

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
