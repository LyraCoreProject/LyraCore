use anyhow::{bail, Context, Result};
use lyracore_shared::terrain::cell_index;
use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::Path;
use wow_mpq::PatchChain;

pub(crate) fn add_client_archive(
    chain: &mut PatchChain,
    path: &Path,
    priority: i32,
) -> Result<bool> {
    if !path
        .try_exists()
        .map_err(|e| archive_error(path, e.into()))?
    {
        return Ok(false);
    }
    chain
        .add_archive(path, priority)
        .map_err(|e| archive_error(path, e.into()))?;
    Ok(true)
}

fn archive_error(path: &Path, error: anyhow::Error) -> anyhow::Error {
    let denied = error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
    });
    let advice = if denied {
        "read permission denied. Point --client-data at a readable client folder. For an optional patch, use a folder view without it"
    } else {
        "archive is unreadable or damaged. Use an intact client copy"
    };
    error.context(format!(
        "cannot open client archive {}: {advice}",
        path.display()
    ))
}

pub(crate) fn open_geometry_chain(data_dir: &Path) -> Result<PatchChain> {
    let mut chain = PatchChain::new();
    let mut found = 0u32;
    for (name, prio) in [
        ("terrain.MPQ", 0i32),
        ("model.MPQ", 0),
        ("wmo.MPQ", 0),
        ("base.MPQ", 0),
        ("patch.MPQ", 100),
        ("patch-2.MPQ", 200),
        ("patch-3.MPQ", 300),
    ] {
        let path = data_dir.join(name);
        if add_client_archive(&mut chain, &path, prio)? {
            found += 1;
        }
    }
    if found == 0 {
        bail!(
            "no MPQs in {} (point --dump-collision at the client's Data/ dir)",
            data_dir.display()
        );
    }
    Ok(chain)
}

// Names are NUL-separated; MMID and MWID store byte offsets, while placements index that list.
pub(crate) fn offset_to_index(names: &[String]) -> BTreeMap<u32, usize> {
    let mut map = BTreeMap::new();
    let mut off = 0u32;
    for (i, n) in names.iter().enumerate() {
        map.insert(off, i);
        off += n.len() as u32 + 1;
    }
    map
}

pub(crate) fn resolve_name<'a>(
    names: &'a [String],
    offsets: &BTreeMap<u32, usize>,
    indices: &[u32],
    name_id: u32,
) -> Result<&'a str> {
    let off = *indices
        .get(name_id as usize)
        .with_context(|| format!("name_id {name_id} out of range ({} indices)", indices.len()))?;
    let idx = *offsets
        .get(&off)
        .with_context(|| format!("MMID/MWID offset {off} doesn't start a name"))?;
    Ok(&names[idx])
}

pub(crate) fn parse_wmo_group(bytes: &[u8], name: &str) -> Result<wow_wmo::group_parser::WmoGroup> {
    let parsed = wow_wmo::parse_wmo(&mut Cursor::new(bytes));
    let parsed = match parsed {
        Ok(group) => group,
        Err(error) => {
            let Some(repaired) = without_truncated_vertex_colors(bytes)? else {
                return Err(error.into());
            };
            eprintln!(
                "collision: WARN {name} has truncated vertex colors; collision chunks retained"
            );
            wow_wmo::parse_wmo(&mut Cursor::new(&repaired))?
        }
    };
    match parsed {
        wow_wmo::ParsedWmo::Group(group) => Ok(group),
        wow_wmo::ParsedWmo::Root(_) => bail!("{name} parsed as a root file, expected group"),
    }
}

fn without_truncated_vertex_colors(bytes: &[u8]) -> Result<Option<Vec<u8>>> {
    let mut offset = 0;
    while let Some(header) = bytes.get(offset..).and_then(|tail| tail.get(..8)) {
        let size = u32::from_le_bytes(header[4..8].try_into()?) as usize;
        let payload = offset + 8;
        let end = payload
            .checked_add(size)
            .context("WMO chunk size overflow")?;
        if &header[..4] == b"PGOM" {
            let mut nested = payload + 68;
            if nested > bytes.len() {
                return Ok(None);
            }
            while let Some(header) = bytes.get(nested..).and_then(|tail| tail.get(..8)) {
                let size = u32::from_le_bytes(header[4..8].try_into()?) as usize;
                let nested_end = nested
                    .checked_add(8)
                    .and_then(|start| start.checked_add(size))
                    .context("WMO nested chunk size overflow")?;
                if nested_end > bytes.len() {
                    // Only a terminal rendering chunk may be omitted; preserve all geometry bytes.
                    if &header[..4] != b"VCOM" || !size.is_multiple_of(4) || nested_end != end {
                        return Ok(None);
                    }
                    let mut repaired = bytes[..nested].to_vec();
                    let size = u32::try_from(nested - payload)?;
                    repaired[offset + 4..offset + 8].copy_from_slice(&size.to_le_bytes());
                    return Ok(Some(repaired));
                }
                nested = nested_end;
                if nested >= end {
                    break;
                }
            }
            return Ok(None);
        }
        if end > bytes.len() {
            return Ok(None);
        }
        offset = end;
    }
    Ok(None)
}

struct WmoStats {
    groups: u32,
    tris: usize,
    collision_only_tris: usize, // MOPY material_id 0xFF marks invisible collision geometry.
    detail_tris: usize,         // MOPY flag 0x04 marks detail triangles.
}

fn read_wmo(chain: &mut PatchChain, name: &str) -> Result<WmoStats> {
    let root_bytes = chain
        .read_file(name)
        .with_context(|| format!("reading WMO root {name}"))?;
    let wow_wmo::ParsedWmo::Root(root) = wow_wmo::parse_wmo(&mut Cursor::new(&root_bytes))
        .with_context(|| format!("parsing WMO root {name}"))?
    else {
        bail!("{name} parsed as a group file, expected root");
    };
    let stem = name.strip_suffix(".wmo").unwrap_or(name);
    let mut stats = WmoStats {
        groups: root.n_groups,
        tris: 0,
        collision_only_tris: 0,
        detail_tris: 0,
    };
    for g in 0..root.n_groups {
        let gname = format!("{stem}_{g:03}.wmo");
        let bytes = chain
            .read_file(&gname)
            .with_context(|| format!("reading WMO group {gname}"))?;
        let group = parse_wmo_group(&bytes, &gname)
            .with_context(|| format!("parsing WMO group {gname}"))?;
        stats.tris += group.vertex_indices.len() / 3;
        for m in &group.material_info {
            if m.material_id == 0xFF {
                stats.collision_only_tris += 1;
            }
            if m.flags & 0x04 != 0 {
                stats.detail_tris += 1;
            }
        }
    }
    Ok(stats)
}

// Vanilla names use .mdx or .mdl, but the archives store .m2.
fn read_m2_bounding_tris(chain: &mut PatchChain, name: &str) -> Result<u32> {
    Ok(crate::nav::m2_tris(chain, name)?.len() as u32)
}

pub(crate) fn run(data_dir: &str, map: i64, center: (f64, f64, f64)) -> Result<()> {
    let data_dir = Path::new(data_dir);
    let mut chain = open_geometry_chain(data_dir)?;
    let map_name = crate::terrain::map_dir(map as u32)?;

    let (cx, cy) = (center.0 as f32, center.1 as f32);
    let (Some(cell_x), Some(cell_y)) = (cell_index(cx), cell_index(cy)) else {
        bail!("--center ({cx},{cy}) outside the map square");
    };
    let (tx, ty) = (cell_x as i32 / 16, cell_y as i32 / 16);

    let candidates = [
        format!("World\\Maps\\{map_name}\\{map_name}_{ty}_{tx}.adt"),
        format!("World\\Maps\\{map_name}\\{map_name}_{tx}_{ty}.adt"),
    ];
    let mut accepted = None;
    for name in &candidates {
        let Ok(bytes) = chain.read_file(name) else {
            continue;
        };
        let wow_adt::ParsedAdt::Root(root) = wow_adt::parse_adt(&mut Cursor::new(&bytes))
            .with_context(|| format!("parsing {name}"))?
        else {
            bail!("{name} is not a root terrain ADT");
        };
        if crate::terrain::tile_matches(&root.mcnk_chunks, tx, ty) {
            accepted = Some((root, name.clone()));
            break;
        }
    }
    let Some((root, tile_name)) = accepted else {
        bail!("no ADT tile ({tx},{ty}) found for --center ({cx},{cy}) on map {map_name}");
    };

    println!(
        "collision spike: {tile_name} — {} WMO placement(s), {} doodad placement(s)",
        root.wmo_placements.len(),
        root.doodad_placements.len()
    );

    let wmo_offsets = offset_to_index(&root.wmos);
    let mut wmo_total_tris = 0usize;
    let mut seen: BTreeMap<String, WmoStats> = BTreeMap::new();
    for p in &root.wmo_placements {
        let name =
            resolve_name(&root.wmos, &wmo_offsets, &root.wmo_indices, p.name_id)?.to_string();
        if !seen.contains_key(&name) {
            let stats = read_wmo(&mut chain, &name)?;
            seen.insert(name.clone(), stats);
        }
        let s = &seen[&name];
        println!(
            "  WMO  {name}  pos=({:.1},{:.1},{:.1})  groups={} tris={} collision_only={} detail={}",
            p.position[0],
            p.position[1],
            p.position[2],
            s.groups,
            s.tris,
            s.collision_only_tris,
            s.detail_tris
        );
        wmo_total_tris += s.tris;
    }

    let m2_offsets = offset_to_index(&root.models);
    let mut m2_total_tris = 0u32;
    let mut m2_seen: BTreeMap<String, Option<u32>> = BTreeMap::new();
    let mut m2_zero = 0u32;
    for p in &root.doodad_placements {
        let name =
            resolve_name(&root.models, &m2_offsets, &root.model_indices, p.name_id)?.to_string();
        let tris = *m2_seen
            .entry(name.clone())
            .or_insert_with(|| read_m2_bounding_tris(&mut chain, &name).ok());
        match tris {
            Some(0) | None => m2_zero += 1,
            Some(t) => m2_total_tris += t,
        }
    }
    for (name, tris) in &m2_seen {
        match tris {
            Some(t) => println!("  M2   {name}  bounding_tris={t}"),
            None => println!("  M2   {name}  PARSE FAILED"),
        }
    }
    let m2_failed = m2_seen.values().filter(|t| t.is_none()).count();

    println!(
        "totals: {} unique WMO ({wmo_total_tris} placed tris), {} unique M2 across {} placements \
         ({m2_total_tris} placed bounding tris, {m2_zero} placements tri-less/unparsed, \
         {m2_failed} unique M2 PARSE FAILURES)",
        seen.len(),
        m2_seen.len(),
        root.doodad_placements.len()
    );
    if seen.values().all(|s| s.tris == 0) && !seen.is_empty() {
        bail!("every WMO parsed to zero triangles — group-file read path is broken, spike FAILS");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unusable_archive_names_the_file_and_explains_recovery() {
        let path = std::env::temp_dir().join(format!("unreadable-{}.MPQ", std::process::id()));
        std::fs::File::create_new(&path).unwrap();
        let error = add_client_archive(&mut PatchChain::new(), &path, 100).unwrap_err();
        std::fs::remove_file(&path).unwrap();
        let message = error.to_string();
        assert!(message.contains(&path.display().to_string()));
        assert!(message.contains("unreadable or damaged"));
        assert!(message.contains("intact client copy"));
        assert!(!message.contains("permission"));
    }

    #[test]
    fn permission_denied_suggests_a_readable_client_folder() {
        let path = Path::new("Data/patch.MPQ");
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let error = archive_error(path, wow_mpq::Error::Io(denied).into());
        let message = error.to_string();
        assert!(message.contains("Data/patch.MPQ"));
        assert!(message.contains("permission denied"));
        assert!(message.contains("--client-data"));
        assert!(message.contains("folder view without"));
        assert!(!message.contains("damaged"));
    }

    fn group_with_truncated_tail(colors: bool) -> Vec<u8> {
        fn chunk(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
            let mut bytes = id.to_vec();
            bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            bytes.extend_from_slice(payload);
            bytes
        }
        let mut group = vec![0; 68];
        group.extend(chunk(b"YPOM", &[8, 0]));
        group.extend(chunk(b"IVOM", &[0, 0, 1, 0, 2, 0]));
        let vertices: Vec<u8> = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        group.extend(chunk(b"TVOM", &vertices));
        if colors {
            group.extend(chunk(b"VCOM", &[0; 12]));
        }
        let mut bytes = chunk(b"REVM", &17u32.to_le_bytes());
        bytes.extend(chunk(b"PGOM", &group));
        bytes.pop();
        bytes
    }

    #[test]
    fn truncated_rendering_colors_preserve_complete_collision_geometry() {
        let bytes = group_with_truncated_tail(true);
        assert_eq!(
            wow_wmo::parse_wmo(&mut Cursor::new(&bytes))
                .unwrap_err()
                .to_string(),
            "Invalid format: Failed to parse group: failed to fill whole buffer"
        );
        let group = parse_wmo_group(&bytes, "synthetic.wmo").unwrap();
        assert_eq!(group.vertex_indices, [0, 1, 2]);
        assert_eq!(group.vertex_positions.len(), 3);
        assert_eq!(group.vertex_positions[1].x, 1.0);
        assert_eq!(group.material_info[0].flags, 8);
        assert!(group.vertex_colors.is_empty());
    }

    #[test]
    fn truncated_collision_vertices_remain_an_error() {
        let error =
            parse_wmo_group(&group_with_truncated_tail(false), "synthetic.wmo").unwrap_err();
        assert_eq!(
            error.to_string(),
            "Invalid format: Failed to parse group: failed to fill whole buffer"
        );
    }
}
