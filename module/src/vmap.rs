use lyracore_shared::terrain::cell_key;
use lyracore_shared::vmap::{decode, triangle_count, RayFlavor, VmapTri};
use spacetimedb::{reducer, table, ReducerContext, Table};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

const STAGING: u8 = 0;
const VERIFIED: u8 = 1;
const ACTIVE: u8 = 2;
const DISCARDED: u8 = 3;
const MANIFEST_DOMAIN: &[u8] = b"lyracore-vmap-manifest-v1";
const COVERAGE_MANIFEST_DOMAIN: &[u8] = b"lyracore-vmap-nav-coverage-manifest-v1";

const QUERY_CACHE_BYTES: usize = 4 * 1024 * 1024;
const QUERY_CACHE_CELLS: usize = 128;

#[derive(Default)]
struct QueryCache {
    generations: BTreeMap<u32, Option<u64>>,
    area: Option<(u32, [f32; 3], Option<lyracore_shared::vmap::AreaInfo>)>,
    cells: BTreeMap<(u64, u64), Option<Rc<[VmapTri]>>>,
    bytes: usize,
}

impl QueryCache {
    fn cell(
        &mut self,
        generation_id: u64,
        key: u64,
        load: impl FnOnce() -> Option<Vec<VmapTri>>,
    ) -> Option<CellTriangles> {
        if let Some(cached) = self.cells.get(&(generation_id, key)) {
            return cached.clone().map(CellTriangles::Shared);
        }
        let triangles = load();
        let bytes = triangles
            .as_ref()
            .map_or(0, |rows| std::mem::size_of_val(rows.as_slice()));
        if bytes > QUERY_CACHE_BYTES {
            return triangles.map(CellTriangles::Owned);
        }
        if self.cells.len() == QUERY_CACHE_CELLS || self.bytes + bytes > QUERY_CACHE_BYTES {
            self.cells.clear();
            self.bytes = 0;
        }
        let triangles = triangles.map(Rc::<[VmapTri]>::from);
        self.bytes += bytes;
        self.cells.insert((generation_id, key), triangles.clone());
        triangles.map(CellTriangles::Shared)
    }
}

thread_local! {
    static QUERY_CACHE: RefCell<Option<QueryCache>> = const { RefCell::new(None) };
}

// Static cells are immutable after generation verification; dynamic colliders bypass this cache.
pub(crate) fn with_query_cache<T>(query: impl FnOnce() -> T) -> T {
    if QUERY_CACHE.with_borrow(Option::is_some) {
        return query();
    }
    struct ClearCache;
    impl Drop for ClearCache {
        fn drop(&mut self) {
            QUERY_CACHE.take();
        }
    }
    QUERY_CACHE.set(Some(QueryCache::default()));
    let _clear = ClearCache;
    query()
}

fn require_staging(state: u8) -> Result<(), String> {
    (state == STAGING)
        .then_some(())
        .ok_or_else(|| "vmap generation is not staging".to_string())
}

fn require_complete(expected_chunks: u32, accepted_chunks: u32) -> Result<(), String> {
    (accepted_chunks == expected_chunks)
        .then_some(())
        .ok_or_else(|| format!("vmap generation has {accepted_chunks}/{expected_chunks} chunks"))
}

fn require_verified(state: u8) -> Result<(), String> {
    (state == VERIFIED)
        .then_some(())
        .ok_or_else(|| "only a verified vmap generation can be activated".to_string())
}

// Digest framing and order must match the importer's canonical spool stream.
fn manifest_digest<'a>(chunks: impl IntoIterator<Item = (u64, u32, &'a [u8])>) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(MANIFEST_DOMAIN);
    for (key, shard_ordinal, blob) in chunks {
        hasher.update(&key.to_le_bytes());
        hasher.update(&shard_ordinal.to_le_bytes());
        hasher.update(&(blob.len() as u32).to_le_bytes());
        hasher.update(blob);
    }
    *hasher.finalize().as_bytes()
}

fn require_manifest<'a>(
    expected_bytes: u64,
    expected_digest: &[u8],
    chunks: impl IntoIterator<Item = (u64, u32, &'a [u8])>,
) -> Result<(), String> {
    let chunks: Vec<_> = chunks.into_iter().collect();
    let actual_bytes = chunks.iter().try_fold(0u64, |total, (_, _, blob)| {
        total
            .checked_add(blob.len() as u64)
            .ok_or_else(|| "vmap generation byte count overflow".to_string())
    })?;
    if actual_bytes != expected_bytes {
        return Err(format!(
            "vmap generation has {actual_bytes}/{expected_bytes} manifest bytes"
        ));
    }
    if manifest_digest(chunks) != expected_digest {
        return Err("vmap generation manifest digest does not match staged chunks".to_string());
    }
    Ok(())
}

#[table(accessor = game_vmap_generation, public, index(accessor = by_map_state, btree(columns = [map_id, state])))]
pub struct VmapGeneration {
    #[primary_key]
    pub id: u64,
    pub map_id: u32,
    pub state: u8,
    pub expected_chunks: u32,
    pub accepted_chunks: u32,
    pub expected_bytes: u64,
    pub manifest_digest: Vec<u8>,

    pub source_identity: String,
    pub selection_identity: String,
}

#[table(
    accessor = game_vmap_generation_receipt,
    public,
    index(accessor = by_generation, btree(columns = [generation_id])),
    index(accessor = by_generation_cell, btree(columns = [generation_id, key]))
)]
pub struct VmapGenerationReceipt {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub generation_id: u64,
    pub shard_ordinal: u32,
    pub key: u64,
}

#[table(
    accessor = game_vmap_generation_chunk,
    index(accessor = by_generation, btree(columns = [generation_id])),
    index(accessor = by_generation_cell, btree(columns = [generation_id, key]))
)]
pub struct VmapGenerationChunk {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub generation_id: u64,
    pub shard_ordinal: u32,
    pub key: u64,
    pub map_id: u32,
    pub cell_x: u16,
    pub cell_y: u16,
    pub blob: Vec<u8>,
}

#[table(accessor = game_vmap_chunk, index(accessor = by_cell, btree(columns = [key])))]
pub struct VmapChunk {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub key: u64,
    pub map_id: u32,
    pub cell_x: u16,
    pub cell_y: u16,
    pub blob: Vec<u8>,
}

/// Decodes an Operator import blob of ASCII hex digit pairs.
pub(crate) fn hex_decode(s: &str) -> Result<Vec<u8>, String> {
    if !s.len().is_multiple_of(2) {
        return Err("odd-length hex blob".to_string());
    }
    s.as_bytes()
        .chunks_exact(2)
        .enumerate()
        .map(|(i, pair)| {
            let digit = |byte: u8| {
                (byte as char)
                    .to_digit(16)
                    .ok_or_else(|| format!("bad hex at {i}"))
            };
            Ok((digit(pair[0])? * 16 + digit(pair[1])?) as u8)
        })
        .collect()
}

fn generation(ctx: &ReducerContext, generation_id: u64) -> Result<VmapGeneration, String> {
    ctx.db
        .game_vmap_generation()
        .id()
        .find(generation_id)
        .ok_or_else(|| format!("unknown vmap generation {generation_id}"))
}

fn same_stage_request(
    row: &VmapGeneration,
    map_id: u32,
    expected_chunks: u32,
    expected_bytes: u64,
    manifest_digest: &[u8],
    selection_identity: &str,
) -> bool {
    row.map_id == map_id
        && row.expected_chunks == expected_chunks
        && row.expected_bytes == expected_bytes
        && row.manifest_digest == manifest_digest
        && row.selection_identity == selection_identity
        && row.state == STAGING
}

fn require_vmap_import(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if rays_enabled(ctx) {
        return Err("disable world-model checks before importing vmap geometry".into());
    }
    Ok(())
}

#[reducer]
pub fn set_vmap_enabled(ctx: &ReducerContext, enabled: bool) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let mut config = crate::config::server_config(ctx);
    if enabled && config.vmap_enable_on_first_approval {
        return Err("approve the initial vmap import with its reviewed generation ids".into());
    }
    if enabled
        && ctx
            .db
            .game_vmap_generation()
            .iter()
            .any(|g| matches!(g.state, STAGING | VERIFIED))
    {
        return Err("finish or discard pending vmap imports before enabling collision".into());
    }
    config.vmap_enabled = enabled;
    crate::config::save_server_config(ctx, config);
    Ok(())
}

fn check_approval(
    generations: impl Iterator<Item = (u64, u8)>,
    mut approved: Vec<u64>,
) -> Result<(), String> {
    let mut active = Vec::new();
    for (id, state) in generations {
        match state {
            ACTIVE => active.push(id),
            DISCARDED => {}
            _ => return Err("finish or discard pending vmap imports before approval".into()),
        }
    }
    active.sort_unstable();
    approved.sort_unstable();
    if active.is_empty() || active != approved {
        return Err("approval must name the complete active vmap generation set".into());
    }
    Ok(())
}

/// The operator submits the generation ids reviewed during the first rollout.
/// Import activation by itself never grants approval.
#[reducer]
pub fn approve_initial_vmap_import(
    ctx: &ReducerContext,
    generation_ids: Vec<u64>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let mut config = crate::config::server_config(ctx);
    if !config.vmap_enable_on_first_approval {
        return Err("this Realm has no pending initial vmap rollout".into());
    }
    check_approval(
        ctx.db
            .game_vmap_generation()
            .iter()
            .map(|g| (g.id, g.state)),
        generation_ids,
    )?;
    config.vmap_enable_on_first_approval = false;
    config.vmap_enabled = true;
    crate::config::save_server_config(ctx, config);
    Ok(())
}

#[reducer]
#[allow(clippy::too_many_arguments)]
pub fn stage_vmap_generation(
    ctx: &ReducerContext,
    generation_id: u64,
    map_id: u32,
    expected_chunks: u32,
    expected_bytes: u64,
    manifest_digest_hex: String,
    source_identity: String,
    selection_identity: String,
) -> Result<(), String> {
    require_vmap_import(ctx)?;
    if expected_chunks == 0 {
        return Err("vmap generation needs at least one expected chunk".to_string());
    }
    if expected_bytes == 0 {
        return Err("vmap generation needs at least one expected byte".to_string());
    }
    if source_identity.is_empty() {
        return Err("vmap generation source identity must not be empty".to_string());
    }
    if selection_identity.is_empty() {
        return Err("vmap generation selection identity must not be empty".to_string());
    }
    let manifest_digest = hex_decode(&manifest_digest_hex)?;
    if manifest_digest.len() != 32 {
        return Err("vmap generation manifest digest must be 32 bytes of hex".to_string());
    }
    let generations = ctx.db.game_vmap_generation();
    match generations.id().find(generation_id) {
        None => {
            generations.insert(VmapGeneration {
                id: generation_id,
                map_id,
                state: STAGING,
                expected_chunks,
                accepted_chunks: 0,
                expected_bytes,
                manifest_digest,
                source_identity,
                selection_identity,
            });
            Ok(())
        }
        Some(row)
            if same_stage_request(
                &row,
                map_id,
                expected_chunks,
                expected_bytes,
                &manifest_digest,
                &selection_identity,
            ) =>
        {
            Ok(())
        }
        Some(_) => Err(format!(
            "vmap generation {generation_id} already exists with different lifecycle data"
        )),
    }
}

#[reducer]
pub fn append_vmap_generation_chunks(
    ctx: &ReducerContext,
    generation_id: u64,
    packed: String,
) -> Result<(), String> {
    require_vmap_import(ctx)?;
    let mut generation = generation(ctx, generation_id)?;
    require_staging(generation.state)?;
    let chunks = ctx.db.game_vmap_generation_chunk();
    let receipts = ctx.db.game_vmap_generation_receipt();
    for row in packed.split(';').filter(|row| !row.is_empty()) {
        let fields: Vec<&str> = row.splitn(5, ',').collect();
        if fields.len() != 5 {
            return Err(format!(
                "vmap generation row needs 5 fields, got {}",
                fields.len()
            ));
        }
        let shard_ordinal = fields[0]
            .parse::<u32>()
            .map_err(|_| format!("bad shard ordinal: {}", fields[0]))?;
        let map_id = fields[1]
            .parse::<u32>()
            .map_err(|_| format!("bad map id: {}", fields[1]))?;
        let cell_x = fields[2]
            .parse::<u16>()
            .map_err(|_| format!("bad cell x: {}", fields[2]))?;
        let cell_y = fields[3]
            .parse::<u16>()
            .map_err(|_| format!("bad cell y: {}", fields[3]))?;
        if map_id != generation.map_id {
            return Err(format!(
                "chunk map {map_id} does not match generation map {}",
                generation.map_id
            ));
        }
        let blob = hex_decode(fields[4])?;
        decode(&blob).map_err(|err| format!("invalid vmap chunk: {err:?}"))?;
        let key = cell_key(map_id, cell_x, cell_y);
        let prior = chunks
            .by_generation_cell()
            .filter((generation_id, key))
            .find(|chunk| chunk.shard_ordinal == shard_ordinal);
        match prior {
            Some(chunk) if chunk.blob == blob => {}
            Some(_) => return Err(format!("conflicting retry for generation {generation_id}, cell {key}, shard {shard_ordinal}")),
            None => {
                chunks.insert(VmapGenerationChunk { id: 0, generation_id, shard_ordinal, key, map_id, cell_x, cell_y, blob });
                receipts.insert(VmapGenerationReceipt {
                    id: 0,
                    generation_id,
                    shard_ordinal,
                    key,
                });
                generation.accepted_chunks += 1;
            }
        }
    }
    if generation.accepted_chunks > generation.expected_chunks {
        return Err("vmap generation received more chunks than expected".to_string());
    }
    ctx.db.game_vmap_generation().id().update(generation);
    Ok(())
}

#[reducer]
pub fn verify_vmap_generation(ctx: &ReducerContext, generation_id: u64) -> Result<(), String> {
    require_vmap_import(ctx)?;
    let mut generation = generation(ctx, generation_id)?;
    require_staging(generation.state)?;
    require_complete(generation.expected_chunks, generation.accepted_chunks)?;
    let mut staged: Vec<VmapGenerationChunk> = ctx
        .db
        .game_vmap_generation_chunk()
        .by_generation()
        .filter(&generation_id)
        .collect();
    staged.sort_unstable_by_key(|chunk| (chunk.key, chunk.shard_ordinal));
    let mut indoor_cells = std::collections::BTreeSet::new();
    let mut liquid_cells = std::collections::BTreeSet::new();
    for chunk in &staged {
        let tris =
            decode(&chunk.blob).map_err(|err| format!("invalid staged vmap chunk: {err:?}"))?;
        if tris
            .iter()
            .any(|tri| matches!(tri.class, lyracore_shared::vmap::TriClass::Liquid { .. }))
        {
            liquid_cells.insert(chunk.key);
        }
        // Area overrides can also belong to outdoor WMO groups.
        if tris.iter().any(|tri| {
            tri_is_indoor(tri)
                || matches!(tri.class,
            lyracore_shared::vmap::TriClass::Wmo {group_id, ..}
            if lyracore_shared::vmap::group_area(group_id).is_some())
        }) {
            indoor_cells.insert(chunk.key);
        }
    }
    require_manifest(
        generation.expected_bytes,
        &generation.manifest_digest,
        staged
            .iter()
            .map(|chunk| (chunk.key, chunk.shard_ordinal, chunk.blob.as_slice())),
    )?;
    record_indoor_cells(ctx, generation_id, indoor_cells);
    for key in liquid_cells {
        ctx.db.game_vmap_liquid_cell().insert(VmapLiquidCell {
            id: 0,
            generation_id,
            key,
        });
    }
    generation.state = VERIFIED;
    ctx.db.game_vmap_generation().id().update(generation);
    Ok(())
}

#[reducer]
pub fn activate_vmap_generation(ctx: &ReducerContext, generation_id: u64) -> Result<(), String> {
    require_vmap_import(ctx)?;
    let mut generation = generation(ctx, generation_id)?;
    require_verified(generation.state)?;
    retire_active(ctx, generation.map_id);
    generation.state = ACTIVE;
    ctx.db.game_vmap_generation().id().update(generation);
    Ok(())
}

#[reducer]
pub fn mark_empty_vmap(ctx: &ReducerContext, map_id: u32) -> Result<(), String> {
    require_vmap_import(ctx)?;
    if map_id <= 1 {
        return Err("a continent requires a collision generation".into());
    }
    retire_active(ctx, map_id);
    crate::import_meta::stamp(
        ctx,
        &lyracore_shared::vmap::empty_vmap_family(map_id),
        &lyracore_shared::vmap::whole_instance_selection(map_id),
        "no collidable static models in WDT or ADTs",
        0,
    );
    Ok(())
}

fn retire_active(ctx: &ReducerContext, map_id: u32) {
    let generations = ctx.db.game_vmap_generation();
    for mut active in generations.by_map_state().filter((map_id, ACTIVE)) {
        active.state = DISCARDED;
        generations.id().update(active);
    }
}

/// Marks a non-active generation discarded and removes one batch; repeat until its row is gone.
#[reducer]
pub fn discard_vmap_generation(ctx: &ReducerContext, generation_id: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let generations = ctx.db.game_vmap_generation();
    let Some(mut generation) = generations.id().find(generation_id) else {
        return Ok(());
    };
    if generation.state == ACTIVE {
        return Err("cannot discard the active vmap generation".to_string());
    }
    if generation.state != DISCARDED {
        generation.state = DISCARDED;
        generations.id().update(generation);
    }
    remove_discarded_batch(ctx, generation_id);
    Ok(())
}

/// Removes one batch of an already discarded generation and refuses any other state.
#[reducer]
pub fn remove_discarded_vmap_generation(
    ctx: &ReducerContext,
    generation_id: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let Some(generation) = ctx.db.game_vmap_generation().id().find(generation_id) else {
        return Ok(());
    };
    if generation.state != DISCARDED {
        return Err(format!("vmap generation {generation_id} is not discarded"));
    }
    remove_discarded_batch(ctx, generation_id);
    Ok(())
}

// One call deletes whole cells until about this much is gone, so a transaction stays small.
const DISCARD_BATCH_BYTES: usize = 4 * 1024 * 1024;
const DISCARD_ROW_OVERHEAD_BYTES: usize = 64;

struct RemovalBudget {
    bytes_left: usize,
}

impl RemovalBudget {
    fn charge(&mut self, payload_bytes: usize) {
        self.bytes_left = self
            .bytes_left
            .saturating_sub(payload_bytes + DISCARD_ROW_OVERHEAD_BYTES);
    }

    fn admit(&mut self, payload_bytes: usize) -> bool {
        if self.exhausted() {
            return false;
        }
        self.charge(payload_bytes);
        true
    }

    fn take<R>(
        &mut self,
        rows: impl Iterator<Item = R>,
        payload_bytes: impl Fn(&R) -> usize,
        id: impl Fn(&R) -> u64,
    ) -> Vec<u64> {
        rows.take_while(|row| self.admit(payload_bytes(row)))
            .map(|row| id(&row))
            .collect()
    }

    fn exhausted(&self) -> bool {
        self.bytes_left == 0
    }
}

fn neighbour_keys(key: u64) -> impl Iterator<Item = u64> {
    let map_id = (key >> 32) as u32;
    let (cell_x, cell_y) = ((key >> 16) as u16, key as u16);
    [-1i16, 0, 1].into_iter().flat_map(move |dx| {
        [-1i16, 0, 1].into_iter().filter_map(move |dy| {
            let x = cell_x.checked_add_signed(dx).filter(|&v| v < 1024)?;
            let y = cell_y.checked_add_signed(dy).filter(|&v| v < 1024)?;
            Some(cell_key(map_id, x, y))
        })
    })
}

// Coverage at a cell derives from its 3 by 3 neighbourhood, so it sits next to a chunk cell.
fn remove_cell(ctx: &ReducerContext, generation_id: u64, key: u64, budget: &mut RemovalBudget) {
    let chunks = ctx.db.game_vmap_generation_chunk();
    let ids: Vec<u64> = chunks
        .by_generation_cell()
        .filter((generation_id, key))
        .map(|chunk| {
            budget.charge(chunk.blob.len());
            chunk.id
        })
        .collect();
    for id in ids {
        chunks.id().delete(id);
    }
    ctx.db
        .game_vmap_liquid_cell()
        .by_generation_cell()
        .delete((generation_id, key));
    let indoor_cells = ctx.db.game_vmap_indoor_cell();
    let ids: Vec<u64> = indoor_cells
        .by_generation_cell()
        .filter((generation_id, key))
        .map(|cell| cell.id)
        .collect();
    for id in ids {
        indoor_cells.id().delete(id);
    }
    let coverage = ctx.db.game_vmap_nav_coverage();
    for neighbour in neighbour_keys(key) {
        let ids: Vec<u64> = coverage
            .by_generation_cell()
            .filter((generation_id, neighbour))
            .map(|cell| {
                budget.charge(cell.walk.len() + cell.obs.len());
                cell.id
            })
            .collect();
        for id in ids {
            coverage.id().delete(id);
        }
    }
}

// Reads all receipt rows, then rows of the cells it deletes; the scans by generation run last.
fn remove_discarded_batch(ctx: &ReducerContext, generation_id: u64) {
    let mut budget = RemovalBudget {
        bytes_left: DISCARD_BATCH_BYTES,
    };
    let receipts = ctx.db.game_vmap_generation_receipt();
    let mut cells: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for receipt in receipts.by_generation().filter(&generation_id) {
        cells.entry(receipt.key).or_default().push(receipt.id);
    }
    for (key, receipt_ids) in cells {
        if budget.exhausted() {
            return;
        }
        remove_cell(ctx, generation_id, key, &mut budget);
        for id in receipt_ids {
            receipts.id().delete(id);
        }
    }
    if budget.exhausted() {
        return;
    }
    let chunks = ctx.db.game_vmap_generation_chunk();
    let ids = budget.take(
        chunks.by_generation().filter(&generation_id),
        |chunk| chunk.blob.len(),
        |chunk| chunk.id,
    );
    for id in ids {
        chunks.id().delete(id);
    }
    if budget.exhausted() {
        return;
    }
    let liquid_cells = ctx.db.game_vmap_liquid_cell();
    let ids = budget.take(
        liquid_cells.by_generation().filter(&generation_id),
        |_| 0,
        |cell| cell.id,
    );
    for id in ids {
        liquid_cells.id().delete(id);
    }
    if budget.exhausted() {
        return;
    }
    let indoor_cells = ctx.db.game_vmap_indoor_cell();
    let ids = budget.take(
        indoor_cells.by_generation().filter(&generation_id),
        |_| 0,
        |cell| cell.id,
    );
    for id in ids {
        indoor_cells.id().delete(id);
    }
    if budget.exhausted() {
        return;
    }
    let coverage = ctx.db.game_vmap_nav_coverage();
    let ids = budget.take(
        coverage.by_generation().filter(&generation_id),
        |cell| cell.walk.len() + cell.obs.len(),
        |cell| cell.id,
    );
    for id in ids {
        coverage.id().delete(id);
    }
    if budget.exhausted() {
        return;
    }
    ctx.db
        .game_vmap_nav_coverage_manifest()
        .generation_id()
        .delete(generation_id);
    ctx.db.game_vmap_generation().id().delete(generation_id);
}

fn require_coverage_preparable(state: u8) -> Result<(), String> {
    matches!(state, VERIFIED | ACTIVE)
        .then_some(())
        .ok_or_else(|| "vmap nav coverage needs a verified or active generation".to_string())
}

fn coverage_digest<'a>(
    cells: impl IntoIterator<Item = (u64, f32, &'a [u8], &'a [u8])>,
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(COVERAGE_MANIFEST_DOMAIN);
    for (key, base_z, walk, obs) in cells {
        hasher.update(&key.to_le_bytes());
        hasher.update(&base_z.to_le_bytes());
        hasher.update(&(walk.len() as u32).to_le_bytes());
        hasher.update(walk);
        hasher.update(&(obs.len() as u32).to_le_bytes());
        hasher.update(obs);
    }
    *hasher.finalize().as_bytes()
}

#[table(
    accessor = game_vmap_nav_coverage,
    index(accessor = by_generation, btree(columns = [generation_id])),
    index(accessor = by_generation_cell, btree(columns = [generation_id, cell_key]))
)]
pub struct VmapNavCoverage {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub generation_id: u64,
    pub cell_key: u64,
    pub map_id: u32,
    pub cell_x: u16,
    pub cell_y: u16,
    pub base_z: f32,
    pub walk: Vec<u8>,
    pub obs: Vec<u8>,
}

#[table(accessor = game_vmap_nav_coverage_manifest, public)]
pub struct VmapNavCoverageManifest {
    #[primary_key]
    pub generation_id: u64,
    pub map_id: u32,
    pub cell_count: u32,
    pub digest: Vec<u8>,
    pub complete: bool,
}

#[derive(spacetimedb::SpacetimeType)]
pub struct VmapNavCoverageCell {
    pub cell_x: u16,
    pub cell_y: u16,
}

// Derive from this generation's staged neighbourhood, never the currently active geometry.
fn coverage_neighborhood_tris(
    ctx: &ReducerContext,
    generation_id: u64,
    map_id: u32,
    cell_x: u16,
    cell_y: u16,
) -> Vec<VmapTri> {
    let chunks = ctx.db.game_vmap_generation_chunk();
    let mut tris = Vec::new();
    for dx in [-1i16, 0, 1] {
        let Some(nx) = cell_x.checked_add_signed(dx).filter(|&v| (v as u32) < 1024) else {
            continue;
        };
        for dy in [-1i16, 0, 1] {
            let Some(ny) = cell_y.checked_add_signed(dy).filter(|&v| (v as u32) < 1024) else {
                continue;
            };
            let key = cell_key(map_id, nx, ny);
            for row in chunks.by_generation_cell().filter((generation_id, key)) {
                match decode(&row.blob) {
                    Ok(mut t) => tris.append(&mut t),
                    Err(err) => spacetimedb::log::error!(
                        "vmap generation {generation_id} chunk {key} does not decode: {err:?}"
                    ),
                }
            }
        }
    }
    tris
}

#[reducer]
pub fn prepare_vmap_nav_coverage(
    ctx: &ReducerContext,
    generation_id: u64,
    cells: Vec<VmapNavCoverageCell>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let generation = generation(ctx, generation_id)?;
    require_coverage_preparable(generation.state)?;
    require_fresh_coverage(ctx, generation_id)?;
    let coverage = ctx.db.game_vmap_nav_coverage();
    let mut inserted = false;
    for cell in cells {
        let key = cell_key(generation.map_id, cell.cell_x, cell.cell_y);
        if coverage
            .by_generation_cell()
            .filter((generation_id, key))
            .next()
            .is_some()
        {
            continue;
        }
        let tris = coverage_neighborhood_tris(
            ctx,
            generation_id,
            generation.map_id,
            cell.cell_x,
            cell.cell_y,
        );
        if tris.is_empty() {
            continue;
        }
        let heights =
            crate::terrain::cell_heights(ctx, generation.map_id, cell.cell_x, cell.cell_y);
        let Some(derived) =
            lyracore_shared::nav::derive_cell(cell.cell_x, cell.cell_y, heights.as_deref(), &tris)
        else {
            continue;
        };
        coverage.insert(VmapNavCoverage {
            id: 0,
            generation_id,
            cell_key: key,
            map_id: generation.map_id,
            cell_x: cell.cell_x,
            cell_y: cell.cell_y,
            base_z: derived.base_z,
            walk: derived.walk,
            obs: derived.obs,
        });
        inserted = true;
    }
    if inserted && crate::nav::coverage_generation(ctx, generation.map_id) == Some(generation_id) {
        crate::nav::record_change(ctx)?;
    }
    Ok(())
}

#[reducer]
pub fn finalize_vmap_nav_coverage(ctx: &ReducerContext, generation_id: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let generation = generation(ctx, generation_id)?;
    require_coverage_preparable(generation.state)?;
    require_fresh_coverage(ctx, generation_id)?;
    let mut cells: Vec<VmapNavCoverage> = ctx
        .db
        .game_vmap_nav_coverage()
        .by_generation()
        .filter(&generation_id)
        .collect();
    cells.sort_unstable_by_key(|cell| cell.cell_key);
    let digest = coverage_digest(cells.iter().map(|cell| {
        (
            cell.cell_key,
            cell.base_z,
            cell.walk.as_slice(),
            cell.obs.as_slice(),
        )
    }))
    .to_vec();
    let cell_count = cells.len() as u32;
    let manifests = ctx.db.game_vmap_nav_coverage_manifest();
    match manifests.generation_id().find(generation_id) {
        Some(mut row) => {
            row.cell_count = cell_count;
            row.digest = digest;
            row.complete = true;
            manifests.generation_id().update(row);
        }
        None => {
            manifests.insert(VmapNavCoverageManifest {
                generation_id,
                map_id: generation.map_id,
                cell_count,
                digest,
                complete: true,
            });
        }
    }
    Ok(())
}

/// Marks the coverage manifests of `map_id`'s verified and active vmap generations incomplete,
/// which means stale; see docs/data-ingestion.md#navigation-coverage.
pub(crate) fn invalidate_nav_coverage(ctx: &ReducerContext, map_id: u32) {
    let manifests = ctx.db.game_vmap_nav_coverage_manifest();
    let generations = ctx.db.game_vmap_generation();
    let stale: Vec<_> = manifests
        .iter()
        .filter(|manifest| manifest.map_id == map_id && manifest.complete)
        .filter(|manifest| {
            generations
                .id()
                .find(manifest.generation_id)
                .is_some_and(|generation| require_coverage_preparable(generation.state).is_ok())
        })
        .collect();
    for mut manifest in stale {
        manifest.complete = false;
        manifests.generation_id().update(manifest);
    }
}

// About 3.9 MB of coverage rows; a call ends with the band that reaches it, so at most 10.3 MB.
const COVERAGE_CLEAR_BUDGET_CELLS: u32 = 2_500;

/// Whether `generation_id`'s coverage is stale: its manifest exists and is incomplete.
fn stale_coverage(ctx: &ReducerContext, generation_id: u64) -> bool {
    ctx.db
        .game_vmap_nav_coverage_manifest()
        .generation_id()
        .find(generation_id)
        .is_some_and(|manifest| !manifest.complete)
}

fn require_fresh_coverage(ctx: &ReducerContext, generation_id: u64) -> Result<(), String> {
    if stale_coverage(ctx, generation_id) {
        return Err(format!(
            "vmap generation {generation_id} has stale Navigation Coverage; clear it with clear_vmap_nav_coverage first"
        ));
    }
    Ok(())
}

/// Deletes a bounded batch of stale coverage; the last call deletes the manifest.
#[reducer]
pub fn clear_vmap_nav_coverage(ctx: &ReducerContext, generation_id: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let generation = generation(ctx, generation_id)?;
    require_coverage_preparable(generation.state)?;
    if !stale_coverage(ctx, generation_id) {
        return Err(format!(
            "vmap generation {generation_id} has no stale Navigation Coverage to clear"
        ));
    }
    let coverage = ctx.db.game_vmap_nav_coverage().by_generation_cell();
    let removal =
        crate::geometry_generation::remove_in_bands(COVERAGE_CLEAR_BUDGET_CELLS, |first, last| {
            let range =
                cell_key(generation.map_id, first, 0)..=cell_key(generation.map_id, last, 1023);
            coverage.delete((generation_id, range)) as u32
        });
    if removal.finished {
        ctx.db
            .game_vmap_nav_coverage_manifest()
            .generation_id()
            .delete(generation_id);
    }
    Ok(())
}

pub(crate) fn active_vmap_nav_coverage_manifest(
    ctx: &ReducerContext,
    map_id: u32,
) -> Option<VmapNavCoverageManifest> {
    let generation_id = active_generation_id(ctx, map_id)?;
    ctx.db
        .game_vmap_nav_coverage_manifest()
        .generation_id()
        .find(generation_id)
        .filter(|manifest| manifest.complete)
}

pub(crate) fn imported_geometry(ctx: &ReducerContext, map_id: u32, whole: bool) -> bool {
    let Some(active) = ctx
        .db
        .game_vmap_generation()
        .by_map_state()
        .filter((map_id, ACTIVE))
        .next()
    else {
        return whole
            && crate::import_meta::is_imported(
                ctx,
                &lyracore_shared::vmap::empty_vmap_family(map_id),
            );
    };
    !whole
        || whole_instance_ready(
            map_id,
            &active.selection_identity,
            active.expected_chunks,
            active.expected_bytes,
            || {
                ctx.db
                    .game_vmap_generation_chunk()
                    .by_generation()
                    .filter(&active.id)
                    .map(|chunk| triangle_count(&chunk.blob).unwrap_or(0))
                    .sum()
            },
        )
}

// The Host reads the whole index range before the first row, so count rows only when few bytes hold them.
fn whole_instance_ready(
    map_id: u32,
    selection: &str,
    chunks: u32,
    bytes: u64,
    count_triangles: impl FnOnce() -> usize,
) -> bool {
    use lyracore_shared::vmap::{
        whole_instance_selection, MAX_HEADER_BYTES, MAX_TRI_BYTES, MIN_INSTANCE_TRIANGLES,
    };
    let enough_bytes = u64::from(chunks) * MAX_HEADER_BYTES as u64
        + (MIN_INSTANCE_TRIANGLES * MAX_TRI_BYTES) as u64;
    selection == whole_instance_selection(map_id)
        && (bytes >= enough_bytes || count_triangles() >= MIN_INSTANCE_TRIANGLES)
}

pub(crate) fn active_generation_id(ctx: &ReducerContext, map_id: u32) -> Option<u64> {
    let load = || {
        ctx.db
            .game_vmap_generation()
            .by_map_state()
            .filter((map_id, ACTIVE))
            .next()
            .map(|generation| generation.id)
    };
    QUERY_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        match cache.as_mut() {
            Some(cache) => *cache.generations.entry(map_id).or_insert_with(load),
            None => load(),
        }
    })
}

pub(crate) fn vmap_enabled(ctx: &ReducerContext, map_id: u32) -> bool {
    rays_enabled(ctx) && active_generation_id(ctx, map_id).is_some()
}

/// Whether the active generation of `map_id` holds collision rows for the terrain cell at (x, y).
pub(crate) fn has_collision_cell(ctx: &ReducerContext, map_id: u32, x: f32, y: f32) -> bool {
    let Some(generation_id) = active_generation_id(ctx, map_id) else {
        return false;
    };
    let (Some(cell_x), Some(cell_y)) = (
        lyracore_shared::terrain::cell_index(x),
        lyracore_shared::terrain::cell_index(y),
    ) else {
        return false;
    };
    ctx.db
        .game_vmap_generation_chunk()
        .by_generation_cell()
        .filter((generation_id, cell_key(map_id, cell_x, cell_y)))
        .next()
        .is_some()
}

pub(crate) fn rays_enabled(ctx: &ReducerContext) -> bool {
    crate::nav::settings(ctx).vmap_enabled
}

enum CellTriangles {
    Owned(Vec<VmapTri>),
    Shared(Rc<[VmapTri]>),
}

impl AsRef<[VmapTri]> for CellTriangles {
    fn as_ref(&self) -> &[VmapTri] {
        match self {
            Self::Owned(triangles) => triangles,
            Self::Shared(triangles) => triangles,
        }
    }
}

fn fetcher(
    ctx: &ReducerContext,
    map_id: u32,
) -> impl FnMut(u16, u16) -> Option<CellTriangles> + '_ {
    let generation_id = active_generation_id(ctx, map_id);
    move |cx, cy| {
        let generation_id = generation_id?;
        let key = cell_key(map_id, cx, cy);
        let load = || {
            let mut tris = Vec::new();
            let mut any = false;
            for row in ctx
                .db
                .game_vmap_generation_chunk()
                .by_generation_cell()
                .filter((generation_id, key))
            {
                any = true;
                match decode(&row.blob) {
                    Ok(mut t) => tris.append(&mut t),
                    Err(err) => spacetimedb::log::error!(
                        "vmap generation {generation_id} chunk {key} does not decode: {err:?}"
                    ),
                }
            }
            any.then_some(tris)
        };
        QUERY_CACHE.with(|cache| match cache.borrow_mut().as_mut() {
            Some(cache) => cache.cell(generation_id, key, load),
            None => load().map(CellTriangles::Owned),
        })
    }
}

// GameObject levers use checkDynLos=false so their own collider cannot block use.
pub(crate) fn static_los_clear(
    ctx: &ReducerContext,
    map_id: u32,
    a: [f32; 3],
    b: [f32; 3],
) -> bool {
    !rays_enabled(ctx)
        || lyracore_shared::vmap::cast_ray(&mut fetcher(ctx, map_id), a, b, RayFlavor::Los)
            .is_none()
}

pub(crate) fn los_ray(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    a: [f32; 3],
    b: [f32; 3],
) -> Option<[f32; 3]> {
    rays_enabled(ctx)
        .then(|| ray(ctx, map_id, instance_id, a, b, RayFlavor::Los))
        .flatten()
}

pub(crate) fn collision_ray(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    a: [f32; 3],
    b: [f32; 3],
) -> Option<[f32; 3]> {
    rays_enabled(ctx)
        .then(|| ray(ctx, map_id, instance_id, a, b, RayFlavor::Collision))
        .flatten()
}

pub(crate) fn nearest_hit(
    a: [f32; 3],
    first: Option<[f32; 3]>,
    second: Option<[f32; 3]>,
) -> Option<[f32; 3]> {
    let distance = |p: [f32; 3]| p.iter().zip(a).map(|(x, y)| (x - y) * (x - y)).sum::<f32>();
    match (first, second) {
        (Some(x), Some(y)) => Some(if distance(x) <= distance(y) { x } else { y }),
        (x, None) | (None, x) => x,
    }
}

fn ray(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    a: [f32; 3],
    b: [f32; 3],
    flavor: RayFlavor,
) -> Option<[f32; 3]> {
    let static_hit = lyracore_shared::vmap::cast_ray(&mut fetcher(ctx, map_id), a, b, flavor);
    nearest_hit(
        a,
        static_hit,
        crate::go_collider::ray(ctx, map_id, instance_id, a, b),
    )
}

#[cfg(feature = "debug_reducers")]
pub(crate) fn probe_rays(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    a: [f32; 3],
    b: [f32; 3],
) -> (Option<[f32; 3]>, Option<[f32; 3]>) {
    (
        ray(ctx, map_id, instance_id, a, b, RayFlavor::Los),
        ray(ctx, map_id, instance_id, a, b, RayFlavor::Collision),
    )
}

const FLOOR_PROBE_UP_YD: f32 = 2.0;
const FLOOR_PROBE_DOWN_YD: f32 = 200.0;

/// TerrainInfo::GetHeightStatic prefers a model floor in a cave. When far below
/// terrain, also check just overhead and near the outdoor surface before falling back.
pub(crate) fn underground_height(
    ctx: &ReducerContext,
    map_id: u32,
    x: f32,
    y: f32,
    z: f32,
    surface: f32,
) -> Option<f32> {
    if !vmap_enabled(ctx, map_id) {
        return None;
    }
    let mut fetch = fetcher(ctx, map_id);
    let mut probe = |from, to| {
        lyracore_shared::vmap::cast_ray(&mut fetch, [x, y, from], [x, y, to], RayFlavor::Collision)
            .map(|hit| hit[2])
    };
    let start = z + FLOOR_PROBE_UP_YD;
    let outside = surface + FLOOR_PROBE_UP_YD;
    probe(start, start - 10_000.0)
        .or_else(|| probe(start, start + 10.0))
        .or_else(|| probe(outside, outside - 10.0))
}

pub(crate) fn floor_z(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    x: f32,
    y: f32,
    probe_z: f32,
) -> Option<f32> {
    let top = [x, y, probe_z + FLOOR_PROBE_UP_YD];
    let bottom = [x, y, probe_z - FLOOR_PROBE_DOWN_YD];
    collision_ray(ctx, map_id, instance_id, top, bottom).map(|hit| hit[2])
}

// GridMap::GetHeightStatic retries static models only. Keep the ordinary
// dynamic collider range and the walkability-specific floor probe separate.
fn snap_probes(
    z: f32,
    ground: Option<f32>,
    mut probe: impl FnMut(f32, f32) -> Option<f32>,
) -> Option<f32> {
    let start = z + FLOOR_PROBE_UP_YD;
    let depth = ground
        .filter(|surface| start - surface > 10.0)
        .map_or(10.0, |surface| start - surface + 1.0);
    if let Some(hit) = probe(start, start - depth.max(10_000.0)) {
        return Some(hit);
    }
    let surface = ground.filter(|surface| *surface > start)?;
    if surface - start > 30.0 {
        if let Some(hit) = probe(start, start + depth) {
            return Some(hit);
        }
    }
    let outside = surface + FLOOR_PROBE_UP_YD;
    probe(outside, outside - 10.0)
}

pub(crate) fn snap_floor_z(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    x: f32,
    y: f32,
    z: f32,
    ground: Option<f32>,
) -> Option<f32> {
    if !rays_enabled(ctx) {
        return None;
    }
    let mut fetch = fetcher(ctx, map_id);
    let model = snap_probes(z, ground, |from, to| {
        lyracore_shared::vmap::cast_ray(&mut fetch, [x, y, from], [x, y, to], RayFlavor::Collision)
            .map(|p| p[2])
    });
    let top = [x, y, z + FLOOR_PROBE_UP_YD];
    let dynamic = crate::go_collider::ray(
        ctx,
        map_id,
        instance_id,
        top,
        [x, y, z - FLOOR_PROBE_DOWN_YD],
    );
    nearest_hit(top, model.map(|h| [x, y, h]), dynamic).map(|p| p[2])
}

#[test]
fn snap_looks_deep_before_retrying_above_a_cave() {
    let floor = |ground, height: f32| {
        snap_probes(0.0, ground, |a, b| {
            (a.min(b)..=a.max(b)).contains(&height).then_some(height)
        })
    };
    assert_eq!(floor(None, -500.0), Some(-500.0));
    assert_eq!(floor(Some(90.0), 8.0), Some(8.0));
    assert_eq!(floor(Some(25.0), 8.0), None);
    assert_eq!(floor(Some(90.0), 89.0), Some(89.0));
    assert_eq!(floor(None, 8.0), None);
}

pub(crate) fn walking_floor_z(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    x: f32,
    y: f32,
    probe_z: f32,
) -> Option<f32> {
    if !rays_enabled(ctx) {
        return None;
    }
    let top = [x, y, probe_z + FLOOR_PROBE_UP_YD];
    let bottom = [x, y, probe_z - FLOOR_PROBE_DOWN_YD];
    nearest_hit(
        top,
        lyracore_shared::vmap::cast_floor(&mut fetcher(ctx, map_id), top, bottom),
        crate::go_collider::floor_ray(ctx, map_id, instance_id, top, bottom),
    )
    .map(|point| point[2])
}

#[cfg(feature = "debug_reducers")]
pub(crate) fn probe_floor_z(
    ctx: &ReducerContext,
    map_id: u32,
    instance_id: u64,
    x: f32,
    y: f32,
    probe_z: f32,
) -> Option<f32> {
    let top = [x, y, probe_z + FLOOR_PROBE_UP_YD];
    let bottom = [x, y, probe_z - FLOOR_PROBE_DOWN_YD];
    ray(ctx, map_id, instance_id, top, bottom, RayFlavor::Collision).map(|hit| hit[2])
}

pub(crate) fn model_liquid(
    ctx: &ReducerContext,
    map_id: u32,
    x: f32,
    y: f32,
    z: f32,
) -> Option<(f32, f32, bool)> {
    use lyracore_shared::terrain::cell_index;
    let (cx, cy) = (cell_index(x)?, cell_index(y)?);
    let generation_id = active_generation_id(ctx, map_id)?;
    // Most movement samples land in a dry cell. Avoid decoding its full collision mesh.
    ctx.db
        .game_vmap_liquid_cell()
        .by_generation_cell()
        .filter((generation_id, cell_key(map_id, cx, cy)))
        .next()?;
    let triangles = fetcher(ctx, map_id)(cx, cy)?;
    lyracore_shared::vmap::model_liquid(triangles.as_ref(), x, y, z)
}

pub(crate) fn area_info(
    ctx: &ReducerContext,
    map_id: u32,
    x: f32,
    y: f32,
    z: f32,
) -> Option<lyracore_shared::vmap::AreaInfo> {
    if !vmap_enabled(ctx, map_id) {
        return None;
    }
    let top = [x, y, z + FLOOR_PROBE_UP_YD];
    let bottom = [x, y, z - lyracore_shared::vmap::AREA_PROBE_DOWN_YD];
    lyracore_shared::vmap::cast_ray_area(&mut fetcher(ctx, map_id), top, bottom)
}

#[table(
    accessor = game_vmap_liquid_cell,
    index(accessor = by_generation, btree(columns = [generation_id])),
    index(accessor = by_generation_cell, btree(columns = [generation_id, key]))
)]
pub struct VmapLiquidCell {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub generation_id: u64,
    pub key: u64,
}

#[table(
    accessor = game_vmap_indoor_cell,
    index(accessor = by_generation, btree(columns = [generation_id])),
    index(accessor = by_generation_cell, btree(columns = [generation_id, key]))
)]
pub struct VmapIndoorCell {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub generation_id: u64,
    pub key: u64,
}

fn tri_is_indoor(tri: &VmapTri) -> bool {
    match tri.class {
        lyracore_shared::vmap::TriClass::Wmo { mogp_flags, .. } => {
            lyracore_shared::vmap::group_is_indoor(mogp_flags)
        }
        lyracore_shared::vmap::TriClass::M2 | lyracore_shared::vmap::TriClass::Liquid { .. } => {
            false
        }
    }
}

fn record_indoor_cells(
    ctx: &ReducerContext,
    generation_id: u64,
    keys: impl IntoIterator<Item = u64>,
) {
    let cells = ctx.db.game_vmap_indoor_cell();
    for key in keys {
        cells.insert(VmapIndoorCell {
            id: 0,
            generation_id,
            key,
        });
    }
}

fn cell_may_be_indoor(ctx: &ReducerContext, map_id: u32, x: f32, y: f32) -> bool {
    let Some(generation_id) = active_generation_id(ctx, map_id) else {
        return false;
    };
    let (Some(cell_x), Some(cell_y)) = (
        lyracore_shared::terrain::cell_index(x),
        lyracore_shared::terrain::cell_index(y),
    ) else {
        return false;
    };
    ctx.db
        .game_vmap_indoor_cell()
        .by_generation_cell()
        .filter((generation_id, cell_key(map_id, cell_x, cell_y)))
        .next()
        .is_some()
}

fn model_area(
    ctx: &ReducerContext,
    map_id: u32,
    x: f32,
    y: f32,
    z: f32,
) -> Option<lyracore_shared::vmap::AreaInfo> {
    last_area(map_id, [x, y, z], || {
        cell_may_be_indoor(ctx, map_id, x, y)
            .then(|| area_info(ctx, map_id, x, y, z))
            .flatten()
    })
}

/// The rules of one move ask about the same point, so the query keeps its last answer.
fn last_area(
    map_id: u32,
    at: [f32; 3],
    read: impl FnOnce() -> Option<lyracore_shared::vmap::AreaInfo>,
) -> Option<lyracore_shared::vmap::AreaInfo> {
    if let Some((map, point, info)) = QUERY_CACHE.with_borrow(|cache| cache.as_ref()?.area) {
        if (map, point) == (map_id, at) {
            return info;
        }
    }
    let info = read();
    QUERY_CACHE.with_borrow_mut(|cache| {
        if let Some(cache) = cache {
            cache.area = Some((map_id, at, info));
        }
    });
    info
}

pub(crate) fn area_override(
    ctx: &ReducerContext,
    map_id: u32,
    x: f32,
    y: f32,
    z: f32,
) -> Option<u32> {
    let info = model_area(ctx, map_id, x, y, z)?;
    let area = info.area_id?;
    // GridMap.cpp GetAreaInfo ignores model floors concealed by terrain.
    if crate::terrain::ground_z(ctx, map_id, x, y)
        .is_some_and(|ground| z + 2.0 > ground && ground > info.point[2])
    {
        return None;
    }
    Some(area)
}

pub(crate) fn is_indoor(ctx: &ReducerContext, map_id: u32, x: f32, y: f32, z: f32) -> bool {
    model_area(ctx, map_id, x, y, z).is_some_and(|info| info.indoor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_held_model_area_answers_for_one_point_of_one_query() {
        let area = |indoor| {
            Some(lyracore_shared::vmap::AreaInfo {
                area_id: None,
                group_id: 0,
                indoor,
                point: [0.; 3],
            })
        };
        let unread = || panic!("read the same point twice");
        let (cellar, yard) = ([1., 2., 3.], [1., 2., 9.]);
        with_query_cache(|| {
            assert_eq!(last_area(0, cellar, || area(true)), area(true));
            assert_eq!(last_area(0, cellar, unread), area(true));
            assert_eq!(last_area(0, yard, || area(false)), area(false));
            assert_eq!(last_area(0, cellar, || None), None);
            assert_eq!(last_area(0, cellar, unread), None);
            assert_eq!(last_area(1, cellar, || area(true)), area(true));
        });
        with_query_cache(|| assert_eq!(last_area(1, cellar, || None), None));
        assert_eq!(last_area(1, cellar, || area(true)), area(true));
        assert_eq!(last_area(1, cellar, || None), None);
    }

    #[test]
    fn whole_instance_readiness_rejects_an_entrance_slice_wrong_map_and_tiny_generation() {
        let selection = "map=36;whole-instance";
        let unread = || panic!("enough bytes need no row read");
        assert!(whole_instance_ready(36, selection, 2, 5_018, unread));
        assert!(whole_instance_ready(36, selection, 2, 5_017, || 100));
        assert!(whole_instance_ready(36, selection, 1, 1_300, || 100));
        assert!(!whole_instance_ready(36, selection, 2, 4_465, || 99));
        assert!(!whole_instance_ready(33, selection, 1, 180_000, unread));
        assert!(!whole_instance_ready(
            36,
            "map=36;instance-slice=deadmines-entry-exit",
            9,
            180_000,
            unread
        ));
    }

    #[test]
    fn initial_vmap_approval_requires_the_reviewed_active_set_and_a_finished_import() {
        let generations = [(1, DISCARDED), (2, ACTIVE), (3, ACTIVE)];
        assert!(check_approval(generations.into_iter(), vec![3, 2]).is_ok());
        for ids in [vec![], vec![2], vec![1, 2], vec![2, 2, 3]] {
            assert!(check_approval(generations.into_iter(), ids).is_err());
        }
        assert!(check_approval(std::iter::empty(), vec![]).is_err());
        for state in [STAGING, VERIFIED] {
            assert!(check_approval([(2, ACTIVE), (3, state)].into_iter(), vec![2]).is_err());
        }
    }

    #[test]
    fn repeated_rays_decode_each_static_cell_once_and_generation_changes_reload_it() {
        use lyracore_shared::vmap::{cast_ray, encode, TriClass};
        let wall = |x| {
            vec![VmapTri {
                verts: [[x, 1199.0, 49.0], [x, 1202.0, 49.0], [x, 1200.0, 52.0]],
                class: TriClass::Wmo {
                    group_id: 1,
                    mogp_flags: 0,
                },
            }]
        };
        let mut cache = QueryCache::default();
        let mut decodes = 0;
        let from = [1200.0, 1200.0, 50.0];
        let to = [1201.0, 1200.0, 50.0];
        let first_blob = encode(&wall(1200.25));
        let mut first_count = 0;
        for query in 0..32 {
            let hit = cast_ray(
                &mut |cx, cy| {
                    cache.cell(7, cell_key(0, cx, cy), || {
                        decodes += 1;
                        Some(decode(&first_blob).unwrap())
                    })
                },
                from,
                to,
                RayFlavor::Los,
            );
            assert_eq!(hit, Some([1200.25, 1200.0, 50.0]));
            if query == 0 {
                first_count = decodes;
            }
            assert_eq!(decodes, first_count);
        }
        let next_blob = encode(&wall(1200.75));
        let next_hit = cast_ray(
            &mut |cx, cy| {
                cache.cell(8, cell_key(0, cx, cy), || {
                    decodes += 1;
                    Some(decode(&next_blob).unwrap())
                })
            },
            from,
            to,
            RayFlavor::Collision,
        );
        assert_eq!(next_hit, Some([1200.75, 1200.0, 50.0]));
        assert_eq!(decodes, first_count * 2);
    }

    #[test]
    fn nested_casts_share_the_generation_and_cells() {
        with_query_cache(|| {
            QUERY_CACHE.with_borrow_mut(|cache| {
                let cache = cache.as_mut().unwrap();
                cache.generations.insert(0, Some(7));
                cache.cell(7, 2, || Some(Vec::new()));
            });
            for _ in 0..10 {
                with_query_cache(|| {
                    QUERY_CACHE.with_borrow_mut(|cache| {
                        let cache = cache.as_mut().unwrap();
                        assert_eq!(cache.generations[&0], Some(7));
                        assert!(cache.cell(7, 2, || panic!("reloaded cell")).is_some());
                    });
                });
            }
        });
        with_query_cache(|| {
            QUERY_CACHE.with_borrow(|cache| {
                let cache = cache.as_ref().unwrap();
                assert!(cache.generations.is_empty() && cache.cells.is_empty());
            });
        });
        QUERY_CACHE.with_borrow(|cache| assert!(cache.is_none()));
    }

    #[test]
    fn cached_missing_cells_have_a_fixed_memory_bound() {
        let mut cache = QueryCache::default();
        for key in 0..QUERY_CACHE_CELLS as u64 + 1 {
            assert!(cache.cell(7, key, || None).is_none());
            assert!(cache.cells.len() <= QUERY_CACHE_CELLS);
        }
        assert_eq!(cache.cells.len(), 1);
        assert_eq!(cache.bytes, 0);
    }

    #[test]
    fn oversized_cells_keep_the_decoded_allocation_and_leave_the_cache_unchanged() {
        let mut cache = QueryCache::default();
        let triangle = VmapTri {
            verts: [[0.0; 3]; 3],
            class: lyracore_shared::vmap::TriClass::M2,
        };
        let cached = cache.cell(7, 1, || Some(vec![triangle])).unwrap();
        let cached_pointer = cached.as_ref().as_ptr();
        let triangles = vec![triangle; QUERY_CACHE_BYTES / std::mem::size_of::<VmapTri>() + 1];
        let decoded_pointer = triangles.as_ptr();

        let oversized = cache.cell(7, 2, || Some(triangles)).unwrap();
        assert_eq!(oversized.as_ref().as_ptr(), decoded_pointer);
        assert_eq!(cache.cells.len(), 1);
        assert_eq!(cache.bytes, std::mem::size_of::<VmapTri>());
        let retained = cache
            .cell(7, 1, || panic!("the cached cell must not be loaded again"))
            .unwrap();
        assert_eq!(retained.as_ref().as_ptr(), cached_pointer);
    }

    #[test]
    fn only_a_complete_staging_generation_can_be_verified() {
        assert!(require_staging(STAGING).is_ok());
        assert!(require_complete(2, 2).is_ok());
        assert_eq!(
            require_complete(2, 1),
            Err("vmap generation has 1/2 chunks".to_string())
        );
        assert_eq!(
            require_staging(VERIFIED),
            Err("vmap generation is not staging".to_string())
        );
    }

    #[test]
    fn activation_requires_verification() {
        assert!(require_verified(VERIFIED).is_ok());
        for state in [STAGING, ACTIVE, DISCARDED] {
            assert_eq!(
                require_verified(state),
                Err("only a verified vmap generation can be activated".to_string())
            );
        }
    }

    #[test]
    fn a_discard_batch_stops_near_its_byte_budget_and_always_removes_a_row() {
        let largest_chunk_row = 20_000;
        let mut budget = RemovalBudget {
            bytes_left: DISCARD_BATCH_BYTES,
        };
        let rows = (0..1_000u64).map(|id| (id, largest_chunk_row));
        let taken = budget.take(rows, |row| row.1, |row| row.0);
        assert_eq!(taken, (0..210).collect::<Vec<_>>());
        assert!(budget.exhausted());

        let mut budget = RemovalBudget {
            bytes_left: DISCARD_BATCH_BYTES,
        };
        let oversized = [(7, DISCARD_BATCH_BYTES * 2), (8, 1)];
        assert_eq!(
            budget.take(oversized.into_iter(), |row| row.1, |row| row.0),
            [7]
        );
    }

    #[test]
    fn coverage_removal_reaches_every_neighbour_inside_the_map_grid() {
        assert_eq!(
            neighbour_keys(cell_key(36, 0, 5)).collect::<Vec<_>>(),
            [(0, 4), (0, 5), (0, 6), (1, 4), (1, 5), (1, 6)].map(|(x, y)| cell_key(36, x, y))
        );
        assert_eq!(neighbour_keys(cell_key(0, 1023, 1023)).count(), 4);
    }

    #[test]
    fn manifest_requires_exact_bytes_digest_and_canonical_order() {
        let first = [0x01, 0x02];
        let second = [0x03];
        let canonical = [(7, 0, first.as_slice()), (9, 0, second.as_slice())];
        let digest = manifest_digest(canonical);

        assert!(require_manifest(3, &digest, canonical).is_ok());
        assert_eq!(
            require_manifest(2, &digest, canonical),
            Err("vmap generation has 3/2 manifest bytes".to_string())
        );
        let mismatch =
            Err("vmap generation manifest digest does not match staged chunks".to_string());
        assert_eq!(
            require_manifest(
                3,
                &digest,
                [(9, 0, second.as_slice()), (7, 0, first.as_slice())]
            ),
            mismatch,
            "the same chunks in a different order have a different manifest"
        );
        assert_eq!(require_manifest(3, &[0; 32], canonical), mismatch);
    }

    #[test]
    fn only_indoor_wmo_triangles_mark_a_cell() {
        use lyracore_shared::vmap::{TriClass, VmapTri, WMO_GROUP_OUTDOOR_FLAG};
        let tri = |class| VmapTri {
            verts: [[0.0; 3]; 3],
            class,
        };
        assert!(tri_is_indoor(&tri(TriClass::Wmo {
            group_id: 1,
            mogp_flags: 0
        })));
        assert!(!tri_is_indoor(&tri(TriClass::Wmo {
            group_id: 1,
            mogp_flags: WMO_GROUP_OUTDOOR_FLAG
        })));
        assert!(!tri_is_indoor(&tri(TriClass::M2)));
    }

    #[test]
    fn restaging_requires_the_same_manifest_and_selection() {
        let row = VmapGeneration {
            id: 7,
            map_id: 0,
            state: STAGING,
            expected_chunks: 3,
            accepted_chunks: 0,
            expected_bytes: 12,
            manifest_digest: vec![0xAA; 32],
            source_identity: "client-1.12.1:abc".to_string(),
            selection_identity: "map=0;cells=0,0..1,1".to_string(),
        };
        assert!(same_stage_request(
            &row,
            0,
            3,
            12,
            &[0xAA; 32],
            "map=0;cells=0,0..1,1",
        ));
        assert!(
            !same_stage_request(&row, 0, 3, 12, &[0xBB; 32], "map=0;cells=0,0..1,1"),
            "a different manifest cannot resume the generation"
        );
        assert!(
            !same_stage_request(&row, 0, 3, 12, &[0xAA; 32], "map=0;cells=0,0..2,2"),
            "a different coverage selection cannot resume the generation"
        );
    }
}
