use anyhow::{bail, Context, Result};
use lyracore_shared::terrain::cell_key;
use lyracore_shared::vmap::{encode_shared_corners, TriClass, VmapTri};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use wow_dbc::DbcTable;
use wow_mpq::PatchChain;

use crate::nav::{Mesh, Placement, Tri};
use crate::shard::Shard;

// Apply local roll, local pitch, then calibrated world yaw.
pub(crate) fn apply_full(
    conv: crate::nav::Convention,
    rotation: [f32; 3],
    scale: f32,
    pos_w: [f32; 3],
    v: [f32; 3],
) -> [f32; 3] {
    let l = if conv.shuffle {
        [-v[2], -v[0], v[1]]
    } else {
        v
    };
    let mut p = [l[0] * scale, l[1] * scale, l[2] * scale];

    let (rs, rc) = rotation[2].to_radians().sin_cos();
    p = [p[0], rc * p[1] - rs * p[2], rs * p[1] + rc * p[2]];
    let (ps, pc) = rotation[0].to_radians().sin_cos();
    p = [pc * p[0] + ps * p[2], p[1], -ps * p[0] + pc * p[2]];
    let theta = (conv.sign * rotation[1] + conv.offset_deg).to_radians();
    let (ys, yc) = theta.sin_cos();
    [
        pos_w[0] + yc * p[0] - ys * p[1],
        pos_w[1] + ys * p[0] + yc * p[1],
        pos_w[2] + p[2],
    ]
}

type WmoAreas = HashMap<(u32, u32, u32), u32>;

fn wmo_areas(chain: &mut PatchChain) -> Result<WmoAreas> {
    use wow_dbc::vanilla_tables::wmo_area_table::WMOAreaTable;
    let mut table = crate::dbc::read_table::<WMOAreaTable>(chain)?;
    table.rows.sort_by_key(|row| row.id.id);
    let mut areas = HashMap::new();
    for row in table.rows {
        // DBCStores.cpp keeps the first exact triple. A -1 group is not a wildcard.
        let Ok(group) = u32::try_from(row.wmo_group_id) else {
            continue;
        };
        let key = (row.wmo_id, row.name_set_id, group);
        let value = lyracore_shared::vmap::area_group(group, row.area_table.id)
            .with_context(|| format!("WMO area exceeds build 5875 limits at {key:?}"))?;
        areas.entry(key).or_insert(value);
    }
    Ok(areas)
}

fn for_each_placement_tri(
    areas: &WmoAreas,
    p: &Placement,
    mesh: &Mesh,
    conv: crate::nav::Convention,
    mut emit: impl FnMut(VmapTri),
) {
    let pos_w = crate::nav::place_pos(p.position);
    let transform = |t: &Tri| {
        [
            apply_full(conv, p.rotation, p.scale, pos_w, t[0]),
            apply_full(conv, p.rotation, p.scale, pos_w, t[1]),
            apply_full(conv, p.rotation, p.scale, pos_w, t[2]),
        ]
    };
    match mesh {
        Mesh::Wmo(rows) => {
            let name_set = p.wmo.map_or(0, |placement| u32::from(placement.name_set));
            for w in rows {
                let group_id = areas
                    .get(&(w.root_id, name_set, w.group_id))
                    .copied()
                    .unwrap_or(w.group_id);
                emit(VmapTri {
                    verts: transform(&w.tri),
                    class: match w.liquid {
                        Some(magma) => TriClass::Liquid { group_id, magma },
                        None => TriClass::Wmo {
                            group_id,
                            mogp_flags: w.mogp_flags,
                        },
                    },
                });
            }
        }
        Mesh::M2(rows) => {
            for tri in rows {
                emit(VmapTri {
                    verts: transform(tri),
                    class: TriClass::M2,
                });
            }
        }
    }
}

fn tri_cell_range(t: &VmapTri) -> Option<(u16, u16, u16, u16)> {
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for v in &t.verts {
        for k in 0..2 {
            lo[k] = lo[k].min(v[k]);
            hi[k] = hi[k].max(v[k]);
        }
    }
    let (cx0, cx1) = (
        lyracore_shared::terrain::cell_index(hi[0])?,
        lyracore_shared::terrain::cell_index(lo[0])?,
    );
    let (cy0, cy1) = (
        lyracore_shared::terrain::cell_index(hi[1])?,
        lyracore_shared::terrain::cell_index(lo[1])?,
    );
    Some((cx0, cx1, cy0, cy1))
}

fn tri_cells(t: &VmapTri) -> impl Iterator<Item = (u16, u16)> {
    tri_cell_range(t)
        .into_iter()
        .flat_map(|(cx0, cx1, cy0, cy1)| {
            (cx0..=cx1).flat_map(move |cx| (cy0..=cy1).map(move |cy| (cx, cy)))
        })
}

const SPOOL_RECORD_BYTES: usize = 45;

struct VmapSpool {
    dir: PathBuf,
}

impl VmapSpool {
    fn new(map_id: u32) -> Result<Self> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "lyracore-vmap-{map_id}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    fn path(&self, key: u64) -> PathBuf {
        self.dir.join(format!("{key:016x}.bin"))
    }

    fn append(&self, key: u64, tri: VmapTri) -> Result<()> {
        let mut record = [0; SPOOL_RECORD_BYTES];
        let mut out = Cursor::new(&mut record[..]);
        for value in tri.verts.into_iter().flatten() {
            out.write_all(&value.to_le_bytes())?;
        }
        let (tag, group_id, flags) = match tri.class {
            TriClass::M2 => (0, 0, 0),
            TriClass::Wmo {
                group_id,
                mogp_flags,
            } => (1, group_id, mogp_flags),
            TriClass::Liquid { group_id, magma } => (2, group_id, u32::from(magma)),
        };
        out.write_all(&[tag])?;
        out.write_all(&group_id.to_le_bytes())?;
        out.write_all(&flags.to_le_bytes())?;
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path(key))?
            .write_all(&record)?;
        Ok(())
    }

    fn keys(&self) -> Result<Vec<u64>> {
        let mut keys = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Some(hex) = name.strip_suffix(".bin") else {
                continue;
            };
            keys.push(u64::from_str_radix(hex, 16).context("invalid vmap spool key")?);
        }
        keys.sort_unstable();
        Ok(keys)
    }

    fn for_each_shard(&self, key: u64, mut emit: impl FnMut(Vec<u8>) -> Result<()>) -> Result<()> {
        self.for_each_shard_tris(key, |tris| emit(encode_shared_corners(tris)))
    }

    fn for_each_shard_tris(
        &self,
        key: u64,
        mut emit: impl FnMut(&[VmapTri]) -> Result<()>,
    ) -> Result<()> {
        let mut file = std::io::BufReader::new(File::open(self.path(key))?);
        let mut tris = Vec::with_capacity(SHARD_TRIANGLES);
        loop {
            let mut bytes = [0u8; SPOOL_RECORD_BYTES];
            match file.read(&mut bytes[..1])? {
                0 => break,
                1 => file
                    .read_exact(&mut bytes[1..])
                    .context("truncated vmap spool record")?,
                _ => unreachable!(),
            }
            let mut at = 0;
            let mut verts = [[0.0; 3]; 3];
            for vertex in &mut verts {
                for value in vertex {
                    *value = f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
                    at += 4;
                }
            }
            let class = match bytes[at] {
                0 => TriClass::M2,
                2 => TriClass::Liquid {
                    group_id: u32::from_le_bytes(bytes[at + 1..at + 5].try_into().unwrap()),
                    magma: bytes[at + 5] != 0,
                },
                1 => {
                    at += 1;
                    let group_id = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
                    at += 4;
                    let mogp_flags = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
                    TriClass::Wmo {
                        group_id,
                        mogp_flags,
                    }
                }
                tag => bail!("invalid vmap spool class {tag}"),
            };
            tris.push(VmapTri { verts, class });
            if tris.len() == SHARD_TRIANGLES {
                emit(&tris)?;
                tris.clear();
            }
        }
        if !tris.is_empty() {
            emit(&tris)?;
        }
        Ok(())
    }
}

impl Drop for VmapSpool {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn sql_has_map(sql_output: &str, map_id: u32) -> Result<bool> {
    let value: serde_json::Value =
        serde_json::from_str(sql_output).context("parse JSON SQL map-ownership response")?;
    Ok(sql_column_rows(&value, &["map_id"])
        .iter()
        .any(|row| row[0].as_u64() == Some(map_id as u64)))
}

pub(crate) fn sql_column_rows<'a>(
    value: &'a serde_json::Value,
    columns: &[&str],
) -> Vec<Vec<&'a serde_json::Value>> {
    let mut rows = Vec::new();
    let Some(results) = value.as_array() else {
        return rows;
    };
    for result in results {
        let Some(elements) = result
            .pointer("/schema/elements")
            .and_then(serde_json::Value::as_array)
        else {
            continue;
        };
        let indices: Option<Vec<usize>> = columns
            .iter()
            .map(|column| {
                elements.iter().position(|element| {
                    element
                        .pointer("/name/some")
                        .and_then(serde_json::Value::as_str)
                        == Some(*column)
                })
            })
            .collect();
        let Some(indices) = indices else {
            continue;
        };
        for row in result
            .get("rows")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(row) = row.as_array() else {
                continue;
            };
            if let Some(values) = indices
                .iter()
                .map(|&index| row.get(index))
                .collect::<Option<Vec<_>>>()
            {
                rows.push(values);
            }
        }
    }
    rows
}

fn accepted_chunk_ids(
    shard: &Shard,
    generation_id: u64,
) -> Result<std::collections::HashSet<(u64, u32)>> {
    let output = shard.query_json(
        "vmap",
        &format!(
            "SELECT key, shard_ordinal FROM game_vmap_generation_receipt WHERE generation_id = {generation_id}"
        ),
    )?;
    let value: serde_json::Value =
        serde_json::from_str(&output).context("parse JSON SQL vmap generation-chunk response")?;
    let mut accepted = std::collections::HashSet::new();
    for row in sql_column_rows(&value, &["key", "shard_ordinal"]) {
        if let (Some(key), Some(ordinal)) = (row[0].as_u64(), row[1].as_u64()) {
            if let Ok(ordinal) = u32::try_from(ordinal) {
                accepted.insert((key, ordinal));
            }
        }
    }
    Ok(accepted)
}

pub(crate) fn active_generation_status(shard: &Shard, map_id: u32) -> Result<()> {
    let output = shard.query_json(
        "vmap",
        &format!(
            "SELECT id, map_id, state, expected_chunks, accepted_chunks, expected_bytes, manifest_digest, source_identity, selection_identity FROM game_vmap_generation WHERE map_id = {map_id} AND state = 2"
        ),
    )?;
    println!(
        "vmap active-generation status for map {map_id}:\n{}",
        output.trim()
    );
    Ok(())
}

fn preflight_map_ownership(shard: &Shard, map_id: u32) -> Result<()> {
    let query = |table: &str| -> Result<String> {
        shard
            .query_json("vmap", &format!("SELECT map_id FROM {table}"))
            .with_context(|| format!("query {table} map ownership"))
    };
    use crate::geometry_generation::{has_active, Kind};
    let owns = |kind: Kind, legacy: &str| -> Result<bool> {
        Ok(has_active(shard, map_id, kind)? || sql_has_map(&query(legacy)?, map_id)?)
    };
    if owns(Kind::Terrain, "game_terrain_chunk")? && owns(Kind::Navigation, "game_nav_chunk")? {
        Ok(())
    } else {
        bail!("target database {} does not own complete spatial map {map_id} (terrain and nav ownership are both required)", shard.db)
    }
}

fn preflight_instance_ownership(shard: &Shard, map_id: u32) -> Result<()> {
    let output = shard
        .query_json(
            "vmap",
            "SELECT id, hosts_instances FROM game_config WHERE id = 0",
        )
        .context("query Instance Pool ownership")?;
    if sql_owns_instance_pool(&output)? {
        Ok(())
    } else {
        bail!(
            "target Shard {} does not own Instance Pool populations for map {map_id}",
            shard.db
        )
    }
}

fn sql_owns_instance_pool(output: &str) -> Result<bool> {
    let value: serde_json::Value =
        serde_json::from_str(output).context("parse JSON SQL Instance Pool response")?;
    let rows = sql_column_rows(&value, &["id", "hosts_instances"]);
    Ok(rows.len() == 1 && rows[0][0].as_u64() == Some(0) && rows[0][1].as_bool() == Some(true))
}

pub(crate) fn run(
    data_dir: &str,
    scope: &crate::world_import_scope::WorldImportScope,
    apply: bool,
    shard: &Shard,
) -> Result<()> {
    if !scope.whole_instances
        && scope.bounded_slices.is_empty()
        && scope.instance_vmap_slices.is_empty()
    {
        println!(
            "vmap: scope {} has no bounded or instance vmap slices; no vmap generation to import",
            scope.name()
        );
        return Ok(());
    }
    let mut slices_by_map = BTreeMap::new();
    for slice in &scope.bounded_slices {
        slices_by_map
            .entry(slice.map_id)
            .or_insert_with(Vec::new)
            .push(slice);
    }
    for &map_id in slices_by_map.keys() {
        let map_id = u32::try_from(map_id).context("bounded slice map id is outside u32")?;
        preflight_map_ownership(shard, map_id)
            .with_context(|| format!("vmap scope {} map {map_id}", scope.name()))?;
    }
    let data_dir = Path::new(data_dir);
    let mut chain = crate::collision::open_geometry_chain(data_dir)?;
    let source_identity = format!("client-data-path:{}", data_dir.display());
    let mut plans = Vec::with_capacity(slices_by_map.len() + scope.instance_vmap_slices.len());
    for (map_id, slices) in slices_by_map {
        plans.push(
            build_plan(
                &mut chain,
                map_id,
                &slices,
                &source_identity,
                scope.name() != "legacy",
            )
            .with_context(|| {
                let names = slices
                    .iter()
                    .map(|slice| slice.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("vmap scope {} map {map_id} slices {names}", scope.name())
            })?,
        );
    }
    if scope.whole_instances {
        let maps = whole_instance_maps(scope, shard)?;
        plans.extend(whole_instance_plans(
            &mut chain,
            data_dir,
            maps,
            &source_identity,
        )?);
    }
    for slice in &scope.instance_vmap_slices {
        plans.push(
            build_instance_plan(&mut chain, data_dir, slice, &source_identity).with_context(
                || {
                    format!(
                        "vmap scope {} map {} instance slice {}",
                        scope.name(),
                        slice.map_id,
                        slice.name
                    )
                },
            )?,
        );
    }
    for plan in &plans {
        if plan.world_tris == 0 && plan.ownership == VmapOwnership::WholeInstance {
            continue;
        }
        println!(
            "vmap: map {} — {} world tris ({} WMO, {} M2) across {} cells, {} packed bytes ({:.1} KB, {} shard row(s))",
            plan.map_id,
            plan.world_tris,
            plan.wmo_tris,
            plan.world_tris - plan.wmo_tris,
            plan.keys.len(),
            plan.total_bytes,
            plan.total_bytes as f64 / 1024.0,
            plan.shard_rows
        );
        println!(
            "vmap: manifest {} generation {}",
            plan.manifest, plan.generation_id
        );
        if let Some(route) = &plan.route_evidence {
            println!(
                "vmap: instance route {} geometry_ready={} entry_floor={} supported_exit_sample={} supported_exit={} supported_exit_floor={} center_floor={} direct_step_hit={} violations={} diagnostics={}",
                route.name,
                route.geometry_ready(),
                format_point(route.samples.first().and_then(|sample| sample.support_floor)),
                route
.supported_exit_sample
.map(|index| index.to_string())
.unwrap_or_else(|| "none".to_owned()),
                format_position(
                    route
.supported_exit_sample
.and_then(|index| route.samples[index].supported_position())
                ),
                format_point(
                    route
.supported_exit_sample
.and_then(|index| route.samples[index].support_floor)
                ),
                format_point(route.samples.last().and_then(|sample| sample.support_floor)),
                format_hit(route.direct_step_hit),
                if route.violations.is_empty() {
                    "none".to_owned()
                } else {
                    route.violations.join(" | ")
                },
                if route.diagnostics.is_empty() {
                    "none".to_owned()
                } else {
                    route.diagnostics.join(" | ")
                }
            );
            println!(
                "vmap: instance selection keys={:?} selected_key_count={} selected_triangle_refs={} packed_key_count={} packed_row_count={} packed_bytes={}",
                route.selected_keys,
                route.selected_keys.len(),
                route.selected_tri_refs,
                plan.keys.len(),
                plan.shard_rows,
                plan.total_bytes,
            );
            for sample in &route.samples {
                println!(
                    "vmap: instance route sample={} x={:.4} y={:.4} authored_z={:.4} model_floor={} support_floor={} delta={} headroom={} step_hit={}",
                    sample.index,
                    sample.position[0],
                    sample.position[1],
                    sample.position[2],
                    format_point(sample.model_floor),
                    format_point(sample.support_floor),
                    sample
.floor_delta
.map(|value| format!("{value:.4}"))
.unwrap_or_else(|| "none".to_owned()),
                    format_hit(sample.headroom_hit),
                    format_hit(sample.step_hit),
                );
            }
        }
    }
    if !apply {
        print_instance_summary(&plans);
        println!("-- DRY RUN: would stage, append, verify, and activate each map generation, then delete each map's discarded generations");
        for plan in &plans {
            print_generations_to_delete(shard, plan)?;
            if replaces_coverage(shard, plan)? {
                println!("-- DRY RUN: {}", coverage_notice(shard, plan));
            }
            for notice in unfinished_generations(shard, plan)? {
                println!("-- DRY RUN: {notice}");
            }
        }
        return Ok(());
    }
    for plan in &plans {
        plan.require_route_support()?;
    }
    let mut coverage_notices = Vec::new();
    let applied = apply_plans(shard, &plans, &mut coverage_notices);
    // A rerun cannot find these again: the generation that had the coverage is gone.
    for notice in coverage_notices {
        println!("vmap: {notice}");
    }
    applied?;
    println!("vmap: applied.");
    Ok(())
}

fn apply_plans(
    shard: &Shard,
    plans: &[VmapPlan],
    coverage_notices: &mut Vec<String>,
) -> Result<()> {
    for plan in plans {
        if plan.ownership != VmapOwnership::Spatial {
            preflight_instance_ownership(shard, plan.map_id)?;
        }
        if plan.ownership == VmapOwnership::WholeInstance && plan.world_tris == 0 {
            shard.call_reducer_args("mark_empty_vmap", &[json!(plan.map_id)])?;
            remove_discarded_generations(shard, plan.map_id)?;
            continue;
        }
        // Ask first: the coverage goes with the generation that this run deletes.
        let replaces_coverage = replaces_coverage(shard, plan)?;
        remove_discarded_generations(shard, plan.map_id)?;
        apply_plan(shard, plan)?;
        if replaces_coverage {
            let notice = coverage_notice(shard, plan);
            println!("vmap: {notice}");
            coverage_notices.push(notice);
        }
        remove_discarded_generations(shard, plan.map_id)?;
    }
    print_instance_summary(plans);
    for plan in plans {
        for notice in unfinished_generations(shard, plan)? {
            println!("vmap: {notice}");
        }
    }
    Ok(())
}

fn print_instance_summary(plans: &[VmapPlan]) {
    if !plans
        .iter()
        .any(|plan| plan.ownership == VmapOwnership::WholeInstance)
    {
        return;
    }
    let mut maps = 0;
    let mut triangles = 0;
    let mut doodads = 0;
    let mut empty = 0;
    for plan in plans
        .iter()
        .filter(|p| p.ownership == VmapOwnership::WholeInstance)
    {
        maps += usize::from(plan.world_tris != 0);
        triangles += plan.world_tris;
        doodads += plan.skips.embedded_doodads;
        empty += plan.skips.empty_meshes;
    }
    println!("vmap: whole-map collision maps={maps} triangles={triangles} embedded_doodads_skipped={doodads} empty_placements_skipped={empty}");
}

struct VmapPlan {
    map_id: u32,
    ownership: VmapOwnership,
    source_identity: String,
    selection_identity: String,
    spool: VmapSpool,
    keys: Vec<u64>,
    total_bytes: usize,
    shard_rows: usize,
    manifest: String,
    generation_id: u64,
    world_tris: usize,
    wmo_tris: usize,
    skips: crate::nav::InstanceSkips,
    route_evidence: Option<InstanceRouteEvidence>,
}

impl VmapPlan {
    fn require_route_support(&self) -> Result<()> {
        let Some(route) = &self.route_evidence else {
            if self.ownership == VmapOwnership::InstancePool
                || lyracore_shared::vmap::INSTANCE_SLICE_MAPS.contains(&self.map_id)
            {
                bail!("map {} has no instance route evidence", self.map_id);
            }
            return Ok(());
        };
        anyhow::ensure!(
            route.geometry_ready(),
            "map {} instance route {} is not ready for staging: {}",
            self.map_id,
            route.name,
            route.violations.join(" | ")
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum VmapOwnership {
    Spatial,
    InstancePool,
    WholeInstance,
}

struct InstanceRouteEvidence {
    name: String,
    selected_keys: Vec<u64>,
    selected_tri_refs: usize,
    samples: Vec<InstanceRouteSample>,
    supported_exit_sample: Option<usize>,
    direct_step_hit: Option<[f32; 3]>,
    violations: Vec<String>,
    diagnostics: Vec<String>,
}

struct InstanceMapSource {
    map_id: u32,
    map_name: String,
    map_dbc_path: String,
    map_dbc_bytes: usize,
    map_dbc_blake3: String,
    wdt_path: String,
    wdt_bytes: usize,
    wdt_blake3: String,
}

impl InstanceRouteEvidence {
    fn geometry_ready(&self) -> bool {
        self.violations.is_empty()
    }
}

struct InstanceRouteSample {
    index: usize,
    position: [f32; 3],
    model_floor: Option<f32>,
    support_floor: Option<f32>,
    floor_delta: Option<f32>,
    headroom_hit: Option<[f32; 3]>,
    step_hit: Option<[f32; 3]>,
}

impl InstanceRouteSample {
    fn supported_position(&self) -> Option<[f32; 3]> {
        self.support_floor
            .map(|floor| [self.position[0], self.position[1], floor])
    }
}

fn build_plan(
    chain: &mut PatchChain,
    map_id: i64,
    slices: &[&crate::world_import_scope::BoundedMapSlice],
    source_identity: &str,
    restrict_to_scope: bool,
) -> Result<VmapPlan> {
    let map_id = u32::try_from(map_id).context("bounded slice map id is outside u32")?;
    let map_name = crate::terrain::map_dir(map_id)?;
    let mut selected_cells = BTreeSet::new();
    let mut placements = Vec::new();
    let mut placement_keys = HashSet::new();
    let mut tiles_read = 0u32;
    let mut selections = Vec::with_capacity(slices.len());
    let mut ranges = Vec::with_capacity(slices.len());
    for slice in slices {
        let range = crate::terrain::slice_cell_range(Some(slice.bounds), slice.sample, 0.0);
        for cell in [range.0, range.1, range.2, range.3] {
            if !(0..1024).contains(&cell) {
                bail!(
                    "slice {} has cell index {cell} outside the map square",
                    slice.name
                );
            }
        }
        let scan = crate::nav::scan_tiles(chain, map_name, map_id, range)?;
        if scan.cells.is_empty() {
            bail!("slice {} has no intersecting MCNK cells", slice.name);
        }
        let sample_cell = lyracore_shared::terrain::cell_index(slice.sample.0 as f32)
            .zip(lyracore_shared::terrain::cell_index(slice.sample.1 as f32));
        if !scan
            .cells
            .iter()
            .any(|row| Some((row.cell_x, row.cell_y)) == sample_cell)
        {
            bail!(
                "slice {} sample is not covered by its terrain cells",
                slice.name
            );
        }
        tiles_read += scan.tiles_read;
        selected_cells.extend(
            scan.cells
                .iter()
                .map(|row| cell_key(map_id, row.cell_x, row.cell_y)),
        );
        for placement in scan.placements {
            let key = placement_key(&placement);
            if placement_keys.insert(key) {
                placements.push(placement);
            }
        }
        selections.push(format!(
            "{}:{}..{}:{}..{}",
            slice.name, range.0, range.1, range.2, range.3
        ));
        ranges.push(range);
    }
    println!(
        "vmap: {tiles_read} tile(s), {} selected cells, {} unique placements ({} WMO)",
        selected_cells.len(),
        placements.len(),
        placements
            .iter()
            .filter(|placement| placement.is_wmo)
            .count()
    );
    let conv = crate::nav::calibrate_from_placements(chain, &placements)?;
    if restrict_to_scope {
        placements.retain(|placement| {
            ranges
                .iter()
                .any(|range| crate::nav::placement_overlaps_cells(placement, *range))
        });
    }
    let spool = VmapSpool::new(map_id)?;
    placements.sort_by(|a, b| {
        a.name.cmp(&b.name).then_with(|| {
            a.position
                .iter()
                .map(|v| v.to_bits())
                .cmp(b.position.iter().map(|v| v.to_bits()))
        })
    });
    let mut world_tris = 0usize;
    let mut wmo_tris = 0usize;
    let areas = wmo_areas(chain)?;
    for placement in &placements {
        let mesh = crate::nav::load_mesh(chain, placement)?;
        let mut spool_error = None;
        for_each_placement_tri(&areas, placement, &mesh, conv, |tri| {
            if spool_error.is_some() {
                return;
            }
            world_tris += 1;
            wmo_tris += usize::from(matches!(tri.class, TriClass::Wmo { .. }));
            for (cx, cy) in tri_cells(&tri) {
                let key = cell_key(map_id, cx, cy);
                if !restrict_to_scope || selected_cells.contains(&key) {
                    if let Err(err) = spool.append(key, tri) {
                        spool_error = Some(err);
                        return;
                    }
                }
            }
        });
        if let Some(err) = spool_error {
            return Err(err).with_context(|| format!("spooling placement {}", placement.name));
        }
    }
    println!(
        "vmap: map {map_id} transformed {} placements",
        placements.len()
    );

    finish_plan(
        map_id,
        source_identity,
        if restrict_to_scope {
            format!("map={map_id};slices={}", selections.join(","))
        } else {
            let (x0, x1, y0, y1) = ranges[0];
            format!("map={map_id};cell_x={x0}..{x1};cell_y={y0}..{y1}")
        },
        spool,
        world_tris,
        wmo_tris,
        VmapOwnership::Spatial,
    )
}

fn finish_plan(
    map_id: u32,
    source_identity: &str,
    selection_identity: String,
    spool: VmapSpool,
    world_tris: usize,
    wmo_tris: usize,
    ownership: VmapOwnership,
) -> Result<VmapPlan> {
    let keys = spool.keys()?;
    let mut total_bytes = 0usize;
    let mut shard_rows = 0usize;
    let mut digest = blake3::Hasher::new();
    digest.update(b"lyracore-vmap-manifest-v1");
    for &key in &keys {
        let mut ordinal = 0u32;
        spool.for_each_shard(key, |blob| {
            total_bytes += blob.len();
            shard_rows += 1;
            digest.update(&key.to_le_bytes());
            digest.update(&ordinal.to_le_bytes());
            digest.update(&(blob.len() as u32).to_le_bytes());
            digest.update(&blob);
            ordinal += 1;
            Ok(())
        })?;
    }
    let manifest = digest.finalize().to_hex().to_string();
    let generation_id = u64::from_le_bytes(
        blake3::hash(manifest.as_bytes()).as_bytes()[..8]
            .try_into()
            .unwrap(),
    );
    Ok(VmapPlan {
        map_id,
        ownership,
        source_identity: source_identity.to_owned(),
        selection_identity,
        spool,
        keys,
        total_bytes,
        shard_rows,
        manifest,
        generation_id,
        world_tris,
        wmo_tris,
        skips: Default::default(),
        route_evidence: None,
    })
}

// MODF rotation fields are pitch, yaw, roll.
const INSTANCE_CONVENTION: crate::nav::Convention = crate::nav::Convention {
    shuffle: false,
    sign: 1.0,
    offset_deg: 180.0,
};

fn global_building(names: &[&[u8]], record: &[u8]) -> Result<Placement> {
    anyhow::ensure!(record.len() == 64, "truncated WDT MODF placement");
    let word = |i: usize| u16::from_le_bytes([record[i], record[i + 1]]);
    let dword = |i: usize| u32::from_le_bytes(record[i..i + 4].try_into().unwrap());
    let vector = |i: usize| [i, i + 4, i + 8].map(|offset| f32::from_bits(dword(offset)));
    let name = names
        .get(dword(0) as usize)
        .context("invalid WDT MWMO index")?;
    anyhow::ensure!(!name.is_empty(), "empty WDT building name");
    Ok(Placement {
        name: std::str::from_utf8(name)?.to_owned(),
        is_wmo: true,
        unique_id: dword(4),
        position: vector(8),
        rotation: vector(20),
        scale: 1.0,
        bounds_min: Some(vector(32)),
        bounds_max: Some(vector(44)),
        wmo: Some(crate::nav::WmoPlacement {
            flags: word(56),
            doodad_set: word(58),
            name_set: word(60),
        }),
    })
}

#[derive(Default)]
struct InstancePlacements {
    models: Vec<Placement>,
    seen: HashMap<(bool, u32), usize>,
    destroyable: usize,
}

impl InstancePlacements {
    fn add(&mut self, mut p: Placement, path: &str) -> Result<()> {
        if p.wmo.is_some_and(|w| w.flags & 1 != 0) {
            self.destroyable += 1;
            return Ok(());
        }
        if p.is_wmo && p.position[0] == 0.0 && p.position[2] == 0.0 {
            // A zero horizontal MODF origin means the centre of the map.
            p.position[0] = lyracore_shared::spatial::MAP_COORD_MAX;
            p.position[2] = p.position[0];
        }
        anyhow::ensure!(
            p.position.iter().chain(&p.rotation).all(|v| v.is_finite())
                && p.scale > 0.0
                && p.scale.is_finite(),
            "invalid transform for {} in {path}",
            p.name
        );
        crate::nav::retain_placement(&mut self.models, &mut self.seen, p, path)
    }

    fn read(chain: &mut PatchChain, name: &str, bytes: &[u8]) -> Result<Self> {
        let wdt = crate::terrain::parse_wdt(bytes)?;
        anyhow::ensure!(
            wdt.tiles.is_some() || !wdt.buildings.is_empty(),
            "WDT has neither MAIN nor global buildings"
        );
        let mut placements = Self::default();
        for record in wdt.buildings {
            placements.add(global_building(&wdt.names, record)?, name)?;
        }
        let globals = placements.models.len();
        let mut tiles = 0;
        for (index, present) in wdt.tiles.into_iter().flatten().enumerate() {
            if !present {
                continue;
            }
            let path = format!(
                "World\\Maps\\{name}\\{name}_{}_{}.adt",
                index % 64,
                index / 64
            );
            let bytes = chain
                .read_file(&path)
                .with_context(|| format!("reading {path}"))?;
            let wow_adt::ParsedAdt::Root(root) = wow_adt::parse_adt(&mut Cursor::new(bytes))
                .with_context(|| format!("parsing {path}"))?
            else {
                bail!("expected a root ADT in {path}");
            };
            tiles += 1;
            for p in crate::nav::adt_placements(&root) {
                placements.add(
                    p.with_context(|| format!("reading placement in {path}"))?,
                    &path,
                )?;
            }
        }
        println!(
            "vmap: {name} global_buildings={globals} tiles={tiles} placements={}",
            placements.models.len()
        );
        Ok(placements)
    }
}

fn whole_instance_plan(
    map_id: u32,
    source: &str,
    areas: &WmoAreas,
    placements: InstancePlacements,
    mut load: impl FnMut(&Placement, &mut crate::nav::InstanceSkips) -> Result<Mesh>,
) -> Result<VmapPlan> {
    let spool = VmapSpool::new(map_id)?;
    let mut skipped = crate::nav::InstanceSkips::default();
    let mut outside = 0;
    let (mut total, mut buildings, mut solid) = (0, 0, 0);
    for p in &placements.models {
        let mesh =
            load(p, &mut skipped).with_context(|| format!("map {map_id} loading {}", p.name))?;
        if mesh.len() == 0 {
            skipped.empty_meshes += 1;
            continue;
        }
        let mut result = Ok(());
        for_each_placement_tri(areas, p, &mesh, INSTANCE_CONVENTION, |tri| {
            if result.is_err() {
                return;
            }
            let mut cells = tri_cells(&tri).peekable();
            if !tri.verts.iter().flatten().all(|v| v.is_finite()) {
                result = Err(anyhow::anyhow!("non-finite triangle"));
                return;
            }
            if cells.peek().is_none() {
                outside += 1;
                return;
            }
            result = cells.try_for_each(|(x, y)| spool.append(cell_key(map_id, x, y), tri));
            total += 1;
            buildings += usize::from(p.is_wmo);
            solid += usize::from(!matches!(tri.class, TriClass::Liquid { .. }));
        });
        result.with_context(|| format!("map {map_id} spooling {}", p.name))?;
    }
    println!("vmap: map {map_id} skipped destroyable={} embedded_doodads={} invalid_sets={} excluded_groups={} empty_meshes={} outside_grid={outside}",
        placements.destroyable, skipped.embedded_doodads, skipped.invalid_sets, skipped.excluded_groups, skipped.empty_meshes);
    anyhow::ensure!(
        solid >= lyracore_shared::vmap::MIN_INSTANCE_TRIANGLES || (total == 0 && outside == 0),
        "map {map_id} has insufficient static geometry ({solid} solid triangles)"
    );
    let mut plan = finish_plan(
        map_id,
        source,
        lyracore_shared::vmap::whole_instance_selection(map_id),
        spool,
        total,
        buildings,
        VmapOwnership::WholeInstance,
    )?;
    plan.skips = skipped;
    if let Some(route) = crate::world_import_scope::InstanceVmapSlice::route_for_map(map_id)? {
        plan.route_evidence = Some(packed_route_evidence(&plan, &route)?);
    }
    Ok(plan)
}

fn whole_instance_maps(
    scope: &crate::world_import_scope::WorldImportScope,
    shard: &Shard,
) -> Result<BTreeSet<u32>> {
    let mut maps = scope
        .whole_maps
        .iter()
        .map(|&id| u32::try_from(id))
        .collect::<Result<BTreeSet<_>, _>>()?;
    if scope.name() == "full-world" {
        // The geometry pass has no SQL dump. Include additional maps from the imported populations.
        for table in ["game_creature_spawn_map", "game_gameobject"] {
            let output = shard.query_json(
                "vmap",
                &format!("SELECT map_id FROM {table} WHERE map_id > 1"),
            )?;
            let value = serde_json::from_str(&output)?;
            for row in sql_column_rows(&value, &["map_id"]) {
                maps.insert(u32::try_from(
                    row[0].as_u64().context("invalid spawn map")?,
                )?);
            }
        }
    }
    Ok(maps)
}

fn whole_instance_plans(
    chain: &mut PatchChain,
    data_dir: &Path,
    maps: BTreeSet<u32>,
    source: &str,
) -> Result<Vec<VmapPlan>> {
    let mut dbc = crate::dbc::open_chain(data_dir)?;
    let catalogue = crate::dbc::read_table::<wow_dbc::vanilla_tables::map::Map>(&mut dbc)?;
    let names = crate::map_catalogue::archive_names(&catalogue)?;
    let areas = wmo_areas(chain)?;
    let mut plans = Vec::new();
    for map_id in maps {
        let start = std::time::Instant::now();
        let name = names
            .get(&map_id)
            .with_context(|| format!("Map.dbc has no map {map_id}"))?;
        let path = format!("World\\Maps\\{name}\\{name}.wdt");
        let bytes = chain
            .read_file(&path)
            .with_context(|| format!("map {map_id} reading {path}"))?;
        let placements = InstancePlacements::read(chain, name, &bytes)
            .with_context(|| format!("map {map_id} parsing {path}"))?;
        let plan = whole_instance_plan(map_id, source, &areas, placements, |p, skips| {
            crate::nav::load_instance_mesh(chain, p, skips)
        })?;
        println!(
            "vmap: map {map_id} {name} triangles={} packed_rows={} cells={} bytes={} seconds={:.3}",
            plan.world_tris,
            plan.shard_rows,
            plan.keys.len(),
            plan.total_bytes,
            start.elapsed().as_secs_f64()
        );
        if plan.world_tris == 0 {
            println!("vmap: map {map_id} {name} has no static geometry: no collidable static models in WDT or ADTs");
        }
        plans.push(plan);
    }
    Ok(plans)
}

fn build_instance_plan(
    chain: &mut PatchChain,
    data_dir: &Path,
    slice: &crate::world_import_scope::InstanceVmapSlice,
    source_identity: &str,
) -> Result<VmapPlan> {
    let (x0, x1, y0, y1) = slice.cell_range()?;
    let selected_cells = (x0..=x1)
        .flat_map(|cell_x| (y0..=y1).map(move |cell_y| cell_key(slice.map_id, cell_x, cell_y)))
        .collect::<BTreeSet<_>>();
    let source = instance_map_source(data_dir, chain, slice.map_id)?;
    print_instance_map_evidence(&source);
    let scan = crate::nav::scan_tiles(
        chain,
        &source.map_name,
        slice.map_id,
        (i32::from(x0), i32::from(x1), i32::from(y0), i32::from(y1)),
    )?;
    print_instance_adt_evidence(&scan.sources);
    let expected_tiles = usize::from(x1 / 16 - x0 / 16 + 1)
        .checked_mul(usize::from(y1 / 16 - y0 / 16 + 1))
        .context("instance tile count overflows")?;
    if scan.sources.len() != expected_tiles {
        bail!(
            "instance route {} needs {expected_tiles} ADT tiles but found {}",
            slice.name,
            scan.sources.len()
        );
    }
    if scan.placements.is_empty() {
        bail!("instance route {} has no ADT model placements", slice.name);
    }
    let calibration = crate::nav::calibrate_from_placements_with_evidence(chain, &scan.placements)?;
    let mut inspections = Vec::new();
    let mut placement_findings = Vec::new();
    for placement in scan.placements.iter().filter(|placement| placement.is_wmo) {
        let inspection = crate::instance_vmap::inspect_relevant_doodads(
            chain,
            slice.map_id,
            &selected_cells,
            placement,
            calibration.convention,
        )?;
        if inspection.touches_selection && inspection.placement_flags & 1 != 0 {
            placement_findings.push(format!(
                "Map {} route-relevant WMO {} placement {} is destroyable and cannot be staged as static geometry",
                slice.map_id,
                placement.name,
                inspection.unique_id
            ));
        }
        if !inspection.relevant_refs.is_empty() {
            placement_findings.push(format!(
                "Map {} selected WMO groups in {} placement {} reference active doodad definitions that the bounded instance extractor cannot yet transform: {}",
                slice.map_id,
                placement.name,
                inspection.unique_id,
                inspection
.relevant_refs
.iter()
.map(u32::to_string)
.collect::<Vec<_>>()
.join(", ")
            ));
        }
        inspections.push((placement, inspection));
    }
    print_instance_placement_evidence(&inspections, &calibration);
    if !placement_findings.is_empty() {
        bail!("{}", placement_findings.join(" | "));
    }
    let spool = VmapSpool::new(slice.map_id)?;
    let mut spool_error = None;
    let mut selected_tri_refs = 0usize;
    let mut world_tris = 0usize;
    let mut wmo_tris = 0usize;
    let areas = wmo_areas(chain)?;
    for placement in &scan.placements {
        let mesh = crate::nav::load_mesh(chain, placement)?;
        for_each_placement_tri(&areas, placement, &mesh, calibration.convention, |tri| {
            if spool_error.is_some() {
                return;
            }
            world_tris += 1;
            wmo_tris += usize::from(matches!(tri.class, TriClass::Wmo { .. }));
            for (cell_x, cell_y) in tri_cells(&tri) {
                let key = cell_key(slice.map_id, cell_x, cell_y);
                if selected_cells.contains(&key) {
                    selected_tri_refs += 1;
                    if selected_tri_refs > MAX_INSTANCE_SELECTED_TRI_REFS {
                        spool_error = Some(anyhow::anyhow!(
                            "bounded instance slice exceeds the {MAX_INSTANCE_SELECTED_TRI_REFS}-triangle-reference output limit"
                        ));
                        return;
                    }
                    if let Err(error) = spool.append(key, tri) {
                        spool_error = Some(error);
                        return;
                    }
                }
            }
        });
    }
    if let Some(error) = spool_error {
        return Err(error).context("spooling bounded instance geometry");
    }
    let mut plan = finish_plan(
        slice.map_id,
        source_identity,
        slice.selection_identity()?,
        spool,
        world_tris,
        wmo_tris,
        VmapOwnership::InstancePool,
    )?;
    plan.route_evidence = Some(packed_route_evidence(&plan, slice)?);
    Ok(plan)
}

fn packed_route_evidence(
    plan: &VmapPlan,
    slice: &crate::world_import_scope::InstanceVmapSlice,
) -> Result<InstanceRouteEvidence> {
    let (x0, x1, y0, y1) = slice.cell_range()?;
    let mut selected = Vec::new();
    let mut route_tris = HashMap::<(u16, u16), Vec<VmapTri>>::new();
    let mut count = 0;
    for x in x0..=x1 {
        for y in y0..=y1 {
            let key = cell_key(plan.map_id, x, y);
            selected.push(key);
            if plan.keys.binary_search(&key).is_err() {
                continue;
            }
            plan.spool.for_each_shard(key, |blob| {
                let tris = lyracore_shared::vmap::decode(&blob).map_err(|error| {
                    anyhow::anyhow!("invalid packed route cell {key}: {error:?}")
                })?;
                count += tris.len();
                route_tris.entry((x, y)).or_default().extend(tris);
                Ok(())
            })?;
        }
    }
    Ok(instance_route_evidence(slice, selected, count, &route_tris))
}

fn instance_route_evidence(
    slice: &crate::world_import_scope::InstanceVmapSlice,
    selected_keys: Vec<u64>,
    selected_tri_refs: usize,
    tris: &HashMap<(u16, u16), Vec<VmapTri>>,
) -> InstanceRouteEvidence {
    let (dx, dy) = (
        slice.exit[0] - slice.entry[0],
        slice.exit[1] - slice.entry[1],
    );
    let horizontal_distance = (dx * dx + dy * dy).sqrt();
    let steps = (horizontal_distance / INSTANCE_ROUTE_SAMPLE_YD)
        .ceil()
        .max(1.0) as usize;
    let mut samples = Vec::with_capacity(steps + 1);
    let mut sample_findings = Vec::with_capacity(steps + 1);
    let mut prior: Option<([f32; 3], f32)> = None;
    for index in 0..=steps {
        let t = index as f32 / steps as f32;
        let position = [
            slice.entry[0] + dx * t,
            slice.entry[1] + dy * t,
            slice.entry[2] + (slice.exit[2] - slice.entry[2]) * t,
        ];
        let (sample, sample_violations) = instance_route_sample(index, position, prior, tris);
        if let Some(floor) = sample.support_floor {
            prior = Some((position, floor));
        }
        samples.push(sample);
        sample_findings.push(sample_violations);
    }
    let mut supported_exit_sample = None;
    for (index, (sample, findings)) in samples.iter().zip(&sample_findings).enumerate() {
        if !findings.is_empty() {
            break;
        }
        if let Some(position) = sample.supported_position() {
            if point_in_sphere(position, slice.exit, slice.exit_radius)
                && (position[2] - sample.position[2]).abs() <= lyracore_shared::nav::WALK_STEP_UP
            {
                supported_exit_sample = Some(index);
            }
        }
    }
    let required_end = supported_exit_sample.unwrap_or(samples.len() - 1);
    let mut violations = Vec::new();
    let mut diagnostics = Vec::new();
    for (index, findings) in sample_findings.into_iter().enumerate() {
        if index <= required_end {
            violations.extend(findings);
        } else {
            diagnostics.extend(findings);
        }
    }
    if samples
        .first()
        .and_then(|sample| sample.support_floor)
        .is_none_or(|floor| (floor - slice.entry[2]).abs() > lyracore_shared::nav::WALK_STEP_UP)
    {
        violations.push(format!(
            "entry floor does not match authored height {:.4} within {:.4} yards",
            slice.entry[2],
            lyracore_shared::nav::WALK_STEP_UP
        ));
    }
    if supported_exit_sample.is_none() {
        violations.push(format!(
            "no continuously supported route sample reaches the exit trigger radius {:.4} yards",
            slice.exit_radius
        ));
    }
    if required_end + 1 < samples.len()
        && samples
            .last()
            .and_then(|sample| sample.support_floor)
            .is_none_or(|floor| (floor - slice.exit[2]).abs() > lyracore_shared::nav::WALK_STEP_UP)
    {
        diagnostics.push(format!(
            "exit center floor does not match authored height {:.4} within {:.4} yards",
            slice.exit[2],
            lyracore_shared::nav::WALK_STEP_UP
        ));
    }
    let direct_end = samples
        .get(required_end)
        .and_then(InstanceRouteSample::supported_position)
        .unwrap_or(slice.exit);
    let direct_step_hit = instance_collision_hit(
        tris,
        [
            slice.entry[0],
            slice.entry[1],
            slice.entry[2] + lyracore_shared::nav::WALK_STEP_UP,
        ],
        [
            direct_end[0],
            direct_end[1],
            direct_end[2] + lyracore_shared::nav::WALK_STEP_UP,
        ],
    );
    if direct_step_hit.is_some() {
        violations.push("direct route is obstructed".to_owned());
    }
    InstanceRouteEvidence {
        name: slice.name.clone(),
        selected_keys,
        selected_tri_refs,
        samples,
        supported_exit_sample,
        direct_step_hit,
        violations,
        diagnostics,
    }
}

fn point_in_sphere(point: [f32; 3], center: [f32; 3], radius: f32) -> bool {
    let [dx, dy, dz] = [
        point[0] - center[0],
        point[1] - center[1],
        point[2] - center[2],
    ];
    dx * dx + dy * dy + dz * dz <= radius * radius
}

const ROUTE_FLOOR_EPSILON_YD: f32 = 0.01;
const INSTANCE_ROUTE_SAMPLE_YD: f32 = 0.5;

fn instance_route_sample(
    index: usize,
    position: [f32; 3],
    prior: Option<([f32; 3], f32)>,
    tris: &HashMap<(u16, u16), Vec<VmapTri>>,
) -> (InstanceRouteSample, Vec<String>) {
    let probe_z = prior.map_or(position[2], |(_, floor)| floor);
    let top = [position[0], position[1], probe_z + 2.0];
    let bottom = [position[0], position[1], probe_z - 200.0];
    let model_floor = instance_collision_hit(tris, top, bottom).map(|hit| hit[2]);
    let support_floor = walkable_floor(tris, top, bottom);
    let mut violations = Vec::new();
    if model_floor.is_none() || support_floor.is_none() {
        violations.push(format!("sample {index} has no retained walkable floor"));
    }
    if let (Some(model), Some(support)) = (model_floor, support_floor) {
        if (model - support).abs() > ROUTE_FLOOR_EPSILON_YD {
            violations.push(format!(
                "sample {index} model floor {model:.4} is not walkable support {support:.4}"
            ));
        }
    }
    let floor_delta =
        prior.and_then(|(_, prior_floor)| support_floor.map(|floor| floor - prior_floor));
    if let Some(delta) =
        floor_delta.filter(|delta| delta.abs() > lyracore_shared::nav::WALK_STEP_UP)
    {
        violations.push(format!(
            "sample {index} floor change {:.4} exceeds step height {:.4}",
            delta,
            lyracore_shared::nav::WALK_STEP_UP
        ));
    }
    let headroom_hit = support_floor.and_then(|floor| {
        instance_collision_hit(
            tris,
            [position[0], position[1], floor + ROUTE_FLOOR_EPSILON_YD],
            [
                position[0],
                position[1],
                floor + lyracore_shared::nav::WALK_HEIGHT,
            ],
        )
    });
    if headroom_hit.is_some() {
        violations.push(format!("sample {index} has insufficient headroom"));
    }
    let step_hit = prior.and_then(|(previous, previous_floor)| {
        instance_collision_hit(
            tris,
            [
                previous[0],
                previous[1],
                previous_floor + lyracore_shared::nav::WALK_STEP_UP,
            ],
            [
                position[0],
                position[1],
                previous_floor + lyracore_shared::nav::WALK_STEP_UP,
            ],
        )
    });
    if step_hit.is_some() {
        violations.push(format!("sample {index} movement step is obstructed"));
    }
    (
        InstanceRouteSample {
            index,
            position,
            model_floor,
            support_floor,
            floor_delta,
            headroom_hit,
            step_hit,
        },
        violations,
    )
}

fn instance_collision_hit(
    tris: &HashMap<(u16, u16), Vec<VmapTri>>,
    from: [f32; 3],
    to: [f32; 3],
) -> Option<[f32; 3]> {
    lyracore_shared::vmap::cast_ray(
        &mut |cx, cy| {
            tris.get(&(cx, cy))
                .map(|rows| lyracore_shared::vmap::Mesh::of((cx, cy), rows))
        },
        from,
        to,
        lyracore_shared::vmap::RayFlavor::Collision,
    )
}

fn walkable_floor(
    tris: &HashMap<(u16, u16), Vec<VmapTri>>,
    top: [f32; 3],
    bottom: [f32; 3],
) -> Option<f32> {
    lyracore_shared::vmap::cast_floor(
        &mut |cx, cy| {
            tris.get(&(cx, cy)).map(|rows| {
                let model = |tri: &VmapTri| matches!(tri.class, TriClass::Wmo { .. });
                let rows: Vec<_> = rows.iter().copied().filter(model).collect();
                lyracore_shared::vmap::Mesh::of((cx, cy), &rows)
            })
        },
        top,
        bottom,
    )
    .map(|point| point[2])
}

fn format_point(value: Option<f32>) -> String {
    value
        .map(|value| format!("{value:.4}"))
        .unwrap_or_else(|| "none".to_owned())
}

fn format_position(value: Option<[f32; 3]>) -> String {
    value
        .map(|point| format!("{:.4},{:.4},{:.4}", point[0], point[1], point[2]))
        .unwrap_or_else(|| "none".to_owned())
}

fn format_hit(value: Option<[f32; 3]>) -> String {
    value
        .map(|point| format!("{:.4},{:.4},{:.4}", point[0], point[1], point[2]))
        .unwrap_or_else(|| "clear".to_owned())
}

fn instance_map_source(
    data_dir: &Path,
    chain: &mut PatchChain,
    map_id: u32,
) -> Result<InstanceMapSource> {
    type ClientMap = wow_dbc::vanilla_tables::map::Map;
    let map_dbc_path = format!("DBFilesClient\\{}", ClientMap::FILENAME);
    let mut dbc_chain = crate::dbc::open_chain(data_dir)?;
    let map_dbc = dbc_chain
        .read_file(&map_dbc_path)
        .with_context(|| format!("reading {map_dbc_path}"))?;
    let maps = ClientMap::read(&mut Cursor::new(&map_dbc))
        .context("parsing Map.dbc for Instance Vmap Slice")?;
    let names = crate::map_catalogue::archive_names(&maps)?;
    let map_name = names
        .get(&map_id)
        .with_context(|| format!("Map.dbc has no map {map_id}"))?
        .to_string();
    let wdt_path = format!("World\\Maps\\{map_name}\\{map_name}.wdt");
    let wdt = chain
        .read_file(&wdt_path)
        .with_context(|| format!("reading instance WDT {wdt_path}"))?;
    Ok(InstanceMapSource {
        map_id,
        map_name,
        map_dbc_path,
        map_dbc_bytes: map_dbc.len(),
        map_dbc_blake3: blake3::hash(&map_dbc).to_hex().to_string(),
        wdt_path,
        wdt_bytes: wdt.len(),
        wdt_blake3: blake3::hash(&wdt).to_hex().to_string(),
    })
}

fn print_instance_map_evidence(source: &InstanceMapSource) {
    println!(
        "vmap: instance map={} map_name={} map_dbc={} bytes={} blake3={} wdt={} bytes={} blake3={}",
        source.map_id,
        source.map_name,
        source.map_dbc_path,
        source.map_dbc_bytes,
        source.map_dbc_blake3,
        source.wdt_path,
        source.wdt_bytes,
        source.wdt_blake3,
    );
}

fn print_instance_adt_evidence(adts: &[crate::nav::TileSource]) {
    println!("vmap: instance ADT count={}", adts.len());
    for adt in adts {
        println!(
            "vmap: instance ADT={} bytes={} blake3={}",
            adt.path, adt.bytes, adt.blake3
        );
    }
}

fn print_instance_placement_evidence(
    placements: &[(&Placement, crate::instance_vmap::PlacementInspection)],
    calibration: &crate::nav::Calibration,
) {
    println!(
        "vmap: instance convention={:?} calibration_q25_yards={:.4}",
        calibration.convention, calibration.q25_error_yards,
    );
    for (placement, inspection) in placements {
        println!(
            "vmap: instance placement wmo={} unique_id={} position={:?} rotation={:?} bounds_min={:?} bounds_max={:?} flags={} doodad_set={} name_set={}",
            placement.name,
            inspection.unique_id,
            placement.position,
            placement.rotation,
            placement.bounds_min,
            placement.bounds_max,
            inspection.placement_flags,
            inspection.doodad_set,
            inspection.name_set,
        );
        println!(
            "vmap: instance WMO root={} bytes={} blake3={} selected_doodads={}..{} relevant_refs={:?}",
            inspection.root.path,
            inspection.root.bytes,
            inspection.root.blake3,
            inspection.selected_start,
            inspection.selected_end,
            inspection.relevant_refs,
        );
        for group in &inspection.groups {
            println!(
                "vmap: instance WMO group={} bytes={} blake3={} touches_selection={} active_doodad_refs={:?}",
                group.source.path,
                group.source.bytes,
                group.source.blake3,
                group.touches_selection,
                group.active_doodad_refs,
            );
        }
    }
}

fn placement_key(placement: &Placement) -> String {
    format!(
        "{}:{}:{:?}:{:?}:{}",
        placement.is_wmo,
        placement.name,
        placement.position.map(f32::to_bits),
        placement.rotation.map(f32::to_bits),
        placement.scale.to_bits()
    )
}

fn apply_plan(shard: &Shard, plan: &VmapPlan) -> Result<()> {
    let generation_id = plan.generation_id.to_string();
    let output = shard.query_json(
        "vmap",
        &format!(
            "SELECT state, map_id, expected_chunks, accepted_chunks, expected_bytes, manifest_digest, selection_identity FROM game_vmap_generation WHERE id = {generation_id}"
        ),
    )?;
    let existing = serde_json::from_str(&output).context("parse existing vmap generation")?;
    match matching_generation_state(&existing, plan)? {
        Some(ACTIVE) => {
            println!("vmap: generation {generation_id} is already active and matches the plan");
            return Ok(());
        }
        Some(VERIFIED) => {
            shard.call_reducer_args("activate_vmap_generation", &[json!(plan.generation_id)])?;
            return Ok(());
        }
        Some(STAGING) | None => {}
        Some(state) => bail!("vmap generation {generation_id} cannot resume from state {state}"),
    }
    let map_id = plan.map_id.to_string();
    shard.call_reducer_args(
        "stage_vmap_generation",
        &[
            json!(plan.generation_id),
            json!(plan.map_id),
            json!(plan.shard_rows),
            json!(plan.total_bytes),
            json!(plan.manifest),
            json!(plan.source_identity),
            json!(plan.selection_identity),
        ],
    )?;
    let accepted = accepted_chunk_ids(shard, plan.generation_id)?;
    let mut batches = 0usize;
    let mut skipped = 0usize;
    let mut current = String::new();
    for &key in &plan.keys {
        let mut ordinal = 0u32;
        plan.spool.for_each_shard(key, |blob| {
            if accepted.contains(&(key, ordinal)) {
                skipped += 1;
                ordinal += 1;
                return Ok(());
            }
            let cell_x = ((key >> 16) & 0xFFFF) as u16;
            let cell_y = (key & 0xFFFF) as u16;
            let hex = crate::load::hex_text(&blob);
            let row = format!("{ordinal},{map_id},{cell_x},{cell_y},{hex}");
            if let Some(full) = push_chunk_row(&mut current, &row) {
                append_chunks(shard, plan.generation_id, &full)?;
                batches += 1;
            }
            ordinal += 1;
            Ok(())
        })?;
    }
    if !current.is_empty() {
        append_chunks(shard, plan.generation_id, &current)?;
        batches += 1;
    }
    shard.call_reducer_args("verify_vmap_generation", &[json!(plan.generation_id)])?;
    shard.call_reducer_args("activate_vmap_generation", &[json!(plan.generation_id)])?;
    println!("vmap: activated generation {generation_id} after {batches} batch(es), skipping {skipped} already-accepted shard row(s)");
    Ok(())
}

fn append_chunks(shard: &Shard, generation_id: u64, packed: &str) -> Result<()> {
    shard
        .call_reducer_args(
            "append_vmap_generation_chunks",
            &[json!(generation_id), json!(packed)],
        )
        .map_err(|error| {
            if format!("{error:#}").contains("VersionMismatch") {
                error.context("the Shard's Module cannot read this importer's chunk format: publish the Module from this importer's checkout, then run the import again")
            } else {
                error
            }
        })
}

/// Adds `row` to the `open` batch, first taking out and returning a batch without room for it.
fn push_chunk_row(open: &mut String, row: &str) -> Option<String> {
    let full = (!open.is_empty() && open.len() + 1 + row.len() > APPEND_BATCH_BYTES)
        .then(|| std::mem::take(open));
    if !open.is_empty() {
        open.push(';');
    }
    open.push_str(row);
    full
}

fn generations_in_state(shard: &Shard, map_id: u32, state: u64) -> Result<Vec<(u64, u64)>> {
    let output = shard.query_json(
        "vmap",
        &format!(
            "SELECT id, expected_bytes FROM game_vmap_generation WHERE map_id = {map_id} AND state = {state}"
        ),
    )?;
    let value: serde_json::Value =
        serde_json::from_str(&output).context("parse JSON SQL vmap generations")?;
    sql_column_rows(&value, &["id", "expected_bytes"])
        .iter()
        .map(|row| {
            Ok((
                row[0].as_u64().context("vmap generation id")?,
                row[1].as_u64().context("vmap generation expected_bytes")?,
            ))
        })
        .collect()
}

const COMMAND_FORMS: &str =
    "(the full command for a Release is in docs/operations/vmap-rollout.md#printed-commands)";

// Nothing here can tell an abandoned import from one that still runs, so this only names it.
fn unfinished_generations(shard: &Shard, plan: &VmapPlan) -> Result<Vec<String>> {
    let map_id = plan.map_id;
    let mut notices = Vec::new();
    for state in [STAGING, VERIFIED] {
        for (id, expected_bytes) in generations_in_state(shard, map_id, state)? {
            if id != plan.generation_id {
                notices.push(format!(
                    "map {map_id}: unfinished generation {id} ({expected_bytes} chunk bytes when complete) is not this run's, and collision cannot be turned on while it exists; once no other import of map {map_id} runs, discard it with: spacetime call --server {} {} -- discard_vmap_generation {id} {COMMAND_FORMS}",
                    shard.server, shard.db
                ));
            }
        }
    }
    Ok(notices)
}

/// Whether the plan's generation has no Navigation Coverage and takes the place of one that has.
fn replaces_coverage(shard: &Shard, plan: &VmapPlan) -> Result<bool> {
    if coverage_manifest_complete(shard, plan.generation_id)?.is_some() {
        return Ok(false);
    }
    // A run that stopped after activation leaves the replaced generation discarded.
    for state in [ACTIVE, DISCARDED] {
        for (id, _) in generations_in_state(shard, plan.map_id, state)? {
            if coverage_manifest_complete(shard, id)?.is_some() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn coverage_notice(shard: &Shard, plan: &VmapPlan) -> String {
    format!(
        "map {}: the replaced generation takes its Navigation Coverage with it; after the import, derive it again with: lyracore-importer --vmap-prepare-coverage {} --apply --server {} --db {} {COMMAND_FORMS}",
        plan.map_id, plan.generation_id, shard.server, shard.db
    )
}

fn print_generations_to_delete(shard: &Shard, plan: &VmapPlan) -> Result<()> {
    let map_id = plan.map_id;
    for (generation_id, expected_bytes) in generations_in_state(shard, map_id, DISCARDED)? {
        println!("-- DRY RUN: would delete discarded vmap generation {generation_id} of map {map_id} ({expected_bytes} chunk bytes)");
    }
    for (generation_id, expected_bytes) in generations_in_state(shard, map_id, ACTIVE)? {
        if plan.ownership == VmapOwnership::WholeInstance && plan.world_tris == 0 {
            println!("-- DRY RUN: would retire vmap generation {generation_id} of map {map_id} ({expected_bytes} chunk bytes) because the map has no static geometry");
        } else if generation_id != plan.generation_id {
            println!(
                "-- DRY RUN: would delete active vmap generation {generation_id} of map {map_id} ({expected_bytes} chunk bytes) after generation {} is activated",
                plan.generation_id
            );
        }
    }
    Ok(())
}

// None once the generation row is gone; otherwise its rows left in the four row tables.
fn generation_rows_left(shard: &Shard, generation_id: u64) -> Result<Option<u64>> {
    let count = |query: String| -> Result<u64> {
        let output = shard.query_json("vmap", &query)?;
        let value: serde_json::Value =
            serde_json::from_str(&output).context("parse JSON SQL vmap row count")?;
        sql_column_rows(&value, &["n"])
            .first()
            .and_then(|row| row[0].as_u64())
            .with_context(|| format!("no row count from {query}"))
    };
    if count(format!(
        "SELECT COUNT(*) AS n FROM game_vmap_generation WHERE id = {generation_id}"
    ))? == 0
    {
        return Ok(None);
    }
    let mut rows = 0;
    for table in [
        "game_vmap_generation_receipt",
        "game_vmap_generation_chunk",
        "game_vmap_indoor_cell",
        "game_vmap_liquid_cell",
        "game_vmap_nav_coverage",
    ] {
        rows += count(format!(
            "SELECT COUNT(*) AS n FROM {table} WHERE generation_id = {generation_id}"
        ))?;
    }
    Ok(Some(rows))
}

// Each call deletes at least one row, or the generation row once no other row is left.
fn drain_generation(
    generation_id: u64,
    mut rows_left: impl FnMut() -> Result<Option<u64>>,
    mut remove_batch: impl FnMut() -> Result<()>,
) -> Result<usize> {
    let mut left = rows_left()?;
    let mut calls = 0;
    while let Some(before) = left {
        remove_batch()?;
        calls += 1;
        left = rows_left()?;
        match left {
            Some(after) if after >= before => bail!(
                "vmap generation {generation_id} still holds {after} row(s) after a removal call; publish the Module from this checkout first, or wait for the other import of this map to finish"
            ),
            Some(after) => println!(
                "vmap: generation {generation_id}: {after} row(s) left after {calls} call(s)"
            ),
            None => {}
        }
    }
    Ok(calls)
}

fn remove_discarded_generations(shard: &Shard, map_id: u32) -> Result<()> {
    for (generation_id, expected_bytes) in generations_in_state(shard, map_id, DISCARDED)? {
        println!("vmap: deleting discarded generation {generation_id} of map {map_id} ({expected_bytes} chunk bytes)");
        let calls = drain_generation(
            generation_id,
            || generation_rows_left(shard, generation_id),
            || {
                shard
                    .call_reducer_args("remove_discarded_vmap_generation", &[json!(generation_id)])
                    .context("remove a discarded vmap generation; publish the Module from this checkout first if the reducer is missing, or wait for the other import of this map to finish if the generation is no longer discarded")
            },
        )?;
        println!("vmap: deleted generation {generation_id} in {calls} call(s)");
    }
    Ok(())
}

fn matching_generation_state(existing: &serde_json::Value, plan: &VmapPlan) -> Result<Option<u64>> {
    let rows = sql_column_rows(
        existing,
        &[
            "state",
            "map_id",
            "expected_chunks",
            "accepted_chunks",
            "expected_bytes",
            "manifest_digest",
            "selection_identity",
        ],
    );
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let state = row[0].as_u64().context("invalid vmap generation state")?;
    anyhow::ensure!(
        row[1].as_u64() == Some(u64::from(plan.map_id))
            && row[2].as_u64() == Some(plan.shard_rows as u64)
            && row[4].as_u64() == Some(plan.total_bytes as u64)
            && row[5].as_str() == Some(plan.manifest.as_str())
            && row[6].as_str() == Some(plan.selection_identity.as_str()),
        "vmap generation {} has different metadata from the import plan",
        plan.generation_id
    );
    if matches!(state, VERIFIED | ACTIVE) {
        anyhow::ensure!(
            row[3].as_u64() == Some(plan.shard_rows as u64),
            "vmap generation {} is complete but has missing chunks",
            plan.generation_id
        );
    }
    Ok(Some(state))
}

// Packed text needs no JSON escapes, so a batch stays well under the node's 2 MiB body limit.
const APPEND_BATCH_BYTES: usize = 1024 * 1024;

// Each covered cell costs the reducer time, so this bounds one transaction, not one request body.
const COVERAGE_BATCH_BYTES: usize = 28_000;

// Splits a cell into stored shard rows; another value changes generation ids and manifests.
const SHARD_TRIANGLES: usize = 444;

// The 45-byte spool records occupy at most 22.5 MB per Instance Vmap Slice.
const MAX_INSTANCE_SELECTED_TRI_REFS: usize = 500_000;

struct GenerationInfo {
    map_id: u32,
    state: u64,
}

const STAGING: u64 = 0;
const VERIFIED: u64 = 1;
const ACTIVE: u64 = 2;
const DISCARDED: u64 = 3;

fn generation_info(shard: &Shard, generation_id: u64) -> Result<GenerationInfo> {
    let output = shard.query_json(
        "vmap",
        &format!("SELECT map_id, state FROM game_vmap_generation WHERE id = {generation_id}"),
    )?;
    let value: serde_json::Value =
        serde_json::from_str(&output).context("parse JSON SQL vmap generation response")?;
    let row = sql_column_rows(&value, &["map_id", "state"])
        .into_iter()
        .next()
        .ok_or_else(|| anyhow::anyhow!("unknown vmap generation {generation_id}"))?;
    let map_id = row[0].as_u64().context("vmap generation map_id")? as u32;
    let state = row[1].as_u64().context("vmap generation state")?;
    Ok(GenerationInfo { map_id, state })
}

fn generation_cells(shard: &Shard, generation_id: u64) -> Result<Vec<(u16, u16)>> {
    let output = shard.query_json(
        "vmap",
        &format!(
            "SELECT cell_x, cell_y FROM game_vmap_generation_chunk WHERE generation_id = {generation_id}"
        ),
    )?;
    let value: serde_json::Value =
        serde_json::from_str(&output).context("parse JSON SQL vmap generation-chunk cells")?;
    let mut cells: std::collections::BTreeSet<(u16, u16)> = std::collections::BTreeSet::new();
    for row in sql_column_rows(&value, &["cell_x", "cell_y"]) {
        if let (Some(x), Some(y)) = (row[0].as_u64(), row[1].as_u64()) {
            cells.insert((x as u16, y as u16));
        }
    }
    Ok(cells.into_iter().collect())
}

fn covered_cells(
    shard: &Shard,
    generation_id: u64,
) -> Result<std::collections::HashSet<(u16, u16)>> {
    let output = shard.query_json(
        "vmap",
        &format!(
            "SELECT cell_x, cell_y FROM game_vmap_nav_coverage WHERE generation_id = {generation_id}"
        ),
    )?;
    let value: serde_json::Value =
        serde_json::from_str(&output).context("parse JSON SQL vmap nav coverage cells")?;
    let mut cells = std::collections::HashSet::new();
    for row in sql_column_rows(&value, &["cell_x", "cell_y"]) {
        if let (Some(x), Some(y)) = (row[0].as_u64(), row[1].as_u64()) {
            cells.insert((x as u16, y as u16));
        }
    }
    Ok(cells)
}

fn pending_cells(
    all: &[(u16, u16)],
    already_covered: &std::collections::HashSet<(u16, u16)>,
) -> Vec<(u16, u16)> {
    all.iter()
        .copied()
        .filter(|c| !already_covered.contains(c))
        .collect()
}

fn coverage_batches(cells: &[(u16, u16)]) -> Vec<Value> {
    let mut batches = Vec::new();
    let mut cur = Vec::new();
    let mut cur_bytes = 1;
    for &(x, y) in cells {
        let entry = json!({"cell_x": x, "cell_y": y});
        let entry_bytes = entry.to_string().len() + 1;
        if !cur.is_empty() && cur_bytes + entry_bytes > COVERAGE_BATCH_BYTES {
            batches.push(Value::Array(std::mem::take(&mut cur)));
            cur_bytes = 1;
        }
        cur.push(entry);
        cur_bytes += entry_bytes;
    }
    if !cur.is_empty() {
        batches.push(Value::Array(cur));
    }
    batches
}

/// The vmap generations of `map_id` whose Navigation Coverage manifest is complete or not.
fn coverage_manifests(shard: &Shard, map_id: u32, complete: bool) -> Result<Vec<u64>> {
    let output = shard.query_json(
        "vmap",
        &format!(
            "SELECT generation_id, complete FROM game_vmap_nav_coverage_manifest WHERE map_id = {map_id}"
        ),
    )?;
    let value: serde_json::Value =
        serde_json::from_str(&output).context("parse Navigation Coverage manifests")?;
    Ok(sql_column_rows(&value, &["generation_id", "complete"])
        .into_iter()
        .filter(|row| row[1].as_bool() == Some(complete))
        .filter_map(|row| row[0].as_u64())
        .collect())
}

/// Rebuilds `map_id`'s stale Navigation Coverage; without `apply`, prints what a terrain
/// activation would mark stale.
pub(crate) fn refresh_stale_coverage(shard: &Shard, map_id: u32, apply: bool) -> Result<()> {
    let preparable = |generation_id: &u64| {
        generation_info(shard, *generation_id).map(|g| matches!(g.state, VERIFIED | ACTIVE))
    };
    if !apply {
        for generation_id in coverage_manifests(shard, map_id, true)? {
            if preparable(&generation_id)? {
                println!("-- DRY RUN: if this run activates a terrain generation of map {map_id}, it marks the Navigation Coverage of vmap generation {generation_id} stale and derives it again");
            }
        }
        return Ok(());
    }
    for generation_id in coverage_manifests(shard, map_id, false)? {
        if !preparable(&generation_id)? {
            continue;
        }
        println!("vmap-coverage: map {map_id}: the terrain changed, so generation {generation_id}'s coverage is derived again");
        run_coverage(generation_id, true, shard)
            .with_context(|| format!("derive the Navigation Coverage of vmap generation {generation_id} again; until it is complete, walkability on map {map_id} reads navigation without coverage"))?;
    }
    Ok(())
}

/// Deletes the stale coverage of `generation_id` in bounded `clear_vmap_nav_coverage` calls; the
/// last call deletes the incomplete manifest.
fn clear_stale_coverage(shard: &Shard, generation_id: u64) -> Result<()> {
    let rows_left = || -> Result<Option<u64>> {
        if coverage_manifest_complete(shard, generation_id)? != Some(false) {
            return Ok(None);
        }
        let output = shard.query_json(
            "vmap",
            &format!(
                "SELECT COUNT(*) AS n FROM game_vmap_nav_coverage WHERE generation_id = {generation_id}"
            ),
        )?;
        let value: serde_json::Value =
            serde_json::from_str(&output).context("parse a coverage row count")?;
        sql_column_rows(&value, &["n"])
            .first()
            .and_then(|row| row[0].as_u64())
            .map(Some)
            .context("no coverage row count")
    };
    let mut left = rows_left()?;
    let mut calls = 0;
    while let Some(before) = left {
        shard.call_reducer_args("clear_vmap_nav_coverage", &[json!(generation_id)])?;
        calls += 1;
        left = rows_left()?;
        if let Some(after) = left {
            if after >= before && before > 0 {
                bail!("the Navigation Coverage of vmap generation {generation_id} still holds {after} row(s) after a clear call");
            }
        }
    }
    println!(
        "vmap-coverage: generation {generation_id}: cleared its stale coverage in {calls} call(s)"
    );
    Ok(())
}

/// Whether `generation_id` has a Navigation Coverage manifest, and whether it is complete.
fn coverage_manifest_complete(shard: &Shard, generation_id: u64) -> Result<Option<bool>> {
    let output = shard.query_json(
        "vmap",
        &format!(
            "SELECT complete FROM game_vmap_nav_coverage_manifest WHERE generation_id = {generation_id}"
        ),
    )?;
    let value: serde_json::Value =
        serde_json::from_str(&output).context("parse a Navigation Coverage manifest")?;
    Ok(sql_column_rows(&value, &["complete"])
        .first()
        .and_then(|row| row[0].as_bool()))
}

pub(crate) fn run_coverage(generation_id: u64, apply: bool, shard: &Shard) -> Result<()> {
    let generation = generation_info(shard, generation_id)?;
    preflight_map_ownership(shard, generation.map_id)?;
    if !matches!(generation.state, VERIFIED | ACTIVE) {
        bail!("vmap generation {generation_id} is not verified or active (state {}) — coverage preparation refused", generation.state);
    }

    let all_cells = generation_cells(shard, generation_id)?;
    if all_cells.is_empty() {
        bail!("vmap generation {generation_id} has no staged chunks to derive coverage from");
    }
    let stale = coverage_manifest_complete(shard, generation_id)? == Some(false);
    if stale && apply {
        clear_stale_coverage(shard, generation_id)?;
    }
    let already = if stale && !apply {
        println!("-- DRY RUN: vmap generation {generation_id}'s coverage is stale; the apply clears it first");
        Default::default()
    } else {
        covered_cells(shard, generation_id)?
    };
    let pending = pending_cells(&all_cells, &already);
    let batches = coverage_batches(&pending);

    println!(
        "vmap-coverage: generation {generation_id} map {} — {} cell(s) total, {} already prepared, {} pending in {} batch(es)",
        generation.map_id,
        all_cells.len(),
        already.len(),
        pending.len(),
        batches.len()
    );
    if !apply {
        println!("-- DRY RUN: would call prepare_vmap_nav_coverage ({} batch(es)) + finalize_vmap_nav_coverage", batches.len());
        return Ok(());
    }

    for batch in batches {
        shard.call_reducer_args("prepare_vmap_nav_coverage", &[json!(generation_id), batch])?;
    }
    shard.call_reducer_args("finalize_vmap_nav_coverage", &[json!(generation_id)])?;

    let manifest = shard.query_json(
        "vmap",
        &format!(
            "SELECT generation_id, map_id, cell_count, digest, complete FROM game_vmap_nav_coverage_manifest WHERE generation_id = {generation_id}"
        ),
    )?;
    println!("vmap-coverage: applied. manifest:\n{}", manifest.trim());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::spatial::MAP_COORD_MAX;
    use lyracore_shared::terrain::CELL_SIZE;

    #[test]
    #[ignore = "requires the Operator's LYRACORE_CLIENT_DATA"]
    fn stock_instance_collision_covers_more_than_the_entrance() -> Result<()> {
        use crate::world_import_scope::{WorldImportProfile, WorldImportScope};
        let data =
            PathBuf::from(std::env::var_os("LYRACORE_CLIENT_DATA").context("missing client data")?);
        let mut chain = crate::collision::open_geometry_chain(&data)?;
        let scope = WorldImportScope::canonical(WorldImportProfile::parse("full-instances")?)?;
        let mut maps = scope
            .whole_maps
            .into_iter()
            .map(u32::try_from)
            .collect::<Result<BTreeSet<_>, _>>()?;
        // Additional source maps in the stock full-world import.
        maps.extend([369, 449, 450, 451]);
        let plans = whole_instance_plans(&mut chain, &data, maps.clone(), "stock")?;
        assert_eq!(
            maps,
            plans
                .iter()
                .map(|plan| plan.map_id)
                .collect::<BTreeSet<_>>()
        );
        assert!(plans.iter().all(|plan| plan.shard_rows > 0));
        print_instance_summary(&plans);
        let deadmines = plans.iter().find(|plan| plan.map_id == 36).unwrap();
        assert!(deadmines.keys.len() > 9);
        let route = deadmines.route_evidence.as_ref().unwrap();
        assert!(route.geometry_ready(), "{:?}", route.violations);
        let entry = &route.samples[0];
        assert_eq!(entry.position, [-14.5732, -385.475, 62.4561]);
        // az_deadmines_b_035.wmo, cave2_01, triangle 4673.
        let z = entry.support_floor.expect("Deadmines entrance floor");
        assert!((z - 62.456).abs() < 0.001, "unexpected floor {z}");
        Ok(())
    }

    #[test]
    #[ignore = "requires the Operator's LYRACORE_CLIENT_DATA"]
    fn stock_continent_collision_counts() -> Result<()> {
        use crate::world_import_scope::{WorldImportProfile, WorldImportScope};
        let data =
            PathBuf::from(std::env::var_os("LYRACORE_CLIENT_DATA").context("missing client data")?);
        let mut chain = crate::collision::open_geometry_chain(&data)?;
        let scope = WorldImportScope::canonical(WorldImportProfile::parse("full-world")?)?;
        for slice in &scope.bounded_slices {
            let plan = build_plan(&mut chain, slice.map_id, &[slice], "stock", true)?;
            println!(
                "continent {} triangles={} packed_rows={}",
                plan.map_id, plan.world_tris, plan.shard_rows
            );
            assert!(plan.world_tris > 0);
        }
        Ok(())
    }

    #[derive(Default)]
    struct FormatTotals {
        rows: usize,
        triangles: usize,
        full_bytes: usize,
        shared_bytes: usize,
        full_decode: std::time::Duration,
        shared_decode: std::time::Duration,
    }

    fn compare_formats(plan: &VmapPlan, totals: &mut FormatTotals) -> Result<()> {
        let bits = |tris: &[VmapTri]| {
            tris.iter()
                .map(|t| (t.verts.map(|v| v.map(f32::to_bits)), t.class))
                .collect::<Vec<_>>()
        };
        let timed = |blob: &[u8], spent: &mut std::time::Duration| {
            let start = std::time::Instant::now();
            let tris = lyracore_shared::vmap::decode(blob).unwrap();
            *spent += start.elapsed();
            tris
        };
        for &key in &plan.keys {
            plan.spool.for_each_shard_tris(key, |tris| {
                let full = lyracore_shared::vmap::encode(tris);
                let shared = encode_shared_corners(tris);
                let from_full = timed(&full, &mut totals.full_decode);
                let from_shared = timed(&shared, &mut totals.shared_decode);
                anyhow::ensure!(
                    bits(&from_full) == bits(tris) && bits(&from_shared) == bits(tris),
                    "map {} cell {key} differs between the formats",
                    plan.map_id
                );
                totals.rows += 1;
                totals.triangles += tris.len();
                totals.full_bytes += full.len();
                totals.shared_bytes += shared.len();
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires the Operator's LYRACORE_CLIENT_DATA"]
    fn stock_collision_formats_hold_the_same_triangles() -> Result<()> {
        use crate::world_import_scope::{WorldImportProfile, WorldImportScope};
        let data =
            PathBuf::from(std::env::var_os("LYRACORE_CLIENT_DATA").context("missing client data")?);
        let mut chain = crate::collision::open_geometry_chain(&data)?;
        let scope = WorldImportScope::canonical(WorldImportProfile::parse("full-world")?)?;
        let maps = scope
            .whole_maps
            .iter()
            .map(|&map| u32::try_from(map))
            .collect::<Result<_, _>>()?;
        let mut totals = FormatTotals::default();
        for plan in whole_instance_plans(&mut chain, &data, maps, "stock")? {
            compare_formats(&plan, &mut totals)?;
        }
        for slice in &scope.bounded_slices {
            let plan = build_plan(&mut chain, slice.map_id, &[slice], "stock", true)?;
            compare_formats(&plan, &mut totals)?;
        }
        let nanos = |spent: std::time::Duration| spent.as_nanos() as f64 / totals.triangles as f64;
        println!(
            "rows={} triangles={} full_bytes={} shared_bytes={} full_ns_per_triangle={:.1} shared_ns_per_triangle={:.1}",
            totals.rows,
            totals.triangles,
            totals.full_bytes,
            totals.shared_bytes,
            nanos(totals.full_decode),
            nanos(totals.shared_decode),
        );
        assert!(totals.shared_bytes * 3 < totals.full_bytes);
        Ok(())
    }

    #[test]
    fn missing_tile_fails_even_with_a_global_building() {
        let mut bytes = wdt_fixture(&hall());
        bytes[8 + 8 * (3 * 64 + 2)] = 1;
        let error = InstancePlacements::read(&mut PatchChain::new(), "Hall", &bytes)
            .err()
            .expect("missing ADT");
        assert!(format!("{error:#}").contains("Hall_2_3.adt"));
    }

    fn wdt_fixture(records: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (tag, payload) in [
            (b"NIAM", &[0; 64 * 64 * 8][..]),
            (b"OMWM", &b"unused.wmo\0World\\Hall.WMO\0"[..]),
            (b"FDOM", records),
        ] {
            bytes.extend(tag);
            bytes.extend((payload.len() as u32).to_le_bytes());
            bytes.extend(payload);
        }
        bytes
    }

    fn hall() -> [u8; 64] {
        let mut record = [0; 64];
        record[0] = 1;
        record[4] = 42;
        record[12..16].copy_from_slice(&7.5f32.to_le_bytes());
        record[24..28].copy_from_slice(&90f32.to_le_bytes());
        record[58] = 2;
        record[60] = 3;
        record
    }

    #[test]
    fn wdt_globals_follow_main_and_use_name_indices_and_the_map_origin() {
        let mut translated = hall();
        translated[4] = 43;
        translated[8..12].copy_from_slice(&(MAP_COORD_MAX - 20.0).to_le_bytes());
        translated[16..20].copy_from_slice(&(MAP_COORD_MAX + 5.0).to_le_bytes());
        let bytes = wdt_fixture(&[hall(), translated].concat());
        let placements = InstancePlacements::read(&mut PatchChain::new(), "Hall", &bytes).unwrap();
        assert_eq!(placements.models.len(), 2);
        let p = &placements.models[0];
        assert_eq!(p.name, "World\\Hall.WMO");
        assert_eq!(p.unique_id, 42);
        assert_eq!(p.wmo.unwrap().doodad_set, 2);
        assert_eq!(p.wmo.unwrap().name_set, 3);
        let transform = |p: &Placement| {
            apply_full(
                INSTANCE_CONVENTION,
                p.rotation,
                p.scale,
                crate::nav::place_pos(p.position),
                [1.0, 2.0, 3.0],
            )
        };
        for (p, expected) in [
            (p, [2.0, -1.0, 10.5]),
            (&placements.models[1], [-3.0, 19.0, 10.5]),
        ] {
            for (actual, expected) in transform(p).into_iter().zip(expected) {
                assert!((actual - expected).abs() < 0.001, "{actual} != {expected}");
            }
        }
    }

    #[test]
    fn only_a_clean_empty_map_can_report_no_static_geometry() {
        let plan = |records: &[u8]| {
            let placements =
                InstancePlacements::read(&mut PatchChain::new(), "Hall", &wdt_fixture(records))?;
            whole_instance_plan(451, "test", &HashMap::new(), placements, |_, _| {
                bail!("missing mesh")
            })
        };
        assert_eq!(plan(&[]).unwrap().shard_rows, 0);
        assert!(plan(&hall()).is_err());
    }

    #[test]
    fn invalid_global_placement_rejects_the_map_even_with_a_good_building() {
        let mut bad = hall();
        bad[0] = 5;
        let bytes = wdt_fixture(&[hall(), bad].concat());
        assert!(InstancePlacements::read(&mut PatchChain::new(), "Hall", &bytes).is_err());
    }

    #[test]
    fn whole_deadmines_requires_a_supported_route_before_staging_or_retirement() {
        let mut plan = whole_instance_plan(
            36,
            "test",
            &HashMap::new(),
            InstancePlacements::default(),
            |_, _| unreachable!(),
        )
        .unwrap();
        let error = plan.require_route_support().unwrap_err().to_string();
        assert!(error.contains("entry floor"), "{error}");
        plan.route_evidence = None;
        assert!(plan.require_route_support().is_err());
    }

    #[test]
    fn failed_mesh_rejects_a_map_with_enough_other_triangles() {
        let mut other = hall();
        other[4] = 43;
        let bytes = wdt_fixture(&[hall(), other].concat());
        let placements = InstancePlacements::read(&mut PatchChain::new(), "Hall", &bytes).unwrap();
        let error = whole_instance_plan(409, "test", &HashMap::new(), placements, |p, _| {
            if p.unique_id == 43 {
                bail!("reading WMO group Hall_035.wmo");
            }
            Ok(Mesh::M2(vec![
                [
                    [1.0, 1.0, 0.0],
                    [1.0, 2.0, 0.0],
                    [2.0, 1.0, 0.0]
                ];
                500
            ]))
        })
        .err()
        .expect("failed group");
        let reason = format!("{error:#}");
        assert!(
            reason.contains("map 409") && reason.contains("Hall_035.wmo"),
            "{reason}"
        );
    }

    #[test]
    fn building_only_map_packs_a_whole_plan_and_skips_destroyable_neighbors() {
        let mut destroyable = hall();
        destroyable[56] = 1;
        let bytes = wdt_fixture(&[destroyable, hall()].concat());
        let without_main = &bytes[8 + 64 * 64 * 8..];
        let placements =
            InstancePlacements::read(&mut PatchChain::new(), "Hall", without_main).unwrap();
        assert_eq!(placements.destroyable, 1);
        let plan = whole_instance_plan(409, "test", &HashMap::new(), placements, |_, _| {
            Ok(Mesh::Wmo(
                (0..500)
                    .map(|i| crate::nav::WmoTri {
                        root_id: 1,
                        group_id: 7,
                        mogp_flags: 0,
                        liquid: None,
                        tri: [
                            [1.0, 1.0, i as f32],
                            [1.0, 2.0, i as f32],
                            [2.0, 1.0, i as f32],
                        ],
                    })
                    .collect(),
            ))
        })
        .unwrap();
        assert_eq!(plan.selection_identity, "map=409;whole-instance");
        assert_eq!(plan.world_tris, 500);
        assert_eq!(plan.shard_rows, 2);
        assert_eq!(plan.keys, [cell_key(409, 511, 512)]);
    }

    #[test]
    fn draining_a_generation_stops_when_a_call_removes_nothing() {
        let mut calls = 0;
        let error = drain_generation(
            7,
            || Ok(Some(12)),
            || {
                calls += 1;
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(calls, 1);
        assert!(error.to_string().contains("publish the Module"), "{error}");
    }

    #[test]
    fn draining_a_generation_calls_until_its_row_is_gone() {
        let left = std::cell::Cell::new(Some(3u64));
        let calls = drain_generation(
            7,
            || Ok(left.get()),
            || {
                left.set(match left.get() {
                    Some(0) | None => None,
                    Some(rows) => Some(rows.saturating_sub(2)),
                });
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(calls, 3);
        assert_eq!(left.get(), None);
    }

    fn cell_bounds(cx: u16, cy: u16) -> (f32, f32, f32, f32) {
        let x_hi = MAP_COORD_MAX - cx as f32 * CELL_SIZE;
        let x_lo = x_hi - CELL_SIZE;
        let y_hi = MAP_COORD_MAX - cy as f32 * CELL_SIZE;
        let y_lo = y_hi - CELL_SIZE;
        (x_hi, x_lo, y_hi, y_lo)
    }

    fn tri_at(x: f32, y: f32, z: f32, half: f32, class: TriClass) -> VmapTri {
        VmapTri {
            verts: [[x - half, y, z], [x + half, y, z], [x, y + half, z]],
            class,
        }
    }

    fn identity_convention() -> crate::nav::Convention {
        crate::nav::Convention {
            shuffle: false,
            sign: 1.0,
            offset_deg: 0.0,
        }
    }

    #[test]
    fn roll_of_90_degrees_rotates_local_y_onto_world_z() {
        let out = apply_full(
            identity_convention(),
            [0.0, 0.0, 90.0],
            1.0,
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
        );
        assert!((out[0] - 0.0).abs() < 1e-4, "x: {out:?}");
        assert!((out[1] - 0.0).abs() < 1e-4, "y: {out:?}");
        assert!((out[2] - 1.0).abs() < 1e-4, "z: {out:?}");
    }

    #[test]
    fn pitch_of_90_degrees_rotates_local_x_onto_negative_world_z() {
        let out = apply_full(
            identity_convention(),
            [90.0, 0.0, 0.0],
            1.0,
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
        );
        assert!((out[0] - 0.0).abs() < 1e-4, "x: {out:?}");
        assert!((out[1] - 0.0).abs() < 1e-4, "y: {out:?}");
        assert!((out[2] - -1.0).abs() < 1e-4, "z: {out:?}");
    }

    #[test]
    fn roll_then_pitch_composition_order_is_roll_first() {
        let out = apply_full(
            identity_convention(),
            [90.0, 0.0, 90.0],
            1.0,
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
        );
        assert!((out[0] - 1.0).abs() < 1e-4, "x: {out:?}");
        assert!((out[1] - 0.0).abs() < 1e-4, "y: {out:?}");
        assert!((out[2] - 0.0).abs() < 1e-4, "z: {out:?}");
    }

    fn spooled_shards(map_id: u32, key: u64, tris: &[VmapTri]) -> Vec<Vec<u8>> {
        let spool = VmapSpool::new(map_id).unwrap();
        for tri in tris {
            spool.append(key, *tri).unwrap();
        }
        let mut shards = Vec::new();
        spool
            .for_each_shard(key, |shard| {
                shards.push(shard);
                Ok(())
            })
            .unwrap();
        shards
    }

    #[test]
    fn a_triangle_wholly_inside_one_cell_lands_in_exactly_one_cell() {
        let (x_hi, x_lo, y_hi, y_lo) = cell_bounds(500, 500);
        let (cx, cy) = ((x_hi + x_lo) / 2.0, (y_hi + y_lo) / 2.0);
        let t = tri_at(cx, cy, 100.0, 1.0, TriClass::M2);
        assert_eq!(tri_cells(&t).collect::<Vec<_>>(), [(500, 500)]);
    }

    #[test]
    fn a_triangle_spanning_a_cell_boundary_lands_in_every_cell_it_touches() {
        let (x_hi_500, _x_lo_500, y_hi, y_lo) = cell_bounds(500, 500);
        let cy = (y_hi + y_lo) / 2.0;
        let t = tri_at(x_hi_500, cy, 100.0, CELL_SIZE * 0.4, TriClass::M2);
        assert_eq!(tri_cells(&t).collect::<Vec<_>>(), [(499, 500), (500, 500)]);
    }

    #[test]
    fn wmo_and_m2_classification_survives_the_spool_and_packing() {
        let wmo = tri_at(
            0.0,
            0.0,
            100.0,
            1.0,
            TriClass::Wmo {
                group_id: 7,
                mogp_flags: 0x2000,
            },
        );
        let m2 = tri_at(0.0, 0.0, 105.0, 1.0, TriClass::M2);
        let shards = spooled_shards(78, 1, &[wmo, m2]);
        assert_eq!(shards.len(), 1);
        assert_eq!(
            lyracore_shared::vmap::decode(&shards[0]).unwrap(),
            [wmo, m2]
        );
    }

    #[test]
    fn a_small_cell_shards_to_exactly_one_blob() {
        let tris: Vec<VmapTri> = (0..5)
            .map(|i| tri_at(0.0, 0.0, i as f32, 1.0, TriClass::M2))
            .collect();
        let shards = spooled_shards(79, 1, &tris);
        assert_eq!(shards.len(), 1);
        assert_eq!(lyracore_shared::vmap::decode(&shards[0]).unwrap(), tris);
    }

    #[test]
    fn a_dense_cell_splits_into_capped_shards_that_reassemble_exactly() {
        let tris: Vec<VmapTri> = (0..444 * 3 + 7)
            .map(|i| tri_at(0.0, 0.0, i as f32, 1.0, TriClass::M2))
            .collect();
        let shards = spooled_shards(80, 1, &tris);
        let counts: Vec<usize> = shards
            .iter()
            .map(|blob| lyracore_shared::vmap::triangle_count(blob).unwrap())
            .collect();
        assert_eq!(counts, [444, 444, 444, 7]);
        let reassembled: Vec<VmapTri> = shards
            .iter()
            .flat_map(|blob| lyracore_shared::vmap::decode(blob).unwrap())
            .collect();
        assert_eq!(reassembled, tris);
    }

    #[test]
    fn disk_spool_lists_cells_in_key_order() {
        let spool = VmapSpool::new(77).unwrap();
        for key in [9u64, 3] {
            spool
                .append(key, tri_at(0.0, 0.0, 0.0, 1.0, TriClass::M2))
                .unwrap();
        }
        assert_eq!(spool.keys().unwrap(), vec![3, 9]);
    }

    #[test]
    fn completed_generation_reuse_requires_matching_metadata_and_all_chunks() {
        let plan = VmapPlan {
            map_id: 78,
            ownership: VmapOwnership::Spatial,
            source_identity: "client-data-path:/moved/Data".into(),
            selection_identity: "map=78;fixture".into(),
            spool: VmapSpool::new(78).unwrap(),
            keys: vec![],
            total_bytes: 123,
            shard_rows: 2,
            manifest: "0123".into(),
            generation_id: 456,
            world_tris: 0,
            wmo_tris: 0,
            skips: Default::default(),
            route_evidence: None,
        };
        let columns = [
            "state",
            "map_id",
            "expected_chunks",
            "accepted_chunks",
            "expected_bytes",
            "manifest_digest",
            "source_identity",
            "selection_identity",
        ];
        let response = |rows| {
            serde_json::json!([{
                "schema": {"elements": columns.map(|name| serde_json::json!({"name":{"some":name}}))},
                "rows": rows,
            }])
        };
        assert_eq!(
            matching_generation_state(&response(serde_json::json!([])), &plan).unwrap(),
            None
        );
        for state in [VERIFIED, ACTIVE] {
            let row = serde_json::json!([
                state,
                78,
                2,
                2,
                123,
                "0123",
                "client-data-path:/original/Data",
                "map=78;fixture"
            ]);
            assert_eq!(
                matching_generation_state(&response(serde_json::json!([row])), &plan).unwrap(),
                Some(state)
            );
            for (index, wrong) in [
                (1, serde_json::json!(79)),
                (2, serde_json::json!(3)),
                (3, serde_json::json!(1)),
                (4, serde_json::json!(124)),
                (5, serde_json::json!("different digest")),
                (7, serde_json::json!("another scope")),
            ] {
                let mut changed = row.clone();
                changed[index] = wrong;
                assert_eq!(
                    matching_generation_state(&response(serde_json::json!([changed])), &plan)
                        .unwrap_err()
                        .to_string(),
                    if index == 3 {
                        format!(
                            "vmap generation {} is complete but has missing chunks",
                            plan.generation_id
                        )
                    } else {
                        format!(
                            "vmap generation {} has different metadata from the import plan",
                            plan.generation_id
                        )
                    }
                );
            }
        }
    }

    fn sql_reply(columns: &[&str], rows: Value) -> (u16, String) {
        let elements: Vec<Value> = columns
            .iter()
            .map(|name| json!({"name": {"some": name}}))
            .collect();
        let body = json!([{"schema": {"elements": elements}, "rows": rows}]);
        (200, body.to_string())
    }

    // The node stops when its request receiver is dropped, so a caller keeps it.
    fn node_with(mut replies: Vec<(u16, String)>) -> (Shard, std::sync::mpsc::Receiver<String>) {
        replies.insert(0, (200, crate::shard::tests::definition().to_string()));
        crate::shard::tests::node(replies)
    }

    fn fixture_plan() -> VmapPlan {
        let spool = VmapSpool::new(78).unwrap();
        finish_plan(
            78,
            "test",
            "map=78;fixture".into(),
            spool,
            0,
            0,
            VmapOwnership::Spatial,
        )
        .unwrap()
    }

    #[test]
    fn unfinished_generations_of_other_imports_come_with_the_command_that_discards_them() {
        let plan = fixture_plan();
        let columns = ["id", "expected_bytes"];
        let (shard, _requests) = node_with(vec![
            sql_reply(&columns, json!([[7003, 4096], [plan.generation_id, 10]])),
            sql_reply(&columns, json!([[7004, 8192]])),
        ]);
        let notices = unfinished_generations(&shard, &plan).unwrap();
        assert_eq!(notices.len(), 2);
        for (notice, id) in notices.iter().zip([7003, 7004]) {
            let command = format!(
                "spacetime call --server {} realm -- discard_vmap_generation {id}",
                shard.server
            );
            assert!(
                notice.ends_with(&format!("{command} {COMMAND_FORMS}")),
                "{notice}"
            );
        }
    }

    #[test]
    fn replaced_navigation_coverage_is_noticed_until_the_new_generation_has_its_own() {
        let plan = fixture_plan();
        let generations = |rows| sql_reply(&["id", "expected_bytes"], rows);
        let manifest = |rows| sql_reply(&["complete"], rows);
        let replaces = |replies| {
            let (shard, _requests) = node_with(replies);
            replaces_coverage(&shard, &plan).unwrap()
        };

        assert!(replaces(vec![
            manifest(json!([])),
            generations(json!([[7001, 10]])),
            manifest(json!([[true]])),
        ]));
        assert!(
            replaces(vec![
                manifest(json!([])),
                generations(json!([[plan.generation_id, 10]])),
                manifest(json!([])),
                generations(json!([[7001, 10]])),
                manifest(json!([[true]])),
            ]),
            "a run that stopped after activation"
        );
        assert!(!replaces(vec![manifest(json!([[true]]))]));
        assert!(!replaces(vec![
            manifest(json!([])),
            generations(json!([[7001, 10]])),
            manifest(json!([])),
            generations(json!([])),
        ]));
    }

    #[test]
    fn a_failed_import_keeps_the_coverage_notices_of_the_maps_before_it() {
        let plans = [fixture_plan(), fixture_plan()];
        let plan = &plans[0];
        let generations = |rows| sql_reply(&["id", "expected_bytes"], rows);
        let manifest = |rows| sql_reply(&["complete"], rows);
        let active = sql_reply(
            &[
                "state",
                "map_id",
                "expected_chunks",
                "accepted_chunks",
                "expected_bytes",
                "manifest_digest",
                "selection_identity",
            ],
            json!([[
                ACTIVE,
                plan.map_id,
                plan.shard_rows,
                plan.shard_rows,
                plan.total_bytes,
                plan.manifest,
                plan.selection_identity
            ]]),
        );
        let (shard, _requests) = node_with(vec![
            manifest(json!([])),
            generations(json!([[7001, 10]])),
            manifest(json!([[true]])),
            generations(json!([])),
            active,
            generations(json!([])),
            (530, "the second map fails".into()),
        ]);
        let mut notices = Vec::new();
        let error = apply_plans(&shard, &plans, &mut notices).unwrap_err();
        assert!(
            format!("{error:#}").contains("the second map fails"),
            "{error:#}"
        );
        assert_eq!(notices, [coverage_notice(&shard, plan)]);
    }

    #[test]
    fn a_module_that_cannot_read_the_chunks_asks_for_the_matching_module() {
        let append = |reply: &str| {
            let (shard, _requests) = node_with(vec![(530, reply.into())]);
            format!("{:#}", append_chunks(&shard, 1, "").unwrap_err())
        };
        let refusal = append("invalid vmap chunk: VersionMismatch(2)");
        assert!(refusal.contains("publish the Module"), "{refusal}");
        assert!(refusal.contains("VersionMismatch(2)"), "{refusal}");
        assert!(!append("vmap generation is not staging").contains("publish the Module"));
    }

    #[test]
    fn placement_key_deduplicates_an_overlap_without_merging_distinct_placements() {
        let placement = Placement {
            name: "World\\wmo\\test.wmo".to_owned(),
            is_wmo: true,
            unique_id: 1,
            position: [1.0, 2.0, 3.0],
            rotation: [0.0, 90.0, 0.0],
            scale: 1.0,
            bounds_min: None,
            bounds_max: None,
            wmo: Some(crate::nav::WmoPlacement {
                flags: 0,
                doodad_set: 0,
                name_set: 0,
            }),
        };
        let mut shifted = placement.clone();

        shifted.position[0] += 1.0;
        assert_ne!(placement_key(&placement), placement_key(&shifted));
    }

    #[test]
    fn ownership_parser_accepts_the_requested_map_and_rejects_another() {
        let rows = r#"[{"schema":{"elements":[{"name":{"some":"map_id"}}]},"rows":[[0],[36]]}]"#;
        assert!(sql_has_map(rows, 0).unwrap());
        assert!(sql_has_map(rows, 36).unwrap());
        assert!(!sql_has_map(rows, 1).unwrap());
        assert!(!sql_has_map(
            r#"[{"schema":{"elements":[{"name":{"some":"map_id"}}]},"rows":[]}]"#,
            0
        )
        .unwrap());
    }

    #[test]
    fn instance_ownership_requires_the_exact_config_row() {
        let owned = r#"[{"schema":{"elements":[{"name":{"some":"id"}},{"name":{"some":"hosts_instances"}}]},"rows":[[0,true]]}]"#;
        assert!(sql_owns_instance_pool(owned).unwrap());
        assert!(!sql_owns_instance_pool(&owned.replace("true", "false")).unwrap());
        assert!(!sql_owns_instance_pool(&owned.replace("[0,true]", "[1,true]")).unwrap());
        assert_eq!(
            sql_owns_instance_pool("not json").unwrap_err().to_string(),
            "parse JSON SQL Instance Pool response"
        );
    }

    fn wmo_tri(verts: [[f32; 3]; 3]) -> VmapTri {
        VmapTri {
            verts,
            class: TriClass::Wmo {
                group_id: 1,
                mogp_flags: 0,
            },
        }
    }

    fn ramp(x0: f32, x1: f32, z0: f32, z1: f32) -> Vec<VmapTri> {
        vec![
            wmo_tri([[x0, -1.0, z0], [x1, 1.0, z1], [x1, -1.0, z1]]),
            wmo_tri([[x0, -1.0, z0], [x0, 1.0, z0], [x1, 1.0, z1]]),
        ]
    }

    fn route_slice(
        entry_z: f32,
        exit_z: f32,
        exit_radius: f32,
    ) -> crate::world_import_scope::InstanceVmapSlice {
        crate::world_import_scope::InstanceVmapSlice {
            name: "worked-route".to_owned(),
            map_id: 36,
            entry: [0.0, 0.0, entry_z],
            exit: [5.0, 0.0, exit_z],
            exit_radius,
            collar_cells: 1,
        }
    }

    fn route_cells(tris: &[VmapTri]) -> HashMap<(u16, u16), Vec<VmapTri>> {
        let mut cells = HashMap::new();
        for tri in tris {
            for cell in tri_cells(tri) {
                cells.entry(cell).or_insert_with(Vec::new).push(*tri);
            }
        }
        cells
    }

    fn route_evidence(
        tris: Vec<VmapTri>,
        entry_z: f32,
        exit_z: f32,
        exit_radius: f32,
    ) -> InstanceRouteEvidence {
        let cells = route_cells(&tris);
        let selected_keys = cells
            .keys()
            .map(|&(cell_x, cell_y)| lyracore_shared::terrain::cell_key(36, cell_x, cell_y))
            .collect();
        let selected_tri_refs = cells.values().map(Vec::len).sum();
        instance_route_evidence(
            &route_slice(entry_z, exit_z, exit_radius),
            selected_keys,
            selected_tri_refs,
            &cells,
        )
    }

    #[test]
    fn a_clear_ramp_retains_supported_route_samples() {
        let evidence = route_evidence(ramp(-1.0, 6.0, 10.0, 12.8), 10.4, 12.4, 0.0);
        assert!(
            evidence.geometry_ready(),
            "violations: {:?}",
            evidence.violations
        );
        assert_eq!(evidence.selected_keys.len(), 4);
        assert_eq!(evidence.selected_tri_refs, 8);
        assert_eq!(evidence.samples.len(), 11);
        assert!(evidence
            .samples
            .iter()
            .all(|sample| sample.support_floor.is_some()
                && sample.headroom_hit.is_none()
                && sample.step_hit.is_none()));
    }

    #[test]
    fn supported_travel_into_the_exit_volume_does_not_require_center_floor() {
        let evidence = route_evidence(ramp(-1.0, 4.0, 10.0, 10.0), 10.0, 10.0, 1.5);
        assert!(
            evidence.geometry_ready(),
            "violations: {:?}",
            evidence.violations
        );
        assert_eq!(evidence.supported_exit_sample, Some(8));
        assert_eq!(
            evidence.samples[8].supported_position(),
            Some([4.0, 0.0, 10.0])
        );
        assert_eq!(evidence.samples[8].support_floor, Some(10.0));
        assert_eq!(evidence.samples.last().unwrap().support_floor, None);
        assert!(evidence
            .diagnostics
            .iter()
            .any(|finding| finding.contains("exit center floor does not match")));
    }

    #[test]
    fn missing_support_before_the_exit_volume_refuses_the_route() {
        let mut tris = ramp(-1.0, 2.0, 10.0, 10.0);
        tris.extend(ramp(3.5, 4.0, 10.0, 10.0));
        let evidence = route_evidence(tris, 10.0, 10.0, 1.5);
        assert!(!evidence.geometry_ready());
        assert_eq!(evidence.supported_exit_sample, None);
        assert!(evidence
            .violations
            .iter()
            .any(|violation| violation.contains("sample 5 has no retained walkable floor")));
        assert!(evidence
            .violations
            .iter()
            .any(|violation| violation.contains("no continuously supported route sample")));
    }

    #[test]
    fn a_hole_in_the_retained_floor_refuses_the_route() {
        let mut tris = ramp(-1.0, 0.75, 10.0, 10.0);
        tris.extend(ramp(4.25, 6.0, 10.0, 10.0));
        let evidence = route_evidence(tris, 10.0, 10.0, 0.0);
        assert!(!evidence.geometry_ready());
        assert!(evidence
            .violations
            .iter()
            .any(|violation| violation.contains("no retained walkable floor")));
    }

    #[test]
    fn an_excessive_drop_or_upper_deck_refuses_the_route() {
        for (tris, entry_z, exit_z) in [
            (
                {
                    let mut tris = ramp(-1.0, 2.5, 10.0, 10.0);
                    tris.extend(ramp(2.5, 6.0, 8.0, 8.0));
                    tris
                },
                10.0,
                8.0,
            ),
            (
                {
                    let mut tris = ramp(-1.0, 6.0, 10.0, 10.0);
                    tris.extend(ramp(2.5, 6.0, 11.5, 11.5));
                    tris
                },
                10.0,
                11.5,
            ),
        ] {
            let evidence = route_evidence(tris, entry_z, exit_z, 0.0);
            assert!(!evidence.geometry_ready());
            assert!(evidence
                .violations
                .iter()
                .any(|violation| violation.contains("exceeds step height")));
        }
    }

    #[test]
    fn an_obstruction_on_the_route_refuses_staging_evidence() {
        let mut tris = ramp(-1.0, 6.0, 10.0, 10.0);
        tris.extend([
            wmo_tri([[2.5, -1.0, 10.0], [2.5, 1.0, 20.0], [2.5, -1.0, 20.0]]),
            wmo_tri([[2.5, -1.0, 10.0], [2.5, 1.0, 10.0], [2.5, 1.0, 20.0]]),
        ]);
        let evidence = route_evidence(tris, 10.0, 10.0, 0.0);
        assert!(!evidence.geometry_ready());
        assert!(evidence.direct_step_hit.is_some());
        assert!(evidence
            .violations
            .iter()
            .any(|violation| violation == "direct route is obstructed"));
    }

    #[test]
    fn instance_route_reports_both_floors_and_the_direct_collision() {
        let class = TriClass::Wmo {
            group_id: 1,
            mogp_flags: 0,
        };
        let tris = vec![
            VmapTri {
                verts: [[-1.0, -1.0, 10.0], [1.0, 1.0, 10.0], [1.0, -1.0, 10.0]],
                class,
            },
            VmapTri {
                verts: [[-1.0, -1.0, 10.0], [-1.0, 1.0, 10.0], [1.0, 1.0, 10.0]],
                class,
            },
            VmapTri {
                verts: [[4.0, -1.0, 12.0], [6.0, 1.0, 12.0], [6.0, -1.0, 12.0]],
                class,
            },
            VmapTri {
                verts: [[4.0, -1.0, 12.0], [4.0, 1.0, 12.0], [6.0, 1.0, 12.0]],
                class,
            },
            VmapTri {
                verts: [[2.5, -1.0, 0.0], [2.5, 1.0, 20.0], [2.5, -1.0, 20.0]],
                class,
            },
            VmapTri {
                verts: [[2.5, -1.0, 0.0], [2.5, 1.0, 0.0], [2.5, 1.0, 20.0]],
                class,
            },
        ];
        let by_cell = route_cells(&tris);
        let selected_keys = by_cell
            .keys()
            .map(|&(cell_x, cell_y)| lyracore_shared::terrain::cell_key(36, cell_x, cell_y))
            .collect();
        let selected_tri_refs = by_cell.values().map(Vec::len).sum();
        let slice = crate::world_import_scope::InstanceVmapSlice {
            name: "worked-route".to_owned(),
            map_id: 36,
            entry: [0.0, 0.0, 10.0],
            exit: [5.0, 0.0, 12.0],
            exit_radius: 0.0,
            collar_cells: 1,
        };
        let evidence = instance_route_evidence(&slice, selected_keys, selected_tri_refs, &by_cell);
        assert_eq!(evidence.samples[0].support_floor, Some(10.0));
        assert_eq!(evidence.samples.last().unwrap().support_floor, Some(12.0));
        let hit = evidence.direct_step_hit.expect("direct route crosses wall");
        assert!((hit[0] - 2.5).abs() < 0.001, "unexpected hit {hit:?}");
    }

    #[test]
    fn pending_cells_skips_what_a_prior_run_already_covered() {
        let all = vec![(1, 1), (2, 2), (3, 3)];
        let mut covered = std::collections::HashSet::new();
        covered.insert((2, 2));
        assert_eq!(pending_cells(&all, &covered), vec![(1, 1), (3, 3)]);
        assert!(pending_cells(&all, &std::collections::HashSet::new()) == all);
        let all_covered: std::collections::HashSet<_> = all.iter().copied().collect();
        assert!(
            pending_cells(&all, &all_covered).is_empty(),
            "a fully resumed run submits nothing"
        );
    }

    #[test]
    fn append_batches_fill_to_the_byte_cap_and_keep_every_row_in_order() {
        let rows: Vec<String> = (0..60)
            .map(|ordinal| {
                let blob = vec![0xab; 20_000];
                format!("{ordinal},1,65535,65535,{}", crate::load::hex_text(&blob))
            })
            .collect();
        let mut open = String::new();
        let mut batches: Vec<String> = rows
            .iter()
            .filter_map(|row| push_chunk_row(&mut open, row))
            .collect();
        batches.push(open);

        // 26 rows of about 40,020 bytes fit in 1 MiB.
        let counts: Vec<_> = batches.iter().map(|b| b.split(';').count()).collect();
        assert_eq!(counts, [26, 26, 8]);
        assert_eq!(batches.join(";"), rows.join(";"));
        for batch in &batches {
            let body = serde_json::to_vec(&[json!(u64::MAX), json!(batch)]).unwrap();
            assert!(body.len() <= crate::shard::NODE_BODY_LIMIT);
        }
    }

    #[test]
    fn coverage_batches_split_a_fixture_larger_than_one_batch_and_reassemble_exactly() {
        let cells: Vec<(u16, u16)> = (0..2000u32)
            .map(|i| (i as u16, (i * 7 % 997) as u16))
            .collect();
        let batches = coverage_batches(&cells);
        assert!(batches.len() > 1, "fixture must not fit in one batch");
        for b in &batches {
            let bytes = b.to_string().len();
            assert!(
                bytes <= COVERAGE_BATCH_BYTES,
                "batch exceeds the byte cap: {bytes} > {COVERAGE_BATCH_BYTES}"
            );
        }
        let mut reassembled: Vec<(u16, u16)> = batches
            .iter()
            .flat_map(|b| {
                b.as_array().unwrap().iter().map(|c| {
                    (
                        c["cell_x"].as_u64().unwrap() as u16,
                        c["cell_y"].as_u64().unwrap() as u16,
                    )
                })
            })
            .collect();
        let mut expected = cells.clone();
        reassembled.sort_unstable();
        expected.sort_unstable();
        assert_eq!(
            reassembled, expected,
            "batch boundaries never drop or duplicate a cell"
        );
    }

    #[test]
    fn coverage_batches_of_an_empty_set_is_empty() {
        assert!(coverage_batches(&[]).is_empty());
    }
}
