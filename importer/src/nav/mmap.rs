//! vmangos d9173eca MmapTileHeader and Detour v7 (64-bit references).
use super::*;
use lyracore_shared::nav::polygon::{Point, Polygon};

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn vertex(data: &[u8], i: usize) -> Result<Point> {
    let p = data.chunks_exact(12).nth(i).context("missing vertex")?;
    let xyz = [8, 0, 4].map(|offset| f32::from_bits(word(p, offset)));
    anyhow::ensure!(xyz.iter().all(|v| v.is_finite()), "invalid vertex");
    Ok(xyz)
}

fn section<'a>(data: &mut &'a [u8], count: u32, stride: usize) -> Result<&'a [u8]> {
    let len = (count as usize)
        .checked_mul(stride)
        .context("section overflow")?;
    let (part, rest) = data.split_at_checked(len).context("short Detour section")?;
    *data = rest;
    Ok(part)
}

struct Surface {
    poly: Polygon,
    steep: bool,
}

fn polygons(bytes: &[u8], tile: u32, deck: bool) -> Result<Vec<Surface>> {
    anyhow::ensure!(
        bytes.len() >= 120
            && word(bytes, 0) == 0x4d4d4150
            && word(bytes, 4) == 7
            && word(bytes, 8) == 6
            && word(bytes, 12) as usize == bytes.len() - 20,
        "invalid mmap header"
    );
    let h = &bytes[20..120];
    anyhow::ensure!(
        word(h, 0) == 0x444e4156 && word(h, 4) == 7,
        "invalid Detour header"
    );
    let climb = f32::from_bits(word(h, 68));
    let mut data = &bytes[120..];
    let verts = section(&mut data, word(h, 28), 12)?;
    let polys = section(&mut data, word(h, 24), 32)?;
    section(&mut data, word(h, 32), 16)?;
    let meshes = section(&mut data, word(h, 36), 12)?;
    let extra = section(&mut data, word(h, 40), 12)?;
    let tris = section(&mut data, word(h, 44), 4)?;
    let mut out = Vec::new();
    for (i, p) in polys.chunks_exact(32).enumerate() {
        let short = |offset: usize| u16::from_le_bytes([p[offset], p[offset + 1]]);
        // Scripted movement may use steep ground. Model tiles instead store
        // Recast's RC_WALKABLE_AREA (63) directly as the polygon flags.
        let flags = short(28);
        let walkable = if deck { flags != 0 } else { flags & 15 != 0 };
        if p[31] >> 6 != 0 || !walkable {
            continue;
        }
        let n = usize::from(p[30]);
        anyhow::ensure!((3..=6).contains(&n) && i < 65535, "invalid polygon");
        let m = meshes
            .chunks_exact(12)
            .nth(i)
            .context("missing detail mesh")?;
        let base = word(m, 0) as usize;
        let first = word(m, 4) as usize;
        let poly = Polygon {
            id: tile << 16 | (i as u32 + 1),
            climb,
            vertices: (0..n)
                .map(|j| vertex(verts, short(4 + j * 2) as usize))
                .collect::<Result<_>>()?,
            neighbours: (0..n).map(|j| short(16 + j * 2)).collect(),
            detail: (0..usize::from(m[8]))
                .map(|j| vertex(extra, base + j))
                .collect::<Result<_>>()?,
            triangles: (0..usize::from(m[9]))
                .map(|j| {
                    let tri = tris
                        .chunks_exact(4)
                        .nth(first + j)
                        .context("missing triangle")?;
                    anyhow::ensure!(
                        tri[..3]
                            .iter()
                            .all(|&v| usize::from(v) < n + usize::from(m[8])),
                        "invalid detail triangle"
                    );
                    Ok(tri.try_into().unwrap())
                })
                .collect::<Result<_>>()?,
        };
        out.push(Surface {
            poly,
            steep: !deck && flags & 16 != 0,
        });
    }
    Ok(out)
}

/// MapBuilder writes a single Detour tile per transport display in deck coordinates.
pub(crate) fn deck(data_dir: &Path, display: u32) -> Result<Option<Vec<u8>>> {
    let dir = std::env::var_os("VMANGOS_MMAPS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| data_dir.join("mmaps"));
    let file = dir.join(format!("go{display:04}.mmtile"));
    if !file.try_exists()? {
        return Ok(None);
    }
    let mut bytes = vec![1];
    for polygon in
        polygons(&std::fs::read(&file)?, 0, true).with_context(|| file.display().to_string())?
    {
        polygon.poly.append(&mut bytes);
    }
    Ok(Some(bytes))
}

// Retain whole polygons in each intersected cell, including otherwise all-clear
// cells. Clipping polygons at cell boundaries would change the sampling weights.
pub(super) fn attach(
    dir: &Path,
    map: u32,
    bounds: (i32, i32, i32, i32),
    rows: &mut Vec<NavRow>,
) -> Result<()> {
    let (x0, x1, y0, y1) = bounds;
    let mut cells = BTreeMap::<_, (Vec<u8>, Vec<u8>)>::new();
    for tx in x0 / 16..=x1 / 16 {
        for ty in y0 / 16..=y1 / 16 {
            let file = dir.join(format!("{map:03}{tx:02}{ty:02}.mmtile"));
            if !file.try_exists()? {
                continue;
            }
            let bytes = std::fs::read(&file)?;
            let tile = (tx * 64 + ty) as u32;
            // Preserve the distinction between a loaded, entirely filtered
            // tile and a map with no Detour query.
            let key = (x0.max(tx * 16) as u16, y0.max(ty * 16) as u16);
            cells.entry(key).or_default();
            for Surface { poly, steep } in
                polygons(&bytes, tile, false).with_context(|| file.display().to_string())?
            {
                let range = |axis: usize, lo: i32, hi: i32| {
                    let indices = poly
                        .vertices
                        .iter()
                        .map(|p| ((PLACE_K - p[axis]) / CELL_SIZE) as i32);
                    lo.max(indices.clone().min().unwrap())..=hi.min(indices.max().unwrap())
                };
                for x in range(0, x0, x1) {
                    for y in range(1, y0, y1) {
                        let (ordinary, slopes) = cells.entry((x as u16, y as u16)).or_default();
                        poly.append(if steep { slopes } else { ordinary });
                    }
                }
            }
        }
    }
    for row in rows.iter_mut() {
        if let Some(data) = cells.remove(&(row.cell_x, row.cell_y)) {
            row.polygons = encode_cell(data)?;
        }
    }
    for ((cell_x, cell_y), polygons) in cells {
        rows.push(NavRow {
            map_id: map,
            cell_x,
            cell_y,
            base_z: 0.0,
            walk: vec![255; WALK_BYTES],
            obs: Vec::new(),
            polygons: encode_cell(polygons)?,
        });
    }
    Ok(())
}

fn encode_cell((ordinary, steep): (Vec<u8>, Vec<u8>)) -> Result<Vec<u8>> {
    lyracore_shared::nav::polygon::cell_bytes(&ordinary, &steep)
        .context("oversized polygon section")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_preserves_world_axes_links_detail_and_steep_ground() {
        // Two triangles, one link slot and two detail meshes in Detour's packed layout.
        let mut tile = vec![0u8; 120 + 36 + 64 + 16 + 24 + 4];
        let size = (tile.len() - 20) as u32;
        for (offset, value) in [
            (0, 0x4d4d4150),
            (4, 7),
            (8, 6),
            (12, size),
            (20, 0x444e4156),
            (24, 7),
            (44, 2),
            (48, 3),
            (52, 1),
            (56, 2),
            (64, 1),
            (88, 0.75f32.to_bits()),
        ] {
            tile[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        for (i, v) in [1.0_f32, 2., 3., 1., 2., 4., 2., 2., 3.]
            .into_iter()
            .enumerate()
        {
            tile[120 + 4 * i..124 + 4 * i].copy_from_slice(&v.to_le_bytes());
        }
        for (base, flags) in [(156, 1), (188, 17)] {
            tile[base + 6] = 1;
            tile[base + 8] = 2;
            tile[base + 16] = 2;
            tile[base + 28] = flags;
            tile[base + 30] = 3;
        }
        tile[245] = 1;
        tile[260..].copy_from_slice(&[0, 1, 2, 21]);
        let parsed = polygons(&tile, 3, false).unwrap();
        assert_eq!(parsed.len(), 2);
        let mut encoded = Vec::new();
        assert!(!parsed[0].steep);
        assert!(parsed[1].steep);
        assert_eq!(parsed[1].poly.id, 0x30002);
        parsed[0].poly.append(&mut encoded);
        let mut input = encoded.as_slice();
        let p = Polygon::read(&mut input).unwrap();
        assert!(input.is_empty());
        assert_eq!(p.id, 0x30001);
        assert_eq!(p.climb, 0.75);
        assert_eq!(p.vertices[0], [3., 1., 2.]);
        assert_eq!(p.neighbours, [2, 0, 0]);
        assert_eq!(p.triangles, [[0, 1, 2, 21]]);
        assert!(polygons(&tile[..259], 3, false).is_err());
        tile[156 + 28] = 63;
        tile[188 + 28] = 0;
        let deck = polygons(&tile, 0, true).unwrap();
        assert_eq!(deck[0].poly.id, 1);
        assert!(!deck[0].steep);
    }
}
