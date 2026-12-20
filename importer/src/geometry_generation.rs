//! Stages one map's rows as a Geometry Generation, activates it and removes the generation it
//! replaces. docs/data-ingestion.md#geometry-generations holds the lifecycle.

use std::collections::HashSet;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value as Json};

use crate::load::{hex_text, Published, Row};
use crate::shard::{Shard, LOAD_BATCH_BYTES};
use crate::vmap::sql_column_rows;

/// The generation lifecycle reducers this importer calls, with their parameter names.
const LIFECYCLE: [(&str, &[&str]); 3] = [
    (
        "stage_geometry_generation",
        &[
            "generation_id",
            "kind",
            "map_id",
            "expected_cells",
            "manifest_digest",
            "source_identity",
        ],
    ),
    ("activate_geometry_generation", &["generation_id"]),
    ("discard_geometry_generation", &["generation_id"]),
];

/// The Module's `GeometryKind`, and the table, reducers and legacy table of each kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Terrain,
    Navigation,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Terrain => "terrain",
            Self::Navigation => "navigation",
        }
    }

    /// The Module's `GeometryKind` code.
    fn code(self) -> u8 {
        match self {
            Self::Terrain => 0,
            Self::Navigation => 1,
        }
    }

    fn from_code(code: u64) -> Option<Self> {
        [Self::Terrain, Self::Navigation]
            .into_iter()
            .find(|kind| u64::from(kind.code()) == code)
    }

    /// Maximum fixed grid payload, excluding variable-length Detour polygons.
    fn row_bytes(self) -> u64 {
        match self {
            Self::Terrain => 617,
            Self::Navigation => 1_568,
        }
    }

    fn table(self) -> &'static str {
        match self {
            Self::Terrain => "game_terrain_cell",
            Self::Navigation => "game_navigation_cell",
        }
    }

    fn append(self) -> &'static str {
        match self {
            Self::Terrain => "append_terrain_cells",
            Self::Navigation => "append_navigation_cells",
        }
    }

    /// The Module's `LEGACY_SWEEP_COLUMNS` of each kind.
    fn legacy_sweep_columns(self) -> usize {
        match self {
            Self::Terrain => 16,
            Self::Navigation => 4,
        }
    }

    fn legacy(self) -> (&'static str, &'static str) {
        match self {
            Self::Terrain => ("game_terrain_chunk", "remove_legacy_terrain"),
            Self::Navigation => ("game_nav_chunk", "remove_legacy_navigation"),
        }
    }
}

/// One map's rows of one kind. `generation_id` derives from `digest`, so a rerun with the same
/// rows resumes the same generation and different rows stage a new one.
pub(crate) struct Plan {
    pub(crate) kind: Kind,
    pub(crate) map_id: u32,
    pub(crate) digest: [u8; 32],
    pub(crate) generation_id: u64,
    pub(crate) source_identity: String,
    /// Each cell key with its row, the row naming every column but `generation_id`.
    pub(crate) rows: Vec<(u64, Row)>,
}

impl Plan {
    pub(crate) fn new(
        kind: Kind,
        map_id: u32,
        digest: blake3::Hasher,
        source_identity: String,
        rows: Vec<(u64, Row)>,
    ) -> Self {
        let digest = *digest.finalize().as_bytes();
        let generation_id = u64::from_le_bytes(digest[..8].try_into().expect("eight bytes"));
        Self {
            kind,
            map_id,
            digest,
            generation_id,
            source_identity,
            rows,
        }
    }

    /// The digest every plan of `kind` starts from; the caller adds each row in key order.
    pub(crate) fn digest_start(kind: Kind, map_id: u32, source_identity: &str) -> blake3::Hasher {
        let mut digest = blake3::Hasher::new();
        digest.update(b"lyracore-geometry-generation-v1");
        digest.update(kind.name().as_bytes());
        digest.update(&map_id.to_le_bytes());
        digest.update(&(source_identity.len() as u32).to_le_bytes());
        digest.update(source_identity.as_bytes());
        digest
    }

    /// The `append` batches: BSATN of `Vec<row>` of at most `LOAD_BATCH_BYTES`, skipping `stored`.
    fn batches(
        &self,
        published: &Published,
        stored: &HashSet<u64>,
    ) -> Result<Vec<(usize, Vec<u8>)>> {
        let mut batches = Vec::new();
        let mut open: (usize, Vec<u8>) = (0, vec![0; 4]);
        for (key, row) in &self.rows {
            if stored.contains(key) {
                continue;
            }
            let row = row.clone().with("generation_id", self.generation_id);
            let encoded = published.encode(self.kind.table(), &row)?;
            anyhow::ensure!(
                encoded.len() <= LOAD_BATCH_BYTES - 4,
                "{:?} map {} cell {key} exceeds the geometry batch limit ({} bytes plus count)",
                self.kind,
                self.map_id,
                encoded.len()
            );
            if open.0 > 0 && open.1.len() + encoded.len() > LOAD_BATCH_BYTES {
                batches.push(finish(open));
                open = (0, vec![0; 4]);
            }
            open.1.extend_from_slice(&encoded);
            open.0 += 1;
        }
        if open.0 > 0 {
            batches.push(finish(open));
        }
        Ok(batches)
    }
}

fn finish((count, mut bytes): (usize, Vec<u8>)) -> (usize, Vec<u8>) {
    let length = u32::try_from(count).expect("a batch fits its bytes, so its count");
    bytes[..4].copy_from_slice(&length.to_le_bytes());
    (count, bytes)
}

/// Refuses a Module without this importer's lifecycle reducers or `kind`'s table and reducers,
/// before any write.
pub(crate) fn require_module(shard: &Shard, kind: Kind) -> Result<()> {
    let published = shard.published()?;
    for (name, params) in LIFECYCLE {
        published.require_reducer(name, params)?;
    }
    published.require_reducer(kind.append(), &["generation_id", "rows"])?;
    published.require_reducer(kind.legacy().1, &["map_id", "first_column"])?;
    if !published.tables.contains_key(kind.table()) {
        bail!(
            "the Shard's Module has no table {}: publish the Module from this importer's checkout, then import",
            kind.table()
        );
    }
    Ok(())
}

// The Module's generation states.
const STAGING: u64 = 0;
const ACTIVE: u64 = 1;
const DISCARDED: u64 = 2;

#[derive(Debug, Clone, PartialEq)]
struct Generation {
    id: u64,
    kind: u64,
    map_id: u64,
    state: u64,
    expected_cells: u64,
    stored_cells: u64,
}

impl Generation {
    /// The grid estimate excludes optional polygon data.
    fn size(&self) -> String {
        format!(
            "{}/{} cells, at most {} MB excluding polygons",
            self.stored_cells,
            self.expected_cells,
            self.stored_cells * Kind::from_code(self.kind).map_or(0, Kind::row_bytes) / 1_000_000
        )
    }
}

fn select_generations(shard: &Shard, condition: &str) -> Result<Vec<Generation>> {
    let output = shard.query_json(
        "geometry",
        &format!(
            "SELECT id, kind, map_id, state, expected_cells, stored_cells FROM game_geometry_generation WHERE {condition}"
        ),
    )?;
    let value: Json = serde_json::from_str(&output).context("parse geometry generations")?;
    sql_column_rows(
        &value,
        &[
            "id",
            "kind",
            "map_id",
            "state",
            "expected_cells",
            "stored_cells",
        ],
    )
    .into_iter()
    .map(|row| {
        let number = |at: usize, name: &str| row[at].as_u64().with_context(|| name.to_string());
        Ok(Generation {
            id: number(0, "id")?,
            kind: number(1, "kind")?,
            map_id: number(2, "map_id")?,
            state: number(3, "state")?,
            expected_cells: number(4, "expected_cells")?,
            stored_cells: number(5, "stored_cells")?,
        })
    })
    .collect()
}

fn generations(shard: &Shard, map_id: u32, kind: Kind) -> Result<Vec<Generation>> {
    select_generations(
        shard,
        &format!("map_id = {map_id} AND kind = {}", kind.code()),
    )
}

/// Whether `map_id` has an active generation of `kind`.
pub(crate) fn has_active(shard: &Shard, map_id: u32, kind: Kind) -> Result<bool> {
    Ok(generations(shard, map_id, kind)?
        .iter()
        .any(|generation| generation.state == ACTIVE))
}

fn generation(shard: &Shard, id: u64) -> Result<Option<Generation>> {
    Ok(select_generations(shard, &format!("id = {id}"))?.pop())
}

fn count(shard: &Shard, query: &str) -> Result<u64> {
    let output = shard.query_json("geometry", query)?;
    let value: Json = serde_json::from_str(&output).context("parse a row count")?;
    sql_column_rows(&value, &["n"])
        .first()
        .and_then(|row| row[0].as_u64())
        .with_context(|| format!("no row count from {query}"))
}

/// Prints what an apply would do on this Shard, and writes nothing.
pub(crate) fn print_dry_run(shard: &Shard, plan: &Plan) -> Result<()> {
    let (map_id, kind) = (plan.map_id, plan.kind);
    let batches = plan.batches(shard.published()?, &HashSet::new())?;
    let bytes: usize = batches.iter().map(|(_, bytes)| bytes.len()).sum();
    println!(
        "-- DRY RUN: map {map_id}: would stage {kind:?} generation {} with {} cells in {} append call(s), {bytes} BSATN bytes",
        plan.generation_id,
        plan.rows.len(),
        batches.len()
    );
    for generation in generations(shard, map_id, kind)? {
        let (id, size) = (generation.id, generation.size());
        match generation.state {
            ACTIVE if id == plan.generation_id => {
                println!("-- DRY RUN: map {map_id}: generation {id} is already active")
            }
            ACTIVE => println!(
                "-- DRY RUN: map {map_id}: would replace active generation {id} ({size}) and delete it"
            ),
            DISCARDED => println!(
                "-- DRY RUN: map {map_id}: would delete discarded generation {id} ({size})"
            ),
            _ if id == plan.generation_id => println!(
                "-- DRY RUN: map {map_id}: would resume staging generation {id} ({size})"
            ),
            _ => println!("-- DRY RUN: map {map_id}: {}", stale(&generation)),
        }
    }
    let legacy = legacy_rows(shard, plan)?;
    if legacy > 0 {
        println!(
            "-- DRY RUN: map {map_id}: would delete {legacy} legacy row(s) from {} after activation",
            kind.legacy().0
        );
    }
    Ok(())
}

fn stale(generation: &Generation) -> String {
    format!(
        "staging generation {} ({}) is not this run's; once no other import of map {} runs, delete it with --discard-generation {} --apply",
        generation.id,
        generation.size(),
        generation.map_id,
        generation.id
    )
}

fn legacy_rows(shard: &Shard, plan: &Plan) -> Result<u64> {
    count(
        shard,
        &format!(
            "SELECT COUNT(*) AS n FROM {} WHERE map_id = {}",
            plan.kind.legacy().0,
            plan.map_id
        ),
    )
}

/// Stages, completes and activates `plan`'s generation, then deletes the generations and legacy
/// rows it replaces. A rerun after a failure resumes where the failed run stopped.
pub(crate) fn apply(shard: &Shard, plan: &Plan) -> Result<()> {
    let (map_id, kind, id) = (plan.map_id, plan.kind, plan.generation_id);
    let started = Instant::now();
    let mut requests = 0usize;
    let mut bytes = 0usize;
    remove_discarded(shard, map_id, kind, &mut requests)?;
    for other in generations(shard, map_id, kind)?
        .into_iter()
        .filter(|generation| generation.state == STAGING && generation.id != id)
    {
        println!("{kind:?}: map {map_id}: {}", stale(&other));
    }
    let existing = generation(shard, id)?;
    if existing
        .as_ref()
        .is_some_and(|generation| generation.state == ACTIVE)
    {
        println!("{kind:?}: map {map_id}: generation {id} is already active");
    } else {
        shard.call_reducer_args(
            "stage_geometry_generation",
            &[
                json!(id),
                json!(kind.code()),
                json!(map_id),
                json!(plan.rows.len()),
                json!(hex_text(&plan.digest)),
                json!(plan.source_identity),
            ],
        )?;
        requests += 1;
        let stored = match existing {
            Some(generation) if generation.stored_cells > 0 => stored_keys(shard, kind, id)?,
            _ => HashSet::new(),
        };
        let batches = plan.batches(shard.published()?, &stored)?;
        for (index, (_, rows)) in batches.iter().enumerate() {
            shard
                .call_reducer_args(kind.append(), &[json!(id), json!(hex_text(rows))])
                .with_context(|| {
                    format!(
                        "{kind:?} map {map_id} batch {} of {}",
                        index + 1,
                        batches.len()
                    )
                })?;
            requests += 1;
            bytes += rows.len();
        }
        shard.call_reducer_args("activate_geometry_generation", &[json!(id)])?;
        requests += 1;
        println!(
            "{kind:?}: map {map_id}: activated generation {id}: {} cells, {} already stored, {} append call(s), {bytes} BSATN bytes",
            plan.rows.len(),
            stored.len(),
            batches.len()
        );
    }
    remove_discarded(shard, map_id, kind, &mut requests)?;
    let legacy = legacy_rows(shard, plan)?;
    if legacy > 0 {
        let reducer = kind.legacy().1;
        for first_column in (0..1024u16).step_by(kind.legacy_sweep_columns()) {
            shard.call_reducer_args(reducer, &[json!(map_id), json!(first_column)])?;
            requests += 1;
        }
        let left = legacy_rows(shard, plan)?;
        if left > 0 {
            bail!(
                "{left} legacy row(s) of map {map_id} are left in {}",
                kind.legacy().0
            );
        }
        println!("{kind:?}: map {map_id}: deleted {legacy} legacy row(s)");
    }
    println!(
        "{kind:?}: map {map_id}: {requests} request(s) in {:.2}s",
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

fn stored_keys(shard: &Shard, kind: Kind, id: u64) -> Result<HashSet<u64>> {
    let output = shard.query_json(
        "geometry",
        &format!(
            "SELECT key FROM {} WHERE generation_id = {id}",
            kind.table()
        ),
    )?;
    let value: Json = serde_json::from_str(&output).context("parse stored cells")?;
    Ok(sql_column_rows(&value, &["key"])
        .into_iter()
        .filter_map(|row| row[0].as_u64())
        .collect())
}

fn remove_discarded(shard: &Shard, map_id: u32, kind: Kind, requests: &mut usize) -> Result<()> {
    for discarded in generations(shard, map_id, kind)?
        .into_iter()
        .filter(|generation| generation.state == DISCARDED)
    {
        *requests += remove(shard, &discarded)?;
    }
    Ok(())
}

fn remove(shard: &Shard, generation: &Generation) -> Result<usize> {
    let id = generation.id;
    let calls = drain(
        id,
        || Ok(self::generation(shard, id)?.map(|g| g.stored_cells)),
        || shard.call_reducer_args("discard_geometry_generation", &[json!(id)]),
    )?;
    println!(
        "map {}: deleted generation {id} ({}) in {calls} call(s)",
        generation.map_id,
        generation.size()
    );
    Ok(calls)
}

/// Deletes the staging or discarded generation `id` that an abandoned import left; refuses the
/// active one. Without `apply` it prints what it would delete.
pub(crate) fn discard(shard: &Shard, id: u64, apply: bool) -> Result<()> {
    let generation = generation(shard, id)?
        .with_context(|| format!("the Shard holds no geometry generation {id}"))?;
    if generation.state == ACTIVE {
        bail!(
            "geometry generation {id} is the active one of map {}; an import of that map replaces it",
            generation.map_id
        );
    }
    if !apply {
        println!(
            "-- DRY RUN: would delete geometry generation {id} of map {} ({})",
            generation.map_id,
            generation.size()
        );
        return Ok(());
    }
    remove(shard, &generation).map(|_| ())
}

// Each call deletes rows, or the generation row once no row is left; one that does neither stops.
fn drain(
    id: u64,
    mut cells_left: impl FnMut() -> Result<Option<u64>>,
    mut remove_batch: impl FnMut() -> Result<()>,
) -> Result<usize> {
    let mut left = cells_left()?;
    let mut calls = 0;
    while let Some(before) = left {
        remove_batch()?;
        calls += 1;
        left = cells_left()?;
        if let Some(after) = left {
            if after >= before {
                bail!("geometry generation {id} still holds {after} cell(s) after a removal call; publish the Module from this checkout first, or wait for the other import of this map to finish");
            }
        }
    }
    Ok(calls)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn published() -> Published {
        let column =
            |name: &str, kind: Json| json!({"name": {"some": name}, "algebraic_type": kind});
        Published::read(&json!({"sections": [
            {"Typespace": {"types": [{"Product": {"elements": [
                column("generation_id", json!({"U64": []})),
                column("key", json!({"U64": []})),
                column("heights", json!({"Array": {"F32": []}})),
                column("area_id", json!({"U32": []})),
            ]}}]}},
            {"Tables": [{"source_name": "game_terrain_cell", "product_type_ref": 0}]},
            {"Reducers": []},
        ]}))
        .unwrap()
    }

    fn plan(cells: u64) -> Plan {
        let rows = (0..cells)
            .map(|key| {
                let row = Row::new()
                    .with("key", key)
                    .with("heights", vec![1.5f32; 145])
                    .with("area_id", 12u32);
                (key, row)
            })
            .collect();
        let digest = Plan::digest_start(Kind::Terrain, 0, "scope=test");
        Plan::new(Kind::Terrain, 0, digest, "scope=test".to_owned(), rows)
    }

    #[test]
    fn a_single_cell_must_fit_alongside_the_batch_count() {
        let mut cells = plan(1);
        cells.rows[0].1 = Row::new()
            .with("key", 0u64)
            .with("heights", vec![0f32; (LOAD_BATCH_BYTES - 24) / 4])
            .with("area_id", 12u32);
        let err = cells.batches(&published(), &HashSet::new()).unwrap_err();
        assert!(err.to_string().contains("cell 0 exceeds"));
    }

    #[test]
    fn cells_encode_by_column_with_the_generation_id_and_split_at_the_batch_limit() {
        let plan = plan(1_800);
        let batches = plan.batches(&published(), &HashSet::new()).unwrap();
        let row_bytes = 8 + 8 + 4 + 145 * 4 + 4;
        assert_eq!(
            batches.iter().map(|(count, _)| *count).collect::<Vec<_>>(),
            vec![
                LOAD_BATCH_BYTES / row_bytes,
                1_800 - LOAD_BATCH_BYTES / row_bytes
            ]
        );
        let (count, bytes) = &batches[0];
        assert_eq!(bytes.len(), 4 + count * row_bytes);
        assert_eq!(bytes[..4], (*count as u32).to_le_bytes());
        assert_eq!(bytes[4..12], plan.generation_id.to_le_bytes());
        assert_eq!(bytes[20..24], 145u32.to_le_bytes());
        assert_eq!(bytes[24..28], 1.5f32.to_le_bytes());
    }

    #[test]
    fn stored_cells_are_not_sent_again() {
        let stored: HashSet<u64> = (0..1_000).collect();
        let batches = plan(1_001).batches(&published(), &stored).unwrap();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].0, 1);
        assert_eq!(batches[0].1[12..20], 1_000u64.to_le_bytes());
    }

    #[test]
    fn a_drain_calls_until_the_generation_is_gone() {
        let mut left = vec![None, Some(3), Some(9)];
        let calls = drain(1, || Ok(left.pop().unwrap()), || Ok(())).unwrap();
        assert_eq!(calls, 2);
    }

    #[test]
    fn a_drain_that_makes_no_progress_stops() {
        let mut left = vec![Some(9), Some(9)];
        let error = drain(1, || Ok(left.pop().unwrap()), || Ok(())).unwrap_err();
        assert!(
            error.to_string().contains("still holds 9 cell(s)"),
            "{error}"
        );
    }
}
