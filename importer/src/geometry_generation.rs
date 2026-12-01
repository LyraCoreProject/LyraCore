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
}

impl Kind {
    fn variant(self) -> &'static str {
        match self {
            Self::Terrain => "terrain",
        }
    }

    fn table(self) -> &'static str {
        match self {
            Self::Terrain => "game_terrain_cell",
        }
    }

    fn append(self) -> &'static str {
        match self {
            Self::Terrain => "append_terrain_cells",
        }
    }

    fn legacy(self) -> (&'static str, &'static str) {
        match self {
            Self::Terrain => ("game_terrain_chunk", "remove_legacy_terrain"),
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
        digest.update(kind.variant().as_bytes());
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

#[derive(Debug, Clone, PartialEq)]
struct Generation {
    id: u64,
    kind: String,
    state: String,
    expected_cells: u64,
    stored_cells: u64,
}

// SQL answers an enum value as `[tag, payload]`; the tag indexes the variants its schema names.
fn variant(result: &Json, column: &str, value: &Json) -> String {
    let tag = value.get(0).and_then(Json::as_u64);
    result
        .pointer("/schema/elements")
        .and_then(Json::as_array)
        .and_then(|elements| {
            elements
                .iter()
                .find(|element| element.pointer("/name/some") == Some(&json!(column)))
        })
        .and_then(|element| element.pointer("/algebraic_type/Sum/variants"))
        .and_then(Json::as_array)
        .zip(tag)
        .and_then(|(variants, tag)| variants.get(usize::try_from(tag).ok()?))
        .and_then(|variant| variant.pointer("/name/some"))
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn generations(shard: &Shard, map_id: u32, kind: Kind) -> Result<Vec<Generation>> {
    let output = shard.query_json(
        "geometry",
        &format!("SELECT * FROM game_geometry_generation WHERE map_id = {map_id}"),
    )?;
    let value: Json = serde_json::from_str(&output).context("parse geometry generations")?;
    let result = value.get(0).unwrap_or(&Json::Null);
    sql_column_rows(
        &value,
        &["id", "kind", "state", "expected_cells", "stored_cells"],
    )
    .into_iter()
    .map(|row| {
        Ok(Generation {
            id: row[0].as_u64().context("generation id")?,
            kind: variant(result, "kind", row[1]),
            state: variant(result, "state", row[2]),
            expected_cells: row[3].as_u64().context("expected_cells")?,
            stored_cells: row[4].as_u64().context("stored_cells")?,
        })
    })
    .collect::<Result<Vec<_>>>()
    .map(|generations| {
        generations
            .into_iter()
            .filter(|generation| generation.kind == kind.variant())
            .collect()
    })
}

/// Whether `map_id` has an active generation of `kind`.
pub(crate) fn has_active(shard: &Shard, map_id: u32, kind: Kind) -> Result<bool> {
    Ok(generations(shard, map_id, kind)?
        .iter()
        .any(|generation| generation.state == "active"))
}

fn generation(shard: &Shard, map_id: u32, kind: Kind, id: u64) -> Result<Option<Generation>> {
    Ok(generations(shard, map_id, kind)?
        .into_iter()
        .find(|generation| generation.id == id))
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
        match generation.state.as_str() {
            "active" if generation.id == plan.generation_id => {
                println!("-- DRY RUN: map {map_id}: generation {} is already active", generation.id)
            }
            "active" => println!(
                "-- DRY RUN: map {map_id}: would replace active generation {} ({} cells) and delete it",
                generation.id, generation.stored_cells
            ),
            "discarded" => println!(
                "-- DRY RUN: map {map_id}: would delete discarded generation {} ({} cells)",
                generation.id, generation.stored_cells
            ),
            _ if generation.id == plan.generation_id => println!(
                "-- DRY RUN: map {map_id}: would resume staging generation {} ({}/{} cells)",
                generation.id, generation.stored_cells, generation.expected_cells
            ),
            _ => println!(
                "-- DRY RUN: map {map_id}: staging generation {} ({}/{} cells) belongs to another import; see docs/data-ingestion.md#geometry-generations",
                generation.id, generation.stored_cells, generation.expected_cells
            ),
        }
    }
    let legacy = legacy_rows(shard, plan)?;
    if legacy > 0 {
        println!("-- DRY RUN: map {map_id}: would delete {legacy} legacy row(s) from {} after activation", kind.legacy().0);
    }
    Ok(())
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
        .filter(|generation| generation.state == "staging" && generation.id != id)
    {
        println!(
            "{kind:?}: map {map_id}: staging generation {} ({}/{} cells) was left by another import; discard it with discard_geometry_generation once no import of map {map_id} runs",
            other.id, other.stored_cells, other.expected_cells
        );
    }
    let existing = generation(shard, map_id, kind, id)?;
    if existing
        .as_ref()
        .is_some_and(|generation| generation.state == "active")
    {
        println!("{kind:?}: map {map_id}: generation {id} is already active");
    } else {
        shard.call_reducer_args(
            "stage_geometry_generation",
            &[
                json!(id),
                json!({ kind.variant(): [] }),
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
        for first_column in (0..1024u16).step_by(LEGACY_SWEEP_COLUMNS) {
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

// The Module's `LEGACY_SWEEP_COLUMNS`.
const LEGACY_SWEEP_COLUMNS: usize = 16;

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
        .filter(|generation| generation.state == "discarded")
    {
        let calls = drain(
            discarded.id,
            || Ok(generation(shard, map_id, kind, discarded.id)?.map(|g| g.stored_cells)),
            || shard.call_reducer_args("discard_geometry_generation", &[json!(discarded.id)]),
        )?;
        *requests += calls;
        println!(
            "{kind:?}: map {map_id}: deleted generation {} ({} cells) in {calls} call(s)",
            discarded.id, discarded.stored_cells
        );
    }
    Ok(())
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

    #[test]
    fn a_variant_names_the_tag_the_sql_schema_gives() {
        let names = |names: &[&str]| -> Vec<Json> {
            names
                .iter()
                .map(|name| json!({"name": {"some": name}, "algebraic_type": {"Product": {"elements": []}}}))
                .collect()
        };
        let result = json!({"schema": {"elements": [
            {"name": {"some": "state"}, "algebraic_type": {"Sum": {"variants": names(&["staging", "active", "discarded"])}}},
        ]}});
        assert_eq!(variant(&result, "state", &json!([1, []])), "active");
        assert_eq!(variant(&result, "state", &json!([7, []])), "");
        assert_eq!(variant(&result, "kind", &json!([0, []])), "");
    }
}
