pub(crate) mod mmap;
use anyhow::{bail, Context, Result};
use lyracore_shared::nav::{
    derive_cell_on, high_floors, merge_cells, raised_grounds, sub_index, walk_set, NavCellData,
    RaisedGround, OBS_BYTES, OBS_NONE, WALK_BYTES, WALK_DIM, WALK_MARGIN,
};
use lyracore_shared::terrain::{cell_index, cell_key, ADT_SIZE, CELL_SIZE};
use lyracore_shared::vmap::{TriClass, VmapTri};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Cursor;
use std::path::Path;
use wow_mpq::PatchChain;

use crate::collision::{offset_to_index, resolve_name};
use crate::geometry_generation::{require_module, Kind, Plan};
use crate::load::Row;
use crate::vmap::apply_full;

// ADT placement origin offset in yards.
const PLACE_K: f32 = 32.0 * ADT_SIZE;
// A 50-degree slope rises about 4.97 yards over one 4.17-yard terrain quad.
const MAX_QUAD_RISE: f32 = 4.97;

pub(crate) type Tri = [[f32; 3]; 3];

pub(crate) struct WmoTri {
    pub(crate) root_id: u32,
    pub(crate) tri: Tri,
    pub(crate) group_id: u32,
    pub(crate) mogp_flags: u32,
    pub(crate) liquid: Option<bool>,
}

pub(crate) enum Mesh {
    Wmo(Vec<WmoTri>),
    M2(Vec<Tri>),
}

impl Mesh {
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Wmo(tris) => tris.len(),
            Self::M2(tris) => tris.len(),
        }
    }
}

// wow-wmo 0.7 omits nested MODR and retains only a header for MLIQ.
fn wmo_chunk<'a>(bytes: &'a [u8], wanted: &[u8; 4]) -> Option<&'a [u8]> {
    let mut rest = bytes;
    while rest.len() >= 8 {
        let size = u32::from_le_bytes(rest[4..8].try_into().ok()?) as usize;
        let tag = &rest[..4];
        rest = &rest[8..];
        if tag == b"PGOM" {
            rest = rest.get(68..)?;
            continue;
        }
        if tag == wanted {
            return rest.get(..size);
        }
        rest = rest.get(size..)?;
    }
    None
}

fn doodad_references(bytes: &[u8]) -> impl Iterator<Item = u32> + '_ {
    wmo_chunk(bytes, b"RDOM")
        .unwrap_or_default()
        .chunks_exact(2)
        .map(|pair| u32::from(u16::from_le_bytes([pair[0], pair[1]])))
}

#[test]
fn nested_doodad_references_are_read_from_the_group() {
    let mut group = b"PGOM".to_vec();
    group.extend(80u32.to_le_bytes());
    group.extend([0; 68]);
    group.extend(b"RDOM");
    group.extend(4u32.to_le_bytes());
    group.extend([1, 0, 0, 1]);
    assert_eq!(doodad_references(&group).collect::<Vec<_>>(), [1, 256]);
}

// Classic MLIQ has a 30-byte header and 8 bytes per vertex.
fn append_liquid(
    data: &[u8],
    root_id: u32,
    group_id: u32,
    kind: u32,
    tris: &mut Vec<WmoTri>,
) -> Result<()> {
    anyhow::ensure!(data.len() >= 30, "truncated MLIQ header");
    let word = |i: usize| u32::from_le_bytes(data[i..i + 4].try_into().unwrap());
    let (cols, rows, nx, ny) = (
        word(0) as usize,
        word(4) as usize,
        word(8) as usize,
        word(12) as usize,
    );
    if nx == 0 || ny == 0 {
        return Ok(());
    }
    anyhow::ensure!(
        cols.checked_sub(1) == Some(nx)
            && rows.checked_sub(1) == Some(ny)
            && cols <= (data.len() - 30) / 8 / rows,
        "invalid MLIQ dimensions"
    );
    let flags = data[30 + cols * rows * 8..]
        .get(..nx * ny)
        .context("truncated MLIQ tiles")?;
    let (ox, oy) = (f32::from_bits(word(16)), f32::from_bits(word(20)));
    let vertex = |x: usize, y: usize| {
        let z = f32::from_bits(word(30 + 8 * (x + cols * y) + 4));
        [
            ox + x as f32 * lyracore_shared::terrain::QUAD,
            oy + y as f32 * lyracore_shared::terrain::QUAD,
            z,
        ]
    };
    for (i, flag) in flags.iter().enumerate() {
        if flag & 15 == 15 {
            continue;
        }
        let (x, y) = (i % nx, i / nx);
        let (a, b, c, d) = (
            vertex(x, y),
            vertex(x + 1, y),
            vertex(x + 1, y + 1),
            vertex(x, y + 1),
        );
        let entry = if kind == 0 {
            u32::from(flag & 15) + 1
        } else {
            kind
        };
        for tri in [[a, b, c], [a, c, d]] {
            anyhow::ensure!(
                tri.iter().flatten().all(|n| n.is_finite()),
                "invalid MLIQ vertex"
            );
            tris.push(WmoTri {
                tri,
                root_id,
                group_id,
                mogp_flags: 0,
                liquid: Some(entry <= 20 && (entry - 1) % 4 == 2),
            });
        }
    }
    Ok(())
}

#[test]
fn classic_model_liquid_uses_vertex_heights_and_skips_hidden_tiles() {
    let mut bytes = Vec::new();
    for word in [3u32, 2, 2, 1, 0, 0, 0] {
        bytes.extend(word.to_le_bytes());
    }
    bytes.extend([0; 2]);
    for height in 0..6 {
        bytes.extend([0; 4]);
        bytes.extend((height as f32).to_le_bytes());
    }
    bytes.extend([0, 0x8f]);
    let mut tris = Vec::new();
    append_liquid(&bytes, 1, 7, 1, &mut tris).unwrap();
    assert_eq!(tris.len(), 2);
    assert_eq!(tris[0].tri[2][2], 4.0);
    assert_eq!(tris[1].tri[1], tris[0].tri[2]);
}

#[derive(Default)]
pub(crate) struct InstanceSkips {
    pub(crate) excluded_groups: usize,
    pub(crate) empty_meshes: usize,
    pub(crate) embedded_doodads: usize,
    pub(crate) invalid_sets: usize,
}

fn collision_root(bytes: &[u8]) -> Result<wow_wmo::root_parser::WmoRoot> {
    let mut reader = Cursor::new(bytes);
    let mut chunks = wow_wmo::discover_wmo_chunks(&mut reader)?;
    // Blackfathom has non-UTF-8 strings outside the collision metadata.
    chunks
        .chunks
        .retain(|chunk| matches!(chunk.id.as_str(), "MVER" | "MOHD" | "MODS"));
    anyhow::ensure!(
        chunks
            .chunks
            .iter()
            .any(|chunk| chunk.id.as_str() == "MOHD" && chunk.size >= 64),
        "missing or truncated MOHD"
    );
    wow_wmo::root_parser::parse_root_file(&mut reader, chunks)
        .map_err(|error| anyhow::anyhow!("{error}"))
}

#[test]
fn collision_root_ignores_non_utf8_texture_names() {
    let mut bytes = b"REVM".to_vec();
    bytes.extend(4u32.to_le_bytes());
    bytes.extend(17u32.to_le_bytes());
    bytes.extend(b"DHOM");
    bytes.extend(64u32.to_le_bytes());
    let mut header = [0; 64];
    header[4] = 3;
    bytes.extend(header);
    bytes.extend(b"XTOM");
    bytes.extend(2u32.to_le_bytes());
    bytes.extend([0xff, 0]);
    assert_eq!(collision_root(&bytes).unwrap().n_groups, 3);
}

fn solid_face(flags: u8) -> bool {
    const COLLISION: u8 = 0x08;
    const DETAIL: u8 = 0x04;
    const NO_CAMERA_COLLISION: u8 = 0x02;
    const RENDER: u8 = 0x20;
    flags & COLLISION != 0
        || (flags & DETAIL == 0 && (flags & NO_CAMERA_COLLISION == 0 || flags & RENDER != 0))
}

fn excluded_group(flags: u32, names: &[u8], offset: u32) -> bool {
    flags & (0x80 | 0x0400_0000) != 0
        || names
            .get(offset as usize..)
            .is_some_and(|tail| tail.split(|&v| v == 0).next() == Some(b"antiportal"))
}

#[test]
fn solid_faces_include_rendered_walls_and_explicit_collision() {
    for flags in 0..=u8::MAX {
        let previous = flags & 8 != 0 || flags & 6 == 0;
        let standard = flags & 8 != 0 || flags & 0x24 == 0x20;
        assert_eq!(solid_face(flags), previous || standard, "flags {flags:#x}");
    }
}

#[test]
fn unreachable_and_antiportal_groups_do_not_make_floors() {
    let names = b"\0Fakeexterior\0antiportal\0antiportal2\0";
    assert!(excluded_group(0x89, names, 1));
    assert!(excluded_group(0x0400_0000, names, 1));
    assert!(excluded_group(0, names, 14));
    assert!(!excluded_group(0, names, 25));
    assert!(!excluded_group(0, names, u32::MAX));
}

fn wmo_tris(
    chain: &mut PatchChain,
    name: &str,
    mut instance: Option<(u16, &mut InstanceSkips)>,
) -> Result<Vec<WmoTri>> {
    let root_bytes = chain
        .read_file(name)
        .with_context(|| format!("reading WMO root {name}"))?;
    let root = collision_root(&root_bytes).with_context(|| format!("parsing WMO root {name}"))?;
    // MOGP stores byte offsets into MOGN, including its leading NULs.
    let names = wmo_chunk(&root_bytes, b"NGOM").unwrap_or_default();
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let mut tris = Vec::new();
    let mut refs = HashSet::new();
    for g in 0..root.n_groups {
        let gname = format!("{stem}_{g:03}.wmo");
        let bytes = chain
            .read_file(&gname)
            .with_context(|| format!("reading WMO group {gname}"))?;
        let group = crate::collision::parse_wmo_group(&bytes, &gname)
            .with_context(|| format!("parsing WMO group {gname}"))?;
        if excluded_group(group.flags, names, group.group_name_index) {
            if let Some((_, skips)) = &mut instance {
                skips.excluded_groups += 1;
            }
            continue;
        }
        if instance.is_some() {
            refs.extend(doodad_references(&bytes));
        }
        // Reserve the high bit for a resolved group/area pair. A group without
        // an ID still needs a distinct local key for its floor and liquid.
        let group_id = if group.area_table_id == u32::MAX {
            0x4000_0000 | g
        } else {
            group.area_table_id
        };
        anyhow::ensure!(group_id < 0x8000_0000, "invalid WMO group ID in {gname}");
        if let Some(data) = wmo_chunk(&bytes, b"QILM") {
            let kind = if root.flags & 4 != 0 {
                group.group_liquid
            } else if group.group_liquid == 15 {
                0
            } else {
                group.group_liquid.saturating_add(1)
            };
            append_liquid(data, root.wmo_id, group_id, kind, &mut tris)
                .with_context(|| format!("parsing liquid in WMO group {gname}"))?;
        }
        let v = &group.vertex_positions;
        anyhow::ensure!(
            group.vertex_indices.len() == group.material_info.len() * 3,
            "inconsistent MOPY and MOVI triangle counts in WMO group {gname}"
        );
        for (t, idx) in group.vertex_indices.chunks_exact(3).enumerate() {
            if !solid_face(group.material_info[t].flags) {
                continue;
            }
            let (a, b, c) = (idx[0] as usize, idx[1] as usize, idx[2] as usize);
            anyhow::ensure!(
                a < v.len() && b < v.len() && c < v.len(),
                "invalid vertex in WMO group {gname} triangle {t}"
            );
            anyhow::ensure!(
                [a, b, c]
                    .iter()
                    .all(|&i| v[i].x.is_finite() && v[i].y.is_finite() && v[i].z.is_finite()),
                "non-finite vertex in WMO group {gname} triangle {t}"
            );
            tris.push(WmoTri {
                tri: [
                    [v[a].x, v[a].y, v[a].z],
                    [v[b].x, v[b].y, v[b].z],
                    [v[c].x, v[c].y, v[c].z],
                ],
                // wow-wmo names the MOGP unique ID area_table_id. group_index is always zero.
                root_id: root.wmo_id,
                group_id,
                mogp_flags: group.flags,
                liquid: None,
            });
        }
    }
    if let Some((set, skips)) = instance {
        if let Some(set) = root.doodad_sets.get(usize::from(set)) {
            let range = set.start_index..set.start_index.saturating_add(set.count);
            skips.embedded_doodads += refs.iter().filter(|index| range.contains(index)).count();
        } else if !refs.is_empty() {
            skips.invalid_sets += 1;
        }
    }
    Ok(tris)
}

pub(crate) fn m2_tris(chain: &mut PatchChain, name: &str) -> Result<Vec<Tri>> {
    let m2_name = name
        .rsplit_once('.')
        .map(|(stem, _)| format!("{stem}.m2"))
        .unwrap_or_else(|| name.to_string());
    let bytes = chain
        .read_file(&m2_name)
        .with_context(|| format!("reading M2 {m2_name}"))?;
    crate::m2_collision::triangles(&bytes)
        .with_context(|| format!("reading collision from M2 {m2_name}"))
}

// Placement coordinates map to world as K - z, K - x, y.
pub(crate) fn place_pos(p: [f32; 3]) -> [f32; 3] {
    [PLACE_K - p[2], PLACE_K - p[0], p[1]]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Convention {
    // true converts Y-up local axes to Z-up world axes as -z, -x, y.
    pub(crate) shuffle: bool,
    // World yaw in degrees is sign * rotation[1] + offset_deg.
    pub(crate) sign: f32,
    pub(crate) offset_deg: f32,
}

pub(crate) fn aabb(points: impl Iterator<Item = [f32; 3]>) -> ([f32; 3], [f32; 3]) {
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in points {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    (lo, hi)
}

fn mohd_calibration_points(bounds_min: [f32; 3], bounds_max: [f32; 3]) -> Result<Vec<[f32; 3]>> {
    if !bounds_min.into_iter().chain(bounds_max).all(f32::is_finite) {
        bail!("WMO MOHD bounds are not finite");
    }
    if (0..3).any(|axis| bounds_min[axis] > bounds_max[axis]) {
        bail!("WMO MOHD bounds are not ordered");
    }

    let mut points = Vec::with_capacity(8);
    for x in [bounds_min[0], bounds_max[0]] {
        for y in [bounds_min[1], bounds_max[1]] {
            for z in [bounds_min[2], bounds_max[2]] {
                points.push([x, y, z]);
            }
        }
    }
    Ok(points)
}

fn wmo_calibration_points(chain: &mut PatchChain, name: &str) -> Result<Vec<[f32; 3]>> {
    let root_bytes = chain
        .read_file(name)
        .with_context(|| format!("reading WMO root {name}"))?;
    let root = collision_root(&root_bytes).with_context(|| format!("parsing WMO root {name}"))?;
    mohd_calibration_points(root.bounding_box_min, root.bounding_box_max)
        .with_context(|| format!("validating WMO root bounds {name}"))
}

pub(crate) struct Calibration {
    pub(crate) convention: Convention,
    pub(crate) q25_error_yards: f32,
}

fn calibration(samples: &[(&Placement, Vec<[f32; 3]>)]) -> Result<Calibration> {
    let mut candidates = Vec::new();
    for shuffle in [false, true] {
        for sign in [1.0f32, -1.0] {
            for offset_deg in [0.0f32, 90.0, 180.0, 270.0] {
                candidates.push(Convention {
                    shuffle,
                    sign,
                    offset_deg,
                });
            }
        }
    }
    let mut best: Option<(f32, Convention)> = None;
    for conv in candidates {
        let mut errs: Vec<f32> = Vec::new();
        for (p, calibration_points) in samples {
            let (Some(bmin), Some(bmax)) = (p.bounds_min, p.bounds_max) else {
                continue;
            };
            let (c1, c2) = (place_pos(bmin), place_pos(bmax));
            let want_lo = [c1[0].min(c2[0]), c1[1].min(c2[1]), c1[2].min(c2[2])];
            let want_hi = [c1[0].max(c2[0]), c1[1].max(c2[1]), c1[2].max(c2[2])];
            let pos_w = place_pos(p.position);
            let (got_lo, got_hi) = aabb(
                calibration_points
                    .iter()
                    .map(|v| apply_full(conv, p.rotation, p.scale, pos_w, *v)),
            );
            let mut e = 0.0f32;
            for k in 0..3 {
                e += (got_lo[k] - want_lo[k]).abs() + (got_hi[k] - want_hi[k]).abs();
            }
            errs.push(e / 6.0);
        }
        if errs.is_empty() {
            continue;
        }
        errs.sort_by(f32::total_cmp);
        let mean = errs[errs.len() / 4];
        if std::env::var("NAV_DEBUG").is_ok() {
            eprintln!("NAV_DEBUG {conv:?} mean={mean:.2}");
            for (p, calibration_points) in samples {
                let (Some(bmin), Some(bmax)) = (p.bounds_min, p.bounds_max) else {
                    continue;
                };
                let (c1, c2) = (place_pos(bmin), place_pos(bmax));
                let pos_w = place_pos(p.position);
                let (got_lo, got_hi) = aabb(
                    calibration_points
                        .iter()
                        .map(|v| apply_full(conv, p.rotation, p.scale, pos_w, *v)),
                );
                let mut e = 0.0f32;
                for k in 0..3 {
                    e +=
                        (got_lo[k] - c1[k].min(c2[k])).abs() + (got_hi[k] - c1[k].max(c2[k])).abs();
                }
                eprintln!(
                    "  err={:6.2} rot=[{:6.1},{:6.1},{:6.1}] {}",
                    e / 6.0,
                    p.rotation[0],
                    p.rotation[1],
                    p.rotation[2],
                    p.name.rsplit('\\').next().unwrap_or(&p.name)
                );
            }
        }
        if best.is_none_or(|(b, _)| mean < b) {
            best = Some((mean, conv));
        }
    }
    let Some((err, conv)) = best else {
        bail!("nav: no WMO placement had both bounds and geometry — cannot calibrate rotation");
    };
    println!("nav: rotation calibration — {conv:?} (q25 AABB corner error {err:.2} yd)");
    if err > 1.5 {
        bail!(
            "nav: best rotation convention still misses MODF bounds by q25 {err:.2} yd — transform \
             is wrong, refusing to rasterize garbage"
        );
    }
    Ok(Calibration {
        convention: conv,
        q25_error_yards: err,
    })
}

#[derive(Clone)]
pub(crate) struct Placement {
    pub(crate) name: String,
    pub(crate) is_wmo: bool,
    pub(crate) unique_id: u32,
    pub(crate) position: [f32; 3],
    pub(crate) rotation: [f32; 3],
    pub(crate) scale: f32,
    pub(crate) bounds_min: Option<[f32; 3]>,
    pub(crate) bounds_max: Option<[f32; 3]>,
    pub(crate) wmo: Option<WmoPlacement>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct WmoPlacement {
    pub(crate) flags: u16,
    pub(crate) doodad_set: u16,
    pub(crate) name_set: u16,
}

pub(crate) struct TileSource {
    pub(crate) path: String,
    pub(crate) bytes: usize,
    pub(crate) blake3: String,
}

struct NavRow {
    map_id: u32,
    cell_x: u16,
    cell_y: u16,
    base_z: f32,
    walk: Vec<u8>,
    obs: Vec<u8>,
    polygons: Vec<u8>,
}

impl NavRow {
    fn key(&self) -> u64 {
        cell_key(self.map_id, self.cell_x, self.cell_y)
    }

    /// The stored obstruction grid: empty when no cell of it is obstructed.
    fn stored_obs(&self) -> &[u8] {
        if self.obs.iter().all(|&b| b == OBS_NONE) {
            &[]
        } else {
            &self.obs
        }
    }

    fn digest(&self, digest: &mut blake3::Hasher) {
        digest.update(&self.key().to_le_bytes());
        digest.update(&self.base_z.to_le_bytes());
        digest.update(&self.walk);
        digest.update(&(self.stored_obs().len() as u32).to_le_bytes());
        digest.update(self.stored_obs());
        digest.update(&(self.polygons.len() as u32).to_le_bytes());
        digest.update(&self.polygons);
    }

    fn into_row(self) -> (u64, Row) {
        let key = self.key();
        let obs = self.stored_obs().to_vec();
        let row = Row::new()
            .with("key", key)
            .with("base_z", self.base_z)
            .with("walk", self.walk)
            .with("obs", obs);
        let row = if self.polygons.is_empty() {
            row
        } else {
            row.with("polygons", self.polygons)
        };
        (key, row)
    }
}

/// One generation plan per map, rows in key order.
fn plans(rows: Vec<NavRow>, source_identity: &str) -> Vec<Plan> {
    let mut by_map: BTreeMap<u32, Vec<NavRow>> = BTreeMap::new();
    for row in rows {
        by_map.entry(row.map_id).or_default().push(row);
    }
    by_map
        .into_iter()
        .map(|(map_id, mut rows)| {
            rows.sort_by_key(NavRow::key);
            // A query exists for the entire map even in gaps between loaded tiles.
            if rows.iter().any(|row| !row.polygons.is_empty()) {
                for row in &mut rows {
                    if row.polygons.is_empty() {
                        row.polygons.push(1);
                    }
                }
            }
            let mut digest = Plan::digest_start(Kind::Navigation, map_id, source_identity);
            for row in &rows {
                row.digest(&mut digest);
            }
            let rows = rows.into_iter().map(NavRow::into_row).collect();
            Plan::new(
                Kind::Navigation,
                map_id,
                digest,
                source_identity.to_owned(),
                rows,
            )
        })
        .collect()
}

// MCNK hole rows follow world X, matching the first heightmap index.
fn has_hole(holes: u32, quad_x: usize, quad_y: usize) -> bool {
    holes & (1 << ((quad_x / 2) * 4 + quad_y / 2)) != 0
}

/// Steep terrain and terrain holes, except where a raised floor lies over them.
fn terrain_cell(
    cell: &crate::terrain::CellRow,
    raised: Option<&RaisedGround>,
) -> Option<NavCellData> {
    let mut walk = vec![0xFFu8; WALK_BYTES];
    let mut dirty = false;

    for qi in 0..8 {
        for qj in 0..8 {
            let corner = |i: usize, j: usize| cell.heights[i * 17 + j];
            let (a, b, c, d) = (
                corner(qi, qj),
                corner(qi + 1, qj),
                corner(qi, qj + 1),
                corner(qi + 1, qj + 1),
            );
            let rise = a.max(b).max(c).max(d) - a.min(b).min(c).min(d);
            if rise > MAX_QUAD_RISE || has_hole(cell.holes, qi, qj) {
                for ny in qj * 8..(qj + 1) * 8 {
                    for nx in qi * 8..(qi + 1) * 8 {
                        let floor = (ny + 1) * (WALK_DIM + 2) + nx + 1;
                        if raised.is_none_or(|ground| ground[floor].is_none()) {
                            walk_set(&mut walk, nx, ny, false);
                            dirty = true;
                        }
                    }
                }
            }
        }
    }

    let lowest = |heights: &mut dyn Iterator<Item = f32>| heights.fold(f32::MAX, f32::min);
    dirty.then(|| NavCellData {
        base_z: match raised {
            Some(ground) => lowest(&mut ground.iter().flatten().copied()),
            None => lowest(&mut cell.heights.iter().copied()),
        },
        walk,
        obs: vec![OBS_NONE; OBS_BYTES],
    })
}

fn rasterize_cell(
    cell: &crate::terrain::CellRow,
    tris: &[VmapTri],
    raised: Option<&RaisedGround>,
) -> Option<NavRow> {
    let (cx, cy) = (cell.cell_x, cell.cell_y);
    let data = match (
        terrain_cell(cell, raised),
        derive_cell_on(cx, cy, Some(&cell.heights), tris, raised),
    ) {
        (Some(terrain), Some(coverage)) => merge_cells(&terrain, &coverage),
        (Some(terrain), None) => terrain,
        (None, Some(coverage)) => coverage,
        (None, None) => return None,
    };
    Some(NavRow {
        map_id: cell.map_id,
        cell_x: cx,
        cell_y: cy,
        base_z: data.base_z,
        walk: data.walk,
        obs: data.obs,
        polygons: Vec::new(),
    })
}

pub(crate) struct TileScan {
    pub(crate) cells: Vec<crate::terrain::CellRow>,
    pub(crate) placements: Vec<Placement>,
    pub(crate) sources: Vec<TileSource>,
    pub(crate) tiles_read: u32,
}

pub(crate) fn retain_placement(
    placements: &mut Vec<Placement>,
    seen: &mut HashMap<(bool, u32), usize>,
    candidate: Placement,
    source_path: &str,
) -> Result<()> {
    let key = (candidate.is_wmo, candidate.unique_id);
    if let Some(&index) = seen.get(&key) {
        if !placements_match(&placements[index], &candidate) {
            bail!(
                "{source_path} repeats placement {} with conflicting archive data",
                candidate.unique_id
            );
        }
        return Ok(());
    }
    seen.insert(key, placements.len());
    placements.push(candidate);
    Ok(())
}

fn placements_match(first: &Placement, second: &Placement) -> bool {
    first.name == second.name
        && first.is_wmo == second.is_wmo
        && first.unique_id == second.unique_id
        && first.position.map(f32::to_bits) == second.position.map(f32::to_bits)
        && first.rotation.map(f32::to_bits) == second.rotation.map(f32::to_bits)
        && first.scale.to_bits() == second.scale.to_bits()
        && first.bounds_min.map(|values| values.map(f32::to_bits))
            == second.bounds_min.map(|values| values.map(f32::to_bits))
        && first.bounds_max.map(|values| values.map(f32::to_bits))
            == second.bounds_max.map(|values| values.map(f32::to_bits))
        && first.wmo == second.wmo
}

pub(crate) fn adt_placements(
    root: &wow_adt::RootAdt,
) -> impl Iterator<Item = Result<Placement>> + '_ {
    let wmo_offsets = offset_to_index(&root.wmos);
    let model_offsets = offset_to_index(&root.models);
    let buildings = root.wmo_placements.iter().map(move |p| {
        Ok(Placement {
            name: resolve_name(&root.wmos, &wmo_offsets, &root.wmo_indices, p.name_id)?.to_owned(),
            is_wmo: true,
            unique_id: p.unique_id,
            position: p.position,
            rotation: p.rotation,
            scale: 1.0,
            bounds_min: Some(p.extents_min),
            bounds_max: Some(p.extents_max),
            wmo: Some(WmoPlacement {
                flags: p.flags,
                doodad_set: p.doodad_set,
                name_set: p.name_set,
            }),
        })
    });
    buildings.chain(root.doodad_placements.iter().map(move |p| {
        Ok(Placement {
            name: resolve_name(&root.models, &model_offsets, &root.model_indices, p.name_id)?
                .to_owned(),
            is_wmo: false,
            unique_id: p.unique_id,
            position: p.position,
            rotation: p.rotation,
            scale: p.scale as f32 / 1024.0,
            bounds_min: None,
            bounds_max: None,
            wmo: None,
        })
    }))
}

pub(crate) fn scan_tiles(
    chain: &mut PatchChain,
    map_name: &str,
    map_id: u32,
    cell_range: (i32, i32, i32, i32),
) -> Result<TileScan> {
    let (cell_x_min, cell_x_max, cell_y_min, cell_y_max) = cell_range;
    let (tx_min, tx_max) = (cell_x_min / 16, cell_x_max / 16);
    let (ty_min, ty_max) = (cell_y_min / 16, cell_y_max / 16);

    let mut cells: Vec<crate::terrain::CellRow> = Vec::new();
    let mut placements: Vec<Placement> = Vec::new();
    let mut sources = Vec::new();
    let mut seen_ids = HashMap::new();
    let mut tiles_read = 0u32;
    let tiles = crate::terrain::map_tiles(chain, map_name)?;
    for tx in tx_min..=tx_max {
        for ty in ty_min..=ty_max {
            if let Some(tiles) = &tiles {
                let present = tiles
                    .get((tx * 64 + ty) as usize)
                    .context("terrain tile coordinates outside the WDT grid")?;
                if !present {
                    continue;
                }
            }
            let candidates = [
                format!("World\\Maps\\{map_name}\\{map_name}_{ty}_{tx}.adt"),
                format!("World\\Maps\\{map_name}\\{map_name}_{tx}_{ty}.adt"),
            ];
            let mut accepted = None;
            for name in &candidates {
                let Ok(bytes) = chain.read_file(name) else {
                    continue;
                };
                // Empty ADT patch entries remove terrain tiles.
                if bytes.is_empty() {
                    continue;
                }
                let wow_adt::ParsedAdt::Root(root) = wow_adt::parse_adt(&mut Cursor::new(&bytes))
                    .with_context(|| format!("parsing {name}"))?
                else {
                    bail!("{name} is not a root terrain ADT");
                };
                if crate::terrain::tile_matches(&root.mcnk_chunks, tx, ty) {
                    accepted = Some((name.clone(), bytes, root));
                    break;
                }
            }
            let Some((source_path, source_bytes, root)) = accepted else {
                continue;
            };
            tiles_read += 1;
            sources.push(TileSource {
                path: source_path.clone(),
                bytes: source_bytes.len(),
                blake3: blake3::hash(&source_bytes).to_hex().to_string(),
            });
            crate::terrain::collect_cells(
                &root.mcnk_chunks,
                map_id,
                (cell_x_min, cell_x_max, cell_y_min, cell_y_max),
                &mut cells,
            )?;
            for placement in adt_placements(&root) {
                retain_placement(&mut placements, &mut seen_ids, placement?, &source_path)?;
            }
        }
    }
    Ok(TileScan {
        cells,
        placements,
        sources,
        tiles_read,
    })
}

pub(crate) fn placement_overlaps_cells(placement: &Placement, range: (i32, i32, i32, i32)) -> bool {
    let (Some(min), Some(max)) = (placement.bounds_min, placement.bounds_max) else {
        return true;
    };
    if !(0..3).all(|axis| min[axis].is_finite() && max[axis].is_finite() && min[axis] <= max[axis])
    {
        return true;
    }
    let low = place_pos(max);
    let high = place_pos(min);
    let (x_min, x_max, y_min, y_max) = range;
    [(x_min, x_max), (y_min, y_max)]
        .into_iter()
        .enumerate()
        .all(|(axis, (first, last))| {
            let cell_low = PLACE_K - (last + 1) as f32 * CELL_SIZE;
            let cell_high = PLACE_K - first as f32 * CELL_SIZE;
            high[axis] + WALK_MARGIN >= cell_low && low[axis] - WALK_MARGIN <= cell_high
        })
}

pub(crate) fn load_meshes(
    chain: &mut PatchChain,
    placements: &[Placement],
) -> Result<HashMap<String, Mesh>> {
    let mut meshes: HashMap<String, Mesh> = HashMap::new();
    for p in placements {
        if !meshes.contains_key(&p.name) {
            let mesh = load_mesh(chain, p)?;
            meshes.insert(p.name.clone(), mesh);
        }
    }
    Ok(meshes)
}

pub(crate) fn load_instance_mesh(
    chain: &mut PatchChain,
    placement: &Placement,
    skips: &mut InstanceSkips,
) -> Result<Mesh> {
    match placement.wmo {
        Some(wmo) => Ok(Mesh::Wmo(wmo_tris(
            chain,
            &placement.name,
            Some((wmo.doodad_set, skips)),
        )?)),
        None => load_mesh(chain, placement),
    }
}

pub(crate) fn load_mesh(chain: &mut PatchChain, placement: &Placement) -> Result<Mesh> {
    if placement.is_wmo {
        Ok(Mesh::Wmo(wmo_tris(chain, &placement.name, None)?))
    } else {
        Ok(Mesh::M2(m2_tris(chain, &placement.name)?))
    }
}

pub(crate) fn calibrate_from_placements(
    chain: &mut PatchChain,
    placements: &[Placement],
) -> Result<Convention> {
    Ok(calibrate_from_placements_with_evidence(chain, placements)?.convention)
}

pub(crate) fn calibrate_from_placements_with_evidence(
    chain: &mut PatchChain,
    placements: &[Placement],
) -> Result<Calibration> {
    let mut samples: Vec<(&Placement, Vec<[f32; 3]>)> = Vec::new();
    let mut sampled_names: HashSet<&str> = HashSet::new();
    for p in placements
        .iter()
        .filter(|p| p.is_wmo)
        .filter(|p| sampled_names.insert(p.name.as_str()))
        .take(32)
    {
        samples.push((p, wmo_calibration_points(chain, &p.name)?));
    }
    calibration(&samples)
}

pub(crate) fn run(
    data_dir: &str,
    scope: &crate::world_import_scope::WorldImportScope,
    apply: bool,
    shard: &crate::shard::Shard,
) -> Result<()> {
    if scope.bounded_slices.is_empty() {
        println!(
            "nav: scope {} has no bounded map slices; no navigation chunks to import",
            scope.name()
        );
        return Ok(());
    }
    let data_dir = Path::new(data_dir);
    let mut chain = crate::collision::open_geometry_chain(data_dir)?;
    let mmaps = std::env::var_os("VMANGOS_MMAPS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| data_dir.join("mmaps"));
    let mut slice_rows = Vec::with_capacity(scope.bounded_slices.len());
    for slice in &scope.bounded_slices {
        slice_rows.push(rasterize_slice(&mut chain, slice, &mmaps).with_context(|| {
            format!(
                "nav scope {} slice {} (map {})",
                scope.name(),
                slice.name,
                slice.map_id
            )
        })?);
    }
    let rows = dedup_rows(slice_rows);
    let cells = rows.len();
    let plans = plans(rows, &format!("scope={}", scope.name()));
    println!(
        "nav: {cells} unique rows in scope {} → {} map generation(s)",
        scope.name(),
        plans.len()
    );
    require_module(shard, Kind::Navigation)?;
    for plan in &plans {
        if apply {
            crate::geometry_generation::apply(shard, plan)?;
        } else {
            crate::geometry_generation::print_dry_run(shard, plan)?;
        }
    }
    if apply {
        println!("nav: applied.");
    }
    Ok(())
}

fn rasterize_slice(
    chain: &mut PatchChain,
    slice: &crate::world_import_scope::BoundedMapSlice,
    mmaps: &Path,
) -> Result<Vec<NavRow>> {
    let map_id = u32::try_from(slice.map_id).context("bounded slice map id is outside u32")?;
    let map_name = crate::terrain::map_dir(map_id)?;
    let (cell_x_min, cell_x_max, cell_y_min, cell_y_max) =
        crate::terrain::slice_cell_range(Some(slice.bounds), slice.sample, 0.0);
    for c in [cell_x_min, cell_x_max, cell_y_min, cell_y_max] {
        if !(0..1024).contains(&c) {
            bail!("slice cell index {c} outside the map square");
        }
    }

    let scan = scan_tiles(
        chain,
        map_name,
        map_id,
        (cell_x_min, cell_x_max, cell_y_min, cell_y_max),
    )?;
    let (cells, mut placements) = (scan.cells, scan.placements);
    if cells.is_empty() {
        bail!("no MCNK cells intersected the slice");
    }
    println!(
        "nav: {} tile(s), {} cells, {} unique placements ({} WMO)",
        scan.tiles_read,
        cells.len(),
        placements.len(),
        placements.iter().filter(|p| p.is_wmo).count()
    );

    let conv = calibrate_from_placements(chain, &placements)?;
    placements.retain(|placement| {
        placement_overlaps_cells(placement, (cell_x_min, cell_x_max, cell_y_min, cell_y_max))
    });

    let meshes = load_meshes(chain, &placements)?;
    let mesh_tris: usize = meshes.values().map(Mesh::len).sum();
    println!(
        "nav: {} unique models, {mesh_tris} local tris",
        meshes.len()
    );

    let mut world_tris: Vec<VmapTri> = Vec::new();
    for p in &placements {
        let pos_w = place_pos(p.position);
        let transform =
            |t: &Tri| -> Tri { t.map(|v| apply_full(conv, p.rotation, p.scale, pos_w, v)) };
        match &meshes[&p.name] {
            Mesh::Wmo(rows) => world_tris.extend(rows.iter().map(|w| VmapTri {
                verts: transform(&w.tri),
                class: match w.liquid {
                    Some(magma) => TriClass::Liquid {
                        group_id: w.group_id,
                        magma,
                    },
                    None => TriClass::Wmo {
                        group_id: w.group_id,
                        mogp_flags: w.mogp_flags,
                    },
                },
            })),
            Mesh::M2(rows) => world_tris.extend(rows.iter().map(|t| VmapTri {
                verts: transform(t),
                class: TriClass::M2,
            })),
        }
    }
    let mut by_cell: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, t) in world_tris.iter().enumerate() {
        // Include WALK_MARGIN so inset geometry reaches neighboring terrain cells.
        let (lo, hi) = aabb(t.verts.iter().copied());
        let (Some(cx0), Some(cx1), Some(cy0), Some(cy1)) = (
            cell_index(hi[0] + WALK_MARGIN),
            cell_index(lo[0] - WALK_MARGIN),
            cell_index(hi[1] + WALK_MARGIN),
            cell_index(lo[1] - WALK_MARGIN),
        ) else {
            continue;
        };
        for cx in cx0..=cx1 {
            for cy in cy0..=cy1 {
                by_cell.entry(cell_key(map_id, cx, cy)).or_default().push(i);
            }
        }
    }

    let cell_tris = |cell: &crate::terrain::CellRow| -> Vec<VmapTri> {
        by_cell
            .get(&cell_key(map_id, cell.cell_x, cell.cell_y))
            .map_or_else(Vec::new, |tris| {
                tris.iter().map(|&i| world_tris[i]).collect()
            })
    };
    let high_floors = cells
        .iter()
        .filter_map(|cell| {
            let (cx, cy) = (cell.cell_x, cell.cell_y);
            Some((
                (cx, cy),
                high_floors(cx, cy, &cell.heights, &cell_tris(cell))?,
            ))
        })
        .collect();
    let raised = raised_grounds(high_floors);
    let mut rows: Vec<NavRow> = Vec::new();
    for cell in &cells {
        let raised = raised.get(&(cell.cell_x, cell.cell_y));
        if let Some(row) = rasterize_cell(cell, &cell_tris(cell), raised) {
            rows.push(row);
        }
    }
    println!(
        "nav: {} cells rasterized → {} rows with content ({} skipped all-clear)",
        cells.len(),
        rows.len(),
        cells.len() - rows.len()
    );

    if let Ok(spec) = std::env::var("NAV_ASCII") {
        let v: Vec<f32> = spec
            .split(',')
            .filter_map(|s| s.trim().parse().ok())
            .collect();
        if v.len() == 4 {
            let (x0, x1, y0, y1) = (
                v[0].min(v[1]),
                v[0].max(v[1]),
                v[2].min(v[3]),
                v[2].max(v[3]),
            );
            let step = 1.0f32;
            let mut y = y1;
            while y >= y0 {
                let mut line = String::new();
                let mut x = x1;
                while x >= x0 {
                    let ch = match (cell_index(x), cell_index(y)) {
                        (Some(cx), Some(cy)) => {
                            match rows.iter().find(|r| r.cell_x == cx && r.cell_y == cy) {
                                None => ' ',
                                Some(r) => {
                                    match (sub_index(x, cx, WALK_DIM), sub_index(y, cy, WALK_DIM)) {
                                        (Some(nx), Some(ny)) => {
                                            if lyracore_shared::nav::walk_get(&r.walk, nx, ny) {
                                                '.'
                                            } else {
                                                '#'
                                            }
                                        }
                                        _ => '?',
                                    }
                                }
                            }
                        }
                        _ => '?',
                    };
                    line.push(ch);
                    x -= step;
                }
                println!("{y:7.1} {line}");
                y -= step;
            }
        }
    }

    {
        let (ccx, ccy) = (slice.sample.0 as f32, slice.sample.1 as f32);
        let (cx, cy) = (
            cell_index(ccx).context("--center off map")?,
            cell_index(ccy).context("--center off map")?,
        );
        let walkable = match rows.iter().find(|r| r.cell_x == cx && r.cell_y == cy) {
            None => true,
            Some(r) => {
                let (nx, ny) = (
                    sub_index(ccx, cx, WALK_DIM).context("--center sub-index")?,
                    sub_index(ccy, cy, WALK_DIM).context("--center sub-index")?,
                );
                lyracore_shared::nav::walk_get(&r.walk, nx, ny)
            }
        };
        println!(
            "nav: slice {} map {map_id} self-check — sample walkable = {walkable}",
            slice.name
        );
        if !walkable {
            bail!("nav self-check failed: sample rasterized UNwalkable");
        }
    }

    mmap::attach(
        mmaps,
        map_id,
        (cell_x_min, cell_x_max, cell_y_min, cell_y_max),
        &mut rows,
    )?;
    Ok(rows)
}

fn dedup_rows(slice_rows: Vec<Vec<NavRow>>) -> Vec<NavRow> {
    let mut rows = BTreeMap::new();
    for row in slice_rows.into_iter().flatten() {
        rows.entry(cell_key(row.map_id, row.cell_x, row.cell_y))
            .or_insert(row);
    }
    rows.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::nav::{obs_top, sub_center, walk_get};
    use lyracore_shared::terrain::cell_index;

    fn scan_test_adt(bytes: Vec<u8>) -> Result<TileScan> {
        let path = std::env::temp_dir().join(format!(
            "lyracore-nav-adt-{}-{}.mpq",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        wow_mpq::ArchiveBuilder::new()
            .add_file_data(bytes, "World\\Maps\\Azeroth\\Azeroth_32_32.adt")
            .build(&path)
            .unwrap();
        let mut chain = PatchChain::new();
        chain.add_archive(&path, 0).unwrap();
        let result = scan_tiles(&mut chain, "Azeroth", 0, (512, 513, 512, 513));
        drop(chain);
        std::fs::remove_file(path).unwrap();
        result
    }

    #[test]
    fn empty_adt_is_an_absent_navigation_tile() {
        let scan = scan_test_adt(vec![]).unwrap();
        assert_eq!(scan.tiles_read, 0);
        assert!(scan.cells.is_empty());
        assert!(scan.placements.is_empty());
        assert!(scan.sources.is_empty());
    }

    #[test]
    fn malformed_nonempty_adt_still_fails_navigation_import() {
        let error = scan_test_adt(vec![1, 2, 3]).err().unwrap();
        assert!(format!("{error:#}").contains("parsing World"), "{error:#}");
    }

    fn wmo_tri(v: Tri) -> VmapTri {
        VmapTri {
            verts: v,
            class: TriClass::Wmo {
                group_id: 0,
                mogp_flags: 0,
            },
        }
    }

    fn flat_cell() -> crate::terrain::CellRow {
        crate::terrain::CellRow {
            map_id: 0,
            cell_x: cell_index(-8913.0).unwrap(),
            cell_y: cell_index(-184.0).unwrap(),
            liquid_level: 0.0,
            has_liquid: false,
            holes: 0,
            area_id: 0,
            heights: vec![80.0; 145],
            deep_water_tiles: 0,
            liquid_samples: vec![],
            magma_tiles: 0,
        }
    }

    fn test_placement(is_wmo: bool) -> Placement {
        Placement {
            name: if is_wmo { "route.wmo" } else { "route.m2" }.to_owned(),
            is_wmo,
            unique_id: 77,
            position: [1.0, 2.0, 3.0],
            rotation: [4.0, 5.0, 6.0],
            scale: 1.0,
            bounds_min: is_wmo.then_some([0.0, 1.0, 2.0]),
            bounds_max: is_wmo.then_some([3.0, 4.0, 5.0]),
            wmo: is_wmo.then_some(WmoPlacement {
                flags: 0,
                doodad_set: 1,
                name_set: 2,
            }),
        }
    }

    #[test]
    fn bounded_mesh_selection_excludes_neighboring_wmos_but_keeps_border_geometry() {
        let range = (450, 451, 460, 461);
        let mut placement = test_placement(true);
        let origin = PLACE_K - 462.0 * CELL_SIZE;
        placement.bounds_min = Some([PLACE_K - origin + 10.0, 0.0, 450.0 * CELL_SIZE]);
        placement.bounds_max = Some([PLACE_K - origin + 20.0, 10.0, 451.0 * CELL_SIZE]);
        assert!(!placement_overlaps_cells(&placement, range));

        placement.bounds_min.as_mut().unwrap()[0] = PLACE_K - origin + WALK_MARGIN / 2.0;
        assert!(placement_overlaps_cells(&placement, range));
        placement.bounds_min.as_mut().unwrap()[0] = 460.0 * CELL_SIZE;
        assert!(placement_overlaps_cells(&placement, range));
        assert!(placement_overlaps_cells(&test_placement(false), range));
    }

    #[test]
    fn calibration_uses_authored_bounds_when_movt_does_not_fill_their_corners() {
        let expected = Convention {
            shuffle: false,
            sign: 1.0,
            offset_deg: 180.0,
        };
        let authored = mohd_calibration_points(
            [-242.05612, -172.29312, -52.13956],
            [311.44223, 162.8655, 57.554893],
        )
        .expect("retained MOHD bounds");
        let mut placement = test_placement(true);
        placement.position = [17718.262, 29.849575, 17223.072];
        placement.rotation = [0.0, -91.0, 0.0];
        placement.bounds_min = Some([17404.025, -22.289986, 17045.37]);
        placement.bounds_max = Some([17963.29, 87.404465, 17390.137]);

        let selected = calibration(&[(&placement, authored)]).expect("authored bounds fit");
        assert_eq!(selected.convention, expected);
        assert!(selected.q25_error_yards < 0.002);
    }

    #[test]
    fn a_model_that_leans_by_30_degrees_fits_its_authored_bounds() {
        let authored = mohd_calibration_points([-1.0, -2.0, 0.0], [1.0, 2.0, 10.0]).unwrap();
        let mut placement = test_placement(true);
        placement.position = [PLACE_K, 0.0, PLACE_K];
        placement.rotation = [0.0, 0.0, 30.0];
        // y = 2 cos 30 + 10 sin 30 on one side and 2 cos 30 on the other; z = -2 sin 30 up to
        // 2 sin 30 + 10 cos 30.
        placement.bounds_min = Some([PLACE_K - 1.732, -1.0, PLACE_K - 1.0]);
        placement.bounds_max = Some([PLACE_K + 6.732, 9.660, PLACE_K + 1.0]);

        let selected = calibration(&[(&placement, authored)]).unwrap();
        assert!(selected.q25_error_yards < 0.01);
    }

    #[test]
    fn calibration_refuses_malformed_mohd_bounds() {
        assert_eq!(
            mohd_calibration_points([f32::NAN, 0.0, 0.0], [1.0; 3])
                .unwrap_err()
                .to_string(),
            "WMO MOHD bounds are not finite"
        );
        assert_eq!(
            mohd_calibration_points([2.0, 0.0, 0.0], [1.0; 3])
                .unwrap_err()
                .to_string(),
            "WMO MOHD bounds are not ordered"
        );
    }

    #[test]
    fn repeated_placements_must_match_before_deduplication() {
        let first = test_placement(true);
        let mut placements = Vec::new();
        let mut seen = HashMap::new();
        retain_placement(&mut placements, &mut seen, first.clone(), "first.adt").unwrap();
        retain_placement(&mut placements, &mut seen, first, "second.adt").unwrap();
        assert_eq!(
            placements.len(),
            1,
            "an identical repeat stays deduplicated"
        );

        let mut conflicting_wmo = test_placement(true);
        conflicting_wmo.wmo.as_mut().unwrap().doodad_set = 3;
        let error = retain_placement(&mut placements, &mut seen, conflicting_wmo, "second.adt")
            .unwrap_err();
        assert!(error.to_string().contains("conflicting archive data"));
        assert_eq!(placements[0].wmo.unwrap().doodad_set, 1);

        let first = test_placement(false);
        let mut placements = Vec::new();
        let mut seen = HashMap::new();
        retain_placement(&mut placements, &mut seen, first, "first.adt").unwrap();
        let mut conflicting_m2 = test_placement(false);
        conflicting_m2.scale = 2.0;
        let error =
            retain_placement(&mut placements, &mut seen, conflicting_m2, "second.adt").unwrap_err();
        assert!(error.to_string().contains("conflicting archive data"));
    }

    #[test]
    fn each_map_plans_one_generation_in_key_order_with_an_empty_obstruction_grid_when_clear() {
        let row = |map_id, cell_x, obstructed: bool| NavRow {
            map_id,
            cell_x,
            cell_y: 20,
            base_z: 1.5,
            polygons: Vec::new(),
            walk: vec![0xFF; WALK_BYTES],
            obs: vec![if obstructed { 7 } else { OBS_NONE }; OBS_BYTES],
        };
        let plans = plans(
            vec![row(1, 10, false), row(0, 12, true), row(0, 11, false)],
            "scope=test",
        );
        assert_eq!(
            plans.iter().map(|plan| plan.map_id).collect::<Vec<_>>(),
            vec![0, 1]
        );
        let map0 = &plans[0];
        assert_eq!(
            map0.rows.iter().map(|(key, _)| *key).collect::<Vec<_>>(),
            vec![cell_key(0, 11, 20), cell_key(0, 12, 20)]
        );
        let obs = |at: usize| map0.rows[at].1.get("obs").cloned();
        assert_eq!(obs(0), Some(crate::load::Value::Bytes(Vec::new())));
        assert_eq!(obs(1), Some(crate::load::Value::Bytes(vec![7; OBS_BYTES])));
        let again = plans_of(vec![row(0, 11, false), row(0, 12, true)]);
        assert_eq!(
            again, map0.generation_id,
            "the same rows derive the same generation"
        );
        let changed = plans_of(vec![row(0, 11, true), row(0, 12, true)]);
        assert_ne!(changed, map0.generation_id);
    }

    fn plans_of(rows: Vec<NavRow>) -> u64 {
        plans(rows, "scope=test")[0].generation_id
    }

    #[test]
    fn dedup_rows_keeps_the_union_across_maps_and_overlaps() {
        let row = |map_id, cell_x, cell_y| NavRow {
            map_id,
            cell_x,
            cell_y,
            base_z: 0.0,
            polygons: Vec::new(),
            walk: vec![0xFF; WALK_BYTES],
            obs: vec![OBS_NONE; OBS_BYTES],
        };

        let rows = dedup_rows(vec![
            vec![row(0, 10, 20), row(0, 11, 20)],
            vec![row(0, 11, 20), row(0, 12, 20)],
            vec![row(1, 10, 20)],
        ]);

        assert_eq!(rows.len(), 4);
        assert!(rows
            .iter()
            .any(|row| (row.map_id, row.cell_x, row.cell_y) == (0, 10, 20)));
        assert!(rows
            .iter()
            .any(|row| (row.map_id, row.cell_x, row.cell_y) == (0, 11, 20)));
        assert!(rows
            .iter()
            .any(|row| (row.map_id, row.cell_x, row.cell_y) == (0, 12, 20)));
        assert!(rows
            .iter()
            .any(|row| (row.map_id, row.cell_x, row.cell_y) == (1, 10, 20)));
    }

    #[test]
    fn walk_grid_insets_by_the_agent_radius_but_obs_does_not() {
        let cell = flat_cell();
        let (cx, cy) = (cell.cell_x, cell.cell_y);
        let wall_x = sub_center(cx, 32, WALK_DIM);
        let (y0, y1) = (sub_center(cy, 60, WALK_DIM), sub_center(cy, 3, WALK_DIM));
        let wall = wmo_tri([[wall_x, y0, 79.0], [wall_x, y1, 79.0], [wall_x, y0, 92.0]]);
        let row = rasterize_cell(&cell, &[wall], None).expect("a wall dirties the cell");
        assert!(!walk_get(&row.walk, 32, 32));
        assert!(!walk_get(&row.walk, 31, 32));
        assert!(!walk_get(&row.walk, 33, 32));
        assert!(walk_get(&row.walk, 30, 32));
        assert!(walk_get(&row.walk, 34, 32));
        assert!(obs_top(&row.obs, row.base_z, 16, 16).is_some());
        assert!(obs_top(&row.obs, row.base_z, 15, 16).is_none());
        assert!(obs_top(&row.obs, row.base_z, 17, 16).is_none());
    }

    #[test]
    fn an_asymmetric_terrain_hole_uses_world_coordinate_axes() {
        let mut cell = flat_cell();
        cell.holes = 0x0010;
        let row = rasterize_cell(&cell, &[], None).unwrap();
        assert!(!walk_get(&row.walk, 24, 8));
        assert!(walk_get(&row.walk, 8, 24));
    }

    #[test]
    fn a_terrain_hole_blocks_beside_a_raised_floor_but_not_under_it() {
        let mut cell = flat_cell();
        cell.holes = 1;
        let z = cell.heights[0] + 200.0;
        let ground: RaisedGround = (0..66 * 66)
            .map(|node| (node % 66 <= 8).then_some(z))
            .collect();
        let far_away = wmo_tri([[0.0, 0.0, z], [1.0, 0.0, z], [0.0, 1.0, z]]);
        let row = rasterize_cell(&cell, &[far_away], Some(&ground)).expect("the hole blocks");
        assert!(walk_get(&row.walk, 4, 4), "a floor covers this part");
        assert!(!walk_get(&row.walk, 12, 4), "nothing covers this part");
        assert!(row.base_z >= z, "obstruction tops start at the floor");
    }

    #[test]
    fn a_row_carries_both_the_terrain_blockers_and_the_geometry_ones() {
        let mut cell = flat_cell();
        cell.holes = 1;
        assert!(
            rasterize_cell(&cell, &[], None).is_some(),
            "a hole dirties the cell"
        );

        let (cx, cy) = (cell.cell_x, cell.cell_y);
        let wall_x = sub_center(cx, 40, WALK_DIM);
        let (y0, y1) = (sub_center(cy, 60, WALK_DIM), sub_center(cy, 30, WALK_DIM));
        let wall = wmo_tri([[wall_x, y0, 79.0], [wall_x, y1, 79.0], [wall_x, y0, 92.0]]);
        let row = rasterize_cell(&cell, &[wall], None).expect("hole + wall");
        assert!(!walk_get(&row.walk, 8, 8), "the hole survives the merge");
        assert!(!walk_get(&row.walk, 40, 40), "the wall survives the merge");
        assert!(walk_get(&row.walk, 20, 40), "clear ground stays walkable");
        assert!(obs_top(&row.obs, row.base_z, 20, 20).is_some());
    }
}
