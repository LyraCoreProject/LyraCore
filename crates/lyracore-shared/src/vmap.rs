use std::borrow::Borrow;
use std::collections::HashMap;

const FULL_CORNERS_VERSION: u8 = 1;
const SHARED_CORNERS_VERSION: u8 = 2;

// Maps with imported WMO instance slices; importer/manifests/world-profiles.json lists them.
pub const INSTANCE_SLICE_MAPS: &[u32] = &[36];

pub const MIN_INSTANCE_TRIANGLES: usize = 100;

pub fn whole_instance_selection(map_id: u32) -> String {
    format!("map={map_id};whole-instance")
}

pub const EMPTY_VMAP_PREFIX: &str = "vmap-empty-";

pub fn empty_vmap_family(map_id: u32) -> String {
    format!("{EMPTY_VMAP_PREFIX}{map_id}")
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TriClass {
    Wmo { group_id: u32, mogp_flags: u32 },
    M2,
    Liquid { group_id: u32, magma: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VmapTri {
    pub verts: [[f32; 3]; 3],
    pub class: TriClass,
}

// Class layout: tag u8, group id u32, MOGP flags u32.
const CLASS_BYTES: usize = 1 + 4 + 4;
const CORNER_BYTES: usize = 3 * 4;
// Full corners triangle layout: class, nine f32 coordinates.
pub const TRI_BYTES: usize = CLASS_BYTES + 3 * CORNER_BYTES;
// The most a triangle takes in either format: a run of its own and three new corners.
pub const MAX_TRI_BYTES: usize = CLASS_BYTES + 2 + 3 * (1 + CORNER_BYTES);
// Header layout: version u8, triangle count u32 little-endian.
pub const HEADER_BYTES: usize = 5;
// Shared corners add a corner count u32.
pub const MAX_HEADER_BYTES: usize = HEADER_BYTES + 4;

const CLASS_WMO: u8 = 0;
const CLASS_M2: u8 = 1;
const CLASS_LIQUID: u8 = 2;

// Shared corners codes; any other code is the distance back from the next unused corner.
const NEXT_CORNER: u8 = 0;
const FAR_CORNER: u8 = u8::MAX;

#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
    Truncated,
    VersionMismatch(u8),
    BadClassTag(u8),
    BadRunLength(u16),
    UnknownCorner(usize),
}

fn header(version: u8, tris: &[VmapTri]) -> Vec<u8> {
    let mut buf = vec![version];
    buf.extend_from_slice(&(tris.len() as u32).to_le_bytes());
    buf
}

fn push_class(buf: &mut Vec<u8>, class: TriClass) {
    let (tag, group_id, mogp_flags) = match class {
        TriClass::Wmo {
            group_id,
            mogp_flags,
        } => (CLASS_WMO, group_id, mogp_flags),
        TriClass::M2 => (CLASS_M2, 0, 0),
        TriClass::Liquid { group_id, magma } => (CLASS_LIQUID, group_id, u32::from(magma)),
    };
    buf.push(tag);
    buf.extend_from_slice(&group_id.to_le_bytes());
    buf.extend_from_slice(&mogp_flags.to_le_bytes());
}

fn push_corner(buf: &mut Vec<u8>, corner: [f32; 3]) {
    for c in corner {
        buf.extend_from_slice(&c.to_le_bytes());
    }
}

/// Stores the three corners of every triangle in full.
pub fn encode(tris: &[VmapTri]) -> Vec<u8> {
    let mut buf = header(FULL_CORNERS_VERSION, tris);
    buf.reserve(tris.len() * TRI_BYTES);
    for t in tris {
        push_class(&mut buf, t.class);
        for v in t.verts {
            push_corner(&mut buf, v);
        }
    }
    buf
}

/// Stores each corner and each run of one class once, in the same order and with the same bits.
/// docs/schema.md#game_vmap_generation_chunk-modulesrcvmaprs holds the layout.
pub fn encode_shared_corners(tris: &[VmapTri]) -> Vec<u8> {
    let mut places = HashMap::<[u32; 3], usize>::new();
    let mut count = 0;
    let mut corners = Vec::new();
    let mut runs = Vec::new();
    for run in tris
        .chunk_by(|a, b| a.class == b.class)
        .flat_map(|run| run.chunks(usize::from(u16::MAX)))
    {
        push_class(&mut runs, run[0].class);
        runs.extend_from_slice(&(run.len() as u16).to_le_bytes());
        for corner in run.iter().flat_map(|t| t.verts) {
            let place = places.entry(corner.map(f32::to_bits)).or_insert(count);
            let back = count - *place;
            if (1..usize::from(FAR_CORNER)).contains(&back) {
                runs.push(back as u8);
            } else if let Some(far) = u16::try_from(*place).ok().filter(|_| back != 0) {
                runs.push(FAR_CORNER);
                runs.extend_from_slice(&far.to_le_bytes());
            } else {
                runs.push(NEXT_CORNER);
                push_corner(&mut corners, corner);
                *place = count;
                count += 1;
            }
        }
    }
    let mut buf = header(SHARED_CORNERS_VERSION, tris);
    buf.extend_from_slice(&(count as u32).to_le_bytes());
    buf.extend(corners);
    buf.extend(runs);
    buf
}

fn take<'a, const N: usize>(input: &mut &'a [u8]) -> Result<&'a [u8; N], DecodeError> {
    let (bytes, rest) = input.split_first_chunk().ok_or(DecodeError::Truncated)?;
    *input = rest;
    Ok(bytes)
}

fn read_word(bytes: &[u8], at: usize) -> [u8; 4] {
    bytes[at..at + 4].try_into().unwrap()
}

fn read_class(bytes: &[u8; CLASS_BYTES]) -> Result<TriClass, DecodeError> {
    let group_id = u32::from_le_bytes(read_word(bytes, 1));
    let mogp_flags = u32::from_le_bytes(read_word(bytes, 5));
    Ok(match bytes[0] {
        CLASS_WMO => TriClass::Wmo {
            group_id,
            mogp_flags,
        },
        CLASS_M2 => TriClass::M2,
        CLASS_LIQUID => TriClass::Liquid {
            group_id,
            magma: mogp_flags != 0,
        },
        other => return Err(DecodeError::BadClassTag(other)),
    })
}

fn read_corner(bytes: &[u8; CORNER_BYTES]) -> [f32; 3] {
    [0, 4, 8].map(|at| f32::from_le_bytes(read_word(bytes, at)))
}

/// The version and the triangle count of a blob that either encoder wrote.
fn read_header(input: &mut &[u8]) -> Result<(u8, usize), DecodeError> {
    let [version] = *take(input)?;
    if !matches!(version, FULL_CORNERS_VERSION | SHARED_CORNERS_VERSION) {
        return Err(DecodeError::VersionMismatch(version));
    }
    Ok((version, u32::from_le_bytes(*take(input)?) as usize))
}

/// How many triangles a blob holds, without a decode of the triangles.
pub fn triangle_count(mut blob: &[u8]) -> Result<usize, DecodeError> {
    read_header(&mut blob).map(|(_, count)| count)
}

pub fn decode(mut blob: &[u8]) -> Result<Vec<VmapTri>, DecodeError> {
    match read_header(&mut blob)? {
        (FULL_CORNERS_VERSION, count) => decode_full_corners(blob, count),
        (_, count) => decode_shared_corners(blob, count),
    }
}

fn decode_full_corners(input: &[u8], count: usize) -> Result<Vec<VmapTri>, DecodeError> {
    let (records, _) = input.as_chunks::<TRI_BYTES>();
    let records = records.get(..count).ok_or(DecodeError::Truncated)?;
    let mut out = Vec::with_capacity(count);
    for record in records {
        let (class, corners) = record.split_at(CLASS_BYTES);
        let class = read_class(class.try_into().unwrap())?;
        let mut verts = [[0.0; 3]; 3];
        for (corner, bytes) in verts.iter_mut().zip(corners.as_chunks().0) {
            *corner = read_corner(bytes);
        }
        out.push(VmapTri { verts, class });
    }
    Ok(out)
}

fn decode_shared_corners(mut input: &[u8], count: usize) -> Result<Vec<VmapTri>, DecodeError> {
    let corner_count = u32::from_le_bytes(*take(&mut input)?) as usize;
    let (corners, _) = input.as_chunks::<CORNER_BYTES>();
    let corners = corners.get(..corner_count).ok_or(DecodeError::Truncated)?;
    input = &input[corner_count * CORNER_BYTES..];
    // A triangle takes at least its three corner codes.
    if input.len() / 3 < count {
        return Err(DecodeError::Truncated);
    }
    let mut out = Vec::with_capacity(count);
    let mut next = 0usize;
    while out.len() < count {
        let class = read_class(take(&mut input)?)?;
        let run = u16::from_le_bytes(*take(&mut input)?);
        if run == 0 || usize::from(run) > count - out.len() {
            return Err(DecodeError::BadRunLength(run));
        }
        for _ in 0..run {
            let mut verts = [[0.0; 3]; 3];
            for corner in &mut verts {
                let [code] = *take(&mut input)?;
                let place = if code == FAR_CORNER {
                    usize::from(u16::from_le_bytes(*take(&mut input)?))
                } else {
                    next.wrapping_sub(usize::from(code))
                };
                next += usize::from(code == NEXT_CORNER);
                *corner = read_corner(
                    corners
                        .get(place)
                        .ok_or(DecodeError::UnknownCorner(place))?,
                );
            }
            out.push(VmapTri { verts, class });
        }
    }
    Ok(out)
}

const LANES: usize = 8;

/// Up to eight triangles side by side, so that a ray meets all of them at once.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TriGroup {
    /// By axis, corner and lane, because most rays need only x and y. An empty lane holds zeros,
    /// which no ray hits.
    corners: [[[f32; LANES]; 3]; 3],
    classes: [Option<TriClass>; LANES],
    /// The place of each triangle in its cell. The first of two equal hits counts.
    places: [u32; LANES],
}

impl TriGroup {
    const EMPTY: Self = Self {
        corners: [[[0.0; LANES]; 3]; 3],
        classes: [None; LANES],
        places: [0; LANES],
    };

    fn set(&mut self, lane: usize, place: u32, tri: &VmapTri) {
        for (corner, at) in tri.verts.into_iter().enumerate() {
            for (axis, at) in self.corners.iter_mut().zip(at) {
                axis[corner][lane] = at;
            }
        }
        self.classes[lane] = Some(tri.class);
        self.places[lane] = place;
    }

    fn verts(&self, lane: usize) -> [[f32; 3]; 3] {
        let corner = |corner: usize| self.corners.each_ref().map(|axis| axis[corner][lane]);
        [corner(0), corner(1), corner(2)]
    }

    fn tri(&self, lane: usize) -> Option<VmapTri> {
        self.classes[lane].map(|class| VmapTri {
            verts: self.verts(lane),
            class,
        })
    }

    fn tris(&self) -> impl Iterator<Item = (u32, VmapTri)> + '_ {
        (0..LANES).map_while(|lane| Some((self.places[lane], self.tri(lane)?)))
    }

    /// [`segment_tri_hit`] for each lane.
    fn hits(&self, a: [f32; 3], b: [f32; 3]) -> [f32; LANES] {
        let dir = sub3(b, a);
        let mut hits = [MISS; LANES];
        if dir[..2] == [0.0; 2] {
            let mut inside = [false; LANES];
            for (lane, inside) in inside.iter_mut().enumerate() {
                (*inside, _) = plumb_inside(a, dir[2], self.verts(lane));
            }
            if inside != [false; LANES] {
                for (lane, hit) in hits.iter_mut().enumerate() {
                    *hit = plumb_hit(a, dir[2], self.verts(lane));
                }
            }
            return hits;
        }
        for (lane, hit) in hits.iter_mut().enumerate() {
            *hit = segment_hit(a, dir, self.verts(lane));
        }
        hits
    }
}

/// The triangles of a cell, so sorted that a vertical ray meets few groups of them.
#[derive(Debug, PartialEq)]
pub struct Mesh {
    cell: (u16, u16),
    groups: Vec<TriGroup>,
    /// Between which heights a vertical ray can hit each group.
    heights: Vec<[f32; 2]>,
    /// Which groups a vertical ray can hit in each column of the cell, and all groups at the end.
    lists: Vec<Vec<u32>>,
    /// The area that a vertical ray can find in each column: 0 for none, or [`SEVERAL_AREAS`].
    areas: [u16; COLUMNS],
}

/// A cell has 8 by 8 columns, each over the whole height of the map.
const COLUMNS: usize = 64;
/// An area takes 15 bits.
const SEVERAL_AREAS: u16 = u16::MAX;

impl Mesh {
    pub fn of(cell: (u16, u16), tris: &[VmapTri]) -> Self {
        let reach = |(place, tri)| (Reach::of(cell, tri), place, tri);
        let mut tris: Vec<_> = (0..).zip(tris).map(reach).collect();
        tris.sort_by_key(|(reach, ..)| {
            let everywhere = reach.low == f32::NEG_INFINITY;
            (everywhere, reach.columns, reach.low as i32)
        });
        let mut mesh = Self {
            cell,
            groups: Vec::new(),
            heights: Vec::new(),
            lists: vec![Vec::new(); COLUMNS + 1],
            areas: [0; COLUMNS],
        };
        for (reach, _, tri) in &tris {
            mesh.add_area(reach.columns, tri.class);
        }
        for (number, tris) in (0..).zip(tris.chunks(LANES)) {
            let mut reach = Reach::NOWHERE;
            let mut group = TriGroup::EMPTY;
            for (lane, (one, place, tri)) in tris.iter().enumerate() {
                reach.add(one);
                group.set(lane, *place, tri);
            }
            mesh.lists[COLUMNS].push(number);
            let mut columns = reach.columns;
            while columns != 0 {
                mesh.lists[columns.trailing_zeros() as usize].push(number);
                columns &= columns - 1;
            }
            mesh.groups.push(group);
            mesh.heights.push([reach.low, reach.high]);
        }
        mesh
    }

    fn add_area(&mut self, columns: u64, class: TriClass) {
        let TriClass::Wmo { group_id, .. } = class else {
            return;
        };
        let Some(area) = group_area(group_id).map(|area| area as u16) else {
            return;
        };
        for (column, held) in self.areas.iter_mut().enumerate() {
            if columns >> column & 1 != 0 && *held != area {
                *held = if *held == 0 { area } else { SEVERAL_AREAS };
            }
        }
    }

    /// Whether [`cast_ray_area`] can find no other area than `area` above or below a point.
    pub fn has_only_area(&self, x: f32, y: f32, area: u32) -> bool {
        let held = self.areas[self.column(x, y)];
        held == 0 || u32::from(held) == area
    }

    fn column(&self, x: f32, y: f32) -> usize {
        let square = |cell, at: f32| step(cell, at.into()).clamp(0.0, 7.0) as usize;
        square(self.cell.0, x) + 8 * square(self.cell.1, y)
    }

    pub fn bytes(&self) -> usize {
        let lists = self.lists.iter().map(|list| size_of_val(&**list));
        size_of_val(&*self.groups) + size_of_val(&*self.heights) + lists.sum::<usize>()
    }

    /// The groups that a ray can hit.
    fn along(&self, a: [f32; 3], b: [f32; 3]) -> impl Iterator<Item = &TriGroup> {
        // The rounding at the far end of a longer ray can be more than `Reach` allows for.
        const LONG: f32 = 250.0;
        let (mut list, mut low, mut high) = (COLUMNS, f32::NEG_INFINITY, f32::INFINITY);
        if a[..2] == b[..2] {
            let way = b[2] - a[2];
            let end = if way.abs() > LONG {
                way * f32::INFINITY
            } else {
                b[2]
            };
            list = self.column(a[0], a[1]);
            (low, high) = (a[2].min(end), a[2].max(end));
        }
        let numbers = self.lists[list].iter().map(|&number| number as usize);
        let near = move |number: &usize| {
            let [lowest, highest] = self.heights[*number];
            (lowest <= high) & (highest >= low)
        };
        numbers.filter(near).map(|number| &self.groups[number])
    }
}

// M2 doodads block collision but never sight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RayFlavor {
    Los,
    Collision,
}

// Triangles span cells, so choose the globally nearest hit across every crossed cell.
pub fn cast_ray<T: Borrow<Mesh>>(
    fetch: &mut impl FnMut(u16, u16) -> Option<T>,
    a: [f32; 3],
    b: [f32; 3],
    flavor: RayFlavor,
) -> Option<[f32; 3]> {
    let want = |tri: &VmapTri| {
        matches!(tri.class, TriClass::Wmo { .. })
            || (flavor == RayFlavor::Collision && matches!(tri.class, TriClass::M2))
    };
    nearest_hit(fetch, a, b, want).map(|(t, _)| point_at(a, b, t))
}

pub fn cast_floor<T: Borrow<Mesh>>(
    fetch: &mut impl FnMut(u16, u16) -> Option<T>,
    a: [f32; 3],
    b: [f32; 3],
) -> Option<[f32; 3]> {
    nearest_hit(fetch, a, b, |tri| {
        if matches!(tri.class, TriClass::Liquid { .. }) {
            return false;
        }
        let normal = cross3(
            sub3(tri.verts[1], tri.verts[0]),
            sub3(tri.verts[2], tri.verts[0]),
        );
        supports_walking(normal, [0.0, 0.0, 1.0])
    })
    .map(|(t, _)| point_at(a, b, t))
}

pub fn supports_walking(normal: [f32; 3], up: [f32; 3]) -> bool {
    let lengths_squared = dot3(normal, normal) * dot3(up, up);
    let alignment = dot3(normal, up);
    lengths_squared > 0.0
        && lengths_squared.is_finite()
        && alignment * alignment >= 50.0f32.to_radians().cos().powi(2) * lengths_squared
}

fn nearest_hit<T: Borrow<Mesh>>(
    fetch: &mut impl FnMut(u16, u16) -> Option<T>,
    a: [f32; 3],
    b: [f32; 3],
    want: impl Fn(&VmapTri) -> bool,
) -> Option<(f32, TriClass)> {
    // The first of two equal hits counts, by the cell and the place in it.
    let mut nearest = (1.0, usize::MAX, 0);
    let mut class = None;
    for (cell, (cx, cy)) in crossed_cells(a, b).enumerate() {
        let Some(mesh) = fetch(cx, cy) else {
            continue;
        };
        for group in mesh.borrow().along(a, b) {
            let hits = group.hits(a, b);
            if !hits
                .iter()
                .fold(false, |any, hit| any | (*hit <= nearest.0))
            {
                continue;
            }
            for (lane, hit) in hits.into_iter().enumerate() {
                let at = (hit, cell, group.places[lane]);
                if at < nearest {
                    if let Some(tri) = group.tri(lane).filter(&want) {
                        (nearest, class) = (at, Some(tri.class));
                    }
                }
            }
        }
    }
    Some((nearest.0, class?))
}

// A model supplies water only over its own supporting group, never through another floor.
pub fn model_liquid(mesh: &Mesh, x: f32, y: f32, z: f32) -> Option<(f32, f32, bool)> {
    let groups = || mesh.along([x, y, f32::MAX], [x, y, f32::MIN]);
    let liquid = |class: &Option<TriClass>| matches!(class, Some(TriClass::Liquid { .. }));
    if !groups().any(|group| group.classes.iter().any(liquid)) {
        return None;
    }
    let height = |t: &VmapTri| {
        let lo = t.verts.iter().map(|v| v[2]).fold(f32::INFINITY, f32::min) - 1.0;
        let hi = t
            .verts
            .iter()
            .map(|v| v[2])
            .fold(f32::NEG_INFINITY, f32::max)
            + 1.0;
        segment_tri_hit([x, y, hi], [x, y, lo], t.verts).map(|f| hi + f * (lo - hi))
    };
    let tris = || groups().flat_map(TriGroup::tris);
    let (floor, _, group) = tris()
        .filter_map(|(place, t)| {
            let TriClass::Wmo { group_id, .. } = t.class else {
                return None;
            };
            let floor = height(&t)?;
            (z > floor - 2.0).then_some((floor, place, group_id))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))?;
    let surfaces = tris().filter_map(|(place, t)| {
        let TriClass::Liquid { group_id, magma } = t.class else {
            return None;
        };
        if group_id != group {
            return None;
        }
        let surface = height(&t)?;
        (surface > floor).then_some((place, (surface, floor, magma)))
    });
    let (_, first) = surfaces.min_by_key(|(place, _)| *place)?;
    Some(first)
}

/// Where a vertical ray can hit a triangle. Bounds what `segment_tri_hit` computes, rounding
/// included.
struct Reach {
    /// A bit for each column of the cell, along x first.
    columns: u64,
    low: f32,
    high: f32,
}

impl Reach {
    const NOWHERE: Self = Self {
        columns: 0,
        low: f32::INFINITY,
        high: f32::NEG_INFINITY,
    };

    fn add(&mut self, other: &Self) {
        self.columns |= other.columns;
        self.low = self.low.min(other.low);
        self.high = self.high.max(other.high);
    }

    fn of(cell: (u16, u16), tri: &VmapTri) -> Self {
        // More than the rounding of a map coordinate, which can put a point in the next column.
        const EDGE: f64 = 0.05;
        let e1 = sub3(tri.verts[1], tri.verts[0]).map(f64::from);
        let e2 = sub3(tri.verts[2], tri.verts[0]).map(f64::from);
        let (left, right) = (e1[1] * e2[0], e1[0] * e2[1]);
        // The determinant of a wall along an axis is exactly zero.
        if left == 0.0 && right == 0.0 {
            return Self::NOWHERE;
        }
        let area = (left - right).abs();
        let quad = f64::from(crate::terrain::QUAD);
        let place = |v: [f32; 3]| [step(cell.0, v[0].into()), step(cell.1, v[1].into())];
        let corners = tri.verts.map(place);
        let away = corners[0].map(|at| (at - 4.0).abs() + 4.0);
        let far = away[0].max(away[1]) * quad;
        // `u` and `v` are off by at most 4e-6 * edge * (far + edge) / area, the hit by 8 edges of that.
        let error = |edge: f64| 32e-6 * edge * edge * (far + edge) / area;
        let pad = |error: f64| {
            if error <= 1.0 {
                EDGE + error
            } else {
                f64::INFINITY
            }
        };
        let edge = |e: &[f64]| e.iter().fold(0.0, |a: f64, b| a.max(b.abs()));
        let flat = edge(&e1[..2]).max(edge(&e2[..2]));
        let around = pad(error(flat)) / quad;
        let squares = |axis: usize| {
            let along = corners.map(|corner| corner[axis]);
            let first = along.into_iter().fold(f64::MAX, f64::min) - around;
            let last = along.into_iter().fold(f64::MIN, f64::max) + around;
            [first.max(0.0).trunc(), last.min(7.0)]
        };
        // `u` and `v` are the distances from two sides over `area`. For a hit in a narrow triangle
        // both are small, so the ray is also near the line through the longer of the two sides.
        let length = |side: [f64; 3]| (side[0] * side[0] + side[1] * side[1]).sqrt();
        let (one, two) = (length(e1), length(e2));
        let (side, length) = if one > two { (e1, one) } else { (e2, two) };
        let normal = [side[1] / length, -side[0] / length];
        let band = EDGE + 2.0 * area / length + 1e-6 * (far + flat);
        let beside = band / quad + (normal[0].abs() + normal[1].abs()) / 2.0;
        let mut columns = 0;
        let ([left, right], [first, last]) = (squares(0), squares(1));
        if last >= 0.0 {
            // A line along x divides by zero here. `min` and `max` then keep the box.
            let along = 1.0 / normal[0];
            for y in first as u32..=last as u32 {
                let away = (f64::from(y) + 0.5 - corners[0][1]) * normal[1];
                let ends = [-beside, beside].map(|at| (at - away) * along + corners[0][0] - 0.5);
                let from = ends[0].min(ends[1]).max(left);
                let to = ends[0].max(ends[1]).min(right);
                if from <= to {
                    let row = (0xff << from as u32) & (0xff >> (7 - to as u32));
                    columns |= row << (8 * y);
                }
            }
        }
        let heights = || tri.verts.iter().map(|v| v[2]);
        let above = pad(2.0 * error(flat.max(e1[2].abs()).max(e2[2].abs())));
        Self {
            columns,
            low: (f64::from(heights().fold(f32::MAX, f32::min)) - above) as f32,
            high: (f64::from(heights().fold(f32::MIN, f32::max)) + above) as f32,
        }
    }
}

/// How many eighths of a cell lie between its corner and a coordinate.
fn step(cell: u16, at: f64) -> f64 {
    const EIGHTHS_PER_YARD: f64 = 1.0 / crate::terrain::QUAD as f64;
    let corner = f64::from(crate::spatial::MAP_COORD_MAX) - at;
    corner * EIGHTHS_PER_YARD - 8.0 * f64::from(cell)
}

fn point_at(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

// A found WMO group is indoors unless its MOGP flags include 0x8000.
pub const WMO_GROUP_OUTDOOR_FLAG: u32 = 0x8000;

pub fn group_is_indoor(mogp_flags: u32) -> bool {
    mogp_flags & WMO_GROUP_OUTDOOR_FLAG == 0
}

pub const AREA_PROBE_DOWN_YD: f32 = 10.0;

// Preserve the v1 triangle size and the same key for a group's floor and liquid.
// Legacy imports stored a plain group index. Build 5875's mapped groups and
// areas fit in 16 and 15 bits respectively. Never truncate an unsupported key.
pub fn area_group(group: u32, area: u32) -> Option<u32> {
    if area == 0 && group < 0x8000_0000 {
        return Some(group);
    }
    (group <= 0xffff && (1..=0x7fff).contains(&area)).then_some(0x8000_0000 | (area << 16) | group)
}

pub fn group_area(key: u32) -> Option<u32> {
    (key & 0x8000_0000 != 0).then_some((key >> 16) & 0x7fff)
}

pub fn cast_ray_area<T: Borrow<Mesh>>(
    fetch: &mut impl FnMut(u16, u16) -> Option<T>,
    a: [f32; 3],
    b: [f32; 3],
) -> Option<AreaInfo> {
    let (t, class) = nearest_hit(fetch, a, b, |tri| matches!(tri.class, TriClass::Wmo { .. }))?;
    let TriClass::Wmo {
        group_id,
        mogp_flags,
    } = class
    else {
        unreachable!("nearest_hit filtered to TriClass::Wmo");
    };
    let area_id = group_area(group_id);
    Some(AreaInfo {
        group_id: if area_id.is_some() {
            group_id & 0xffff
        } else {
            group_id
        },
        area_id,
        indoor: group_is_indoor(mogp_flags),
        point: point_at(a, b, t),
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AreaInfo {
    pub area_id: Option<u32>,
    pub group_id: u32,
    pub indoor: bool,
    pub point: [f32; 3],
}

fn crossed_cells(a: [f32; 3], b: [f32; 3]) -> impl Iterator<Item = (u16, u16)> {
    let ua = (
        crate::spatial::MAP_COORD_MAX - a[0],
        crate::spatial::MAP_COORD_MAX - a[1],
    );
    let ub = (
        crate::spatial::MAP_COORD_MAX - b[0],
        crate::spatial::MAP_COORD_MAX - b[1],
    );
    let (dx, dy) = (ub.0 - ua.0, ub.1 - ua.1);

    let mut cx = (ua.0 / crate::terrain::CELL_SIZE).floor() as i64;
    let mut cy = (ua.1 / crate::terrain::CELL_SIZE).floor() as i64;
    let end_cx = (ub.0 / crate::terrain::CELL_SIZE).floor() as i64;
    let end_cy = (ub.1 / crate::terrain::CELL_SIZE).floor() as i64;

    let step_x: i64 = if dx > 0.0 {
        1
    } else if dx < 0.0 {
        -1
    } else {
        0
    };
    let step_y: i64 = if dy > 0.0 {
        1
    } else if dy < 0.0 {
        -1
    } else {
        0
    };
    let t_delta_x = if dx != 0.0 {
        crate::terrain::CELL_SIZE / dx.abs()
    } else {
        f32::INFINITY
    };
    let t_delta_y = if dy != 0.0 {
        crate::terrain::CELL_SIZE / dy.abs()
    } else {
        f32::INFINITY
    };
    let next_x = if step_x > 0 {
        (cx + 1) as f32 * crate::terrain::CELL_SIZE
    } else {
        cx as f32 * crate::terrain::CELL_SIZE
    };
    let next_y = if step_y > 0 {
        (cy + 1) as f32 * crate::terrain::CELL_SIZE
    } else {
        cy as f32 * crate::terrain::CELL_SIZE
    };
    let mut t_max_x = if dx != 0.0 {
        (next_x - ua.0) / dx
    } else {
        f32::INFINITY
    };
    let mut t_max_y = if dy != 0.0 {
        (next_y - ua.1) / dy
    } else {
        f32::INFINITY
    };

    let first = std::iter::once((cx, cy));
    // A segment crosses at most 2048 map cells; cap traversal for NaN or infinite inputs.
    let next = (0..2048).map_while(move |_| {
        if cx == end_cx && cy == end_cy {
            return None;
        }
        if t_max_x < t_max_y {
            cx += step_x;
            t_max_x += t_delta_x;
        } else {
            cy += step_y;
            t_max_y += t_delta_y;
        }
        Some((cx, cy))
    });
    first.chain(next).filter_map(|(cx, cy)| {
        let index = |c: i64| u16::try_from(c).ok().filter(|&c| c < 1024);
        Some((index(cx)?, index(cy)?))
    })
}

const RAY_EPS: f32 = 1e-6;

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

// Moller-Trumbore with both windings and segment-clamped t in 0..=1.
pub fn segment_tri_hit(a: [f32; 3], b: [f32; 3], tri: [[f32; 3]; 3]) -> Option<f32> {
    let t = segment_hit(a, sub3(b, a), tri);
    (t != MISS).then_some(t)
}

const MISS: f32 = f32::INFINITY;

#[inline(always)]
#[allow(clippy::manual_range_contains)] // `contains` has a branch.
fn within(x: f32) -> bool {
    (x >= 0.0) & (x <= 1.0)
}

/// Without a branch, so that the compiler can test several triangles at once.
#[inline(always)]
fn segment_hit(a: [f32; 3], dir: [f32; 3], tri: [[f32; 3]; 3]) -> f32 {
    let e1 = sub3(tri[1], tri[0]);
    let e2 = sub3(tri[2], tri[0]);
    let pvec = cross3(dir, e2);
    let det = dot3(e1, pvec);
    let inv_det = 1.0 / det;
    let tvec = sub3(a, tri[0]);
    let u = dot3(tvec, pvec) * inv_det;
    let qvec = cross3(tvec, e1);
    let v = dot3(dir, qvec) * inv_det;
    let t = dot3(e2, qvec) * inv_det;
    if (det.abs() < RAY_EPS) | !within(u) | (v < 0.0) | (u + v > 1.0) | !within(t) {
        MISS
    } else {
        t
    }
}

/// [`segment_hit`] of a vertical ray, without the terms that are zero.
#[inline(always)]
fn plumb_hit(a: [f32; 3], dz: f32, tri: [[f32; 3]; 3]) -> f32 {
    let (inside, inv_det) = plumb_inside(a, dz, tri);
    let e2 = sub3(tri[2], tri[0]);
    let qvec = cross3(sub3(a, tri[0]), sub3(tri[1], tri[0]));
    let t = dot3(e2, qvec) * inv_det;
    if !inside | !within(t) {
        MISS
    } else {
        t
    }
}

/// Whether the line of a vertical ray meets a triangle, and one over the determinant. Reads no height.
#[inline(always)]
fn plumb_inside(a: [f32; 3], dz: f32, tri: [[f32; 3]; 3]) -> (bool, f32) {
    let e1 = sub3(tri[1], tri[0]);
    let e2 = sub3(tri[2], tri[0]);
    let (px, py) = (-(dz * e2[1]), dz * e2[0]);
    let det = e1[0] * px + e1[1] * py;
    let inv_det = 1.0 / det;
    let tvec = sub3(a, tri[0]);
    let u = (tvec[0] * px + tvec[1] * py) * inv_det;
    let v = dz * cross3(tvec, e1)[2] * inv_det;
    let inside = (det.abs() >= RAY_EPS) & within(u) & (v >= 0.0) & (u + v <= 1.0);
    (inside, inv_det)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tri(z: f32, class: TriClass) -> VmapTri {
        VmapTri {
            verts: [[0.0, 0.0, z], [1.0, 0.0, z], [0.0, 1.0, z]],
            class,
        }
    }

    #[test]
    fn full_corners_keep_the_bytes_that_0_1_0_wrote() {
        let tris = [
            VmapTri {
                verts: [[1.0, 2.0, 0.5], [-1.0, 0.0, 0.5], [1.0, -2.0, -0.5]],
                class: TriClass::Wmo {
                    group_id: 0x0001_0203,
                    mogp_flags: 0x2008,
                },
            },
            tri(1.0, TriClass::M2),
            tri(
                2.0,
                TriClass::Liquid {
                    group_id: 7,
                    magma: true,
                },
            ),
        ];
        #[rustfmt::skip]
        let blob = [
            1, 3, 0, 0, 0,
            0, 3, 2, 1, 0, 8, 0x20, 0, 0,
            0, 0, 0x80, 0x3f, 0, 0, 0, 0x40, 0, 0, 0, 0x3f,
            0, 0, 0x80, 0xbf, 0, 0, 0, 0, 0, 0, 0, 0x3f,
            0, 0, 0x80, 0x3f, 0, 0, 0, 0xc0, 0, 0, 0, 0xbf,
            1, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80, 0x3f,
            0, 0, 0x80, 0x3f, 0, 0, 0, 0, 0, 0, 0x80, 0x3f,
            0, 0, 0, 0, 0, 0, 0x80, 0x3f, 0, 0, 0x80, 0x3f,
            2, 7, 0, 0, 0, 1, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x40,
            0, 0, 0x80, 0x3f, 0, 0, 0, 0, 0, 0, 0, 0x40,
            0, 0, 0, 0, 0, 0, 0x80, 0x3f, 0, 0, 0, 0x40,
        ];
        assert_eq!(encode(&tris), blob);
        assert_eq!(decode(&blob).unwrap(), tris);
        assert_eq!(decode(&[&blob[..], &[0xaa, 0xbb]].concat()).unwrap(), tris);
    }

    #[test]
    fn shared_corners_keep_their_bytes() {
        let magma = TriClass::Liquid {
            group_id: 7,
            magma: true,
        };
        let wmo = TriClass::Wmo {
            group_id: 0x0001_0203,
            mogp_flags: 0x2008,
        };
        let [a, b, c] = tri(1.0, wmo).verts;
        let tris = [
            tri(1.0, wmo),
            VmapTri {
                verts: [c, b, [1.0, 1.0, 1.0]],
                class: wmo,
            },
            VmapTri {
                verts: [a, b, c],
                class: TriClass::M2,
            },
            tri(2.0, magma),
        ];
        #[rustfmt::skip]
        let blob = [
            2, 4, 0, 0, 0,
            7, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80, 0x3f,
            0, 0, 0x80, 0x3f, 0, 0, 0, 0, 0, 0, 0x80, 0x3f,
            0, 0, 0, 0, 0, 0, 0x80, 0x3f, 0, 0, 0x80, 0x3f,
            0, 0, 0x80, 0x3f, 0, 0, 0x80, 0x3f, 0, 0, 0x80, 0x3f,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x40,
            0, 0, 0x80, 0x3f, 0, 0, 0, 0, 0, 0, 0, 0x40,
            0, 0, 0, 0, 0, 0, 0x80, 0x3f, 0, 0, 0, 0x40,
            0, 3, 2, 1, 0, 8, 0x20, 0, 0, 2, 0,
            0, 0, 0, 1, 2, 0,
            1, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0,
            4, 3, 2,
            2, 7, 0, 0, 0, 1, 0, 0, 0, 1, 0,
            0, 0, 0,
        ];
        assert_eq!(encode_shared_corners(&tris), blob);
        assert_eq!(decode(&blob).unwrap(), tris);
        assert_eq!(decode(&[&blob[..], &[0xaa, 0xbb]].concat()).unwrap(), tris);
    }

    #[test]
    fn a_shared_corner_too_far_back_for_a_code_is_stored_by_its_place() {
        let corner = |place: usize| [place as f32, 0.0, 0.0];
        let mut tris: Vec<VmapTri> = (0..86)
            .map(|t| VmapTri {
                verts: [corner(3 * t), corner(3 * t + 1), corner(3 * t + 2)],
                class: TriClass::M2,
            })
            .collect();
        tris.push(VmapTri {
            verts: [corner(3), corner(4), corner(258)],
            class: TriClass::M2,
        });

        let mut blob = vec![2, 87, 0, 0, 0, 3, 1, 0, 0];
        for place in 0..259 {
            blob.extend((place as f32).to_le_bytes());
            blob.extend([0; 8]);
        }
        blob.extend([1, 0, 0, 0, 0, 0, 0, 0, 0, 87, 0]);
        blob.extend([0; 3 * 86]);
        // 255 back is the first distance that needs a place, 254 the last that has a code.
        blob.extend([255, 3, 0, 254, 0]);
        assert_eq!(encode_shared_corners(&tris), blob);
        assert_eq!(decode(&blob).unwrap(), tris);
    }

    #[test]
    fn model_water_requires_a_matching_floor_and_never_blocks_movement() {
        let floor = tri(
            2.0,
            TriClass::Wmo {
                group_id: 7,
                mogp_flags: 0,
            },
        );
        let water = tri(
            8.0,
            TriClass::Liquid {
                group_id: 7,
                magma: false,
            },
        );
        let tris = decode(&encode(&[floor, water])).unwrap();
        let mesh = Mesh::of((511, 511), &tris);
        assert_eq!(model_liquid(&mesh, 0.1, 0.1, 4.0), Some((8.0, 2.0, false)));
        assert_eq!(model_liquid(&mesh, 0.1, 0.1, 0.0), None);
        let water = Mesh::of((511, 511), &tris[1..]);
        assert_eq!(model_liquid(&water, 0.1, 0.1, 4.0), None);
        assert!(cast_ray(
            &mut |_, _| Some(&mesh),
            [0.1, 0.1, 10.0],
            [0.1, 0.1, 3.0],
            RayFlavor::Collision
        )
        .is_none());
    }

    #[test]
    fn walking_floor_keeps_ramps_but_rejects_steep_model_faces() {
        let class = TriClass::Wmo {
            group_id: 1,
            mogp_flags: 0,
        };
        for (surface_class, rise) in [
            (class, 0.0),
            (class, 1.0),
            (class, 3.0),
            (TriClass::M2, 0.0),
            (TriClass::M2, 1.0),
            (TriClass::M2, 3.0),
        ] {
            let surface = VmapTri {
                verts: [[0.0, 0.0, 10.0], [1.0, 0.0, 10.0 + rise], [0.0, 1.0, 10.0]],
                class: surface_class,
            };
            let mut fetch = |x, y| Some(Mesh::of((x, y), &[tri(5.0, class), surface]));
            let top = [0.25, 0.25, 12.0];
            let bottom = [0.25, 0.25, 0.0];
            let expected = if rise > 1.0 { 5.0 } else { 10.0 + rise * 0.25 };
            let floor = cast_floor(&mut fetch, top, bottom).unwrap();
            assert!(
                (floor[2] - expected).abs() < 0.001,
                "rise={rise}, floor={floor:?}"
            );
            let collision = cast_ray(&mut fetch, top, bottom, RayFlavor::Collision).unwrap();
            assert!((collision[2] - (10.0 + rise * 0.25)).abs() < 0.001);
        }
    }

    #[test]
    fn walking_floor_keeps_the_nearest_supporting_model_surface() {
        let class = TriClass::Wmo {
            group_id: 1,
            mogp_flags: 0,
        };
        let top = [0.25, 0.25, 12.0];
        let bottom = [0.25, 0.25, 0.0];
        let mut fetch = |x, y| {
            Some(Mesh::of(
                (x, y),
                &[tri(5.0, class), tri(10.0, TriClass::M2)],
            ))
        };
        assert!((cast_floor(&mut fetch, top, bottom).unwrap()[2] - 10.0).abs() < 0.001);
        assert!(cast_floor(&mut |_, _| None::<Mesh>, top, bottom).is_none());
    }

    #[test]
    fn walking_support_has_a_fifty_degree_limit_in_either_winding() {
        for (degrees, expected) in [(49.9_f32, true), (50.1, false)] {
            let angle = degrees.to_radians();
            for winding in [-1.0, 1.0] {
                let normal = [angle.sin() * winding, 0.0, angle.cos() * winding];
                assert_eq!(supports_walking(normal, [0.0, 0.0, 3.0]), expected);
            }
        }
        for invalid in [[0.0; 3], [f32::NAN; 3], [f32::INFINITY; 3]] {
            assert!(!supports_walking(invalid, [0.0, 0.0, 1.0]));
            assert!(!supports_walking([0.0, 0.0, 1.0], invalid));
        }
    }

    #[test]
    fn round_trips_a_mixed_batch_exactly() {
        let batch = vec![
            tri(
                10.0,
                TriClass::Wmo {
                    group_id: 3,
                    mogp_flags: WMO_GROUP_OUTDOOR_FLAG,
                },
            ),
            tri(20.0, TriClass::M2),
            tri(
                30.5,
                TriClass::Wmo {
                    group_id: 0,
                    mogp_flags: 0,
                },
            ),
        ];
        let blob = encode(&batch);
        let back = decode(&blob).expect("round trip");
        assert_eq!(back, batch);
    }

    #[test]
    fn empty_batch_round_trips_to_a_header_only_blob() {
        let blob = encode(&[]);
        assert_eq!(blob.len(), HEADER_BYTES);
        assert_eq!(decode(&blob).unwrap(), Vec::new());
    }

    #[test]
    fn rejects_a_version_mismatch() {
        let mut blob = encode(&[tri(1.0, TriClass::M2)]);
        blob[0] = SHARED_CORNERS_VERSION + 1;
        assert_eq!(
            decode(&blob),
            Err(DecodeError::VersionMismatch(SHARED_CORNERS_VERSION + 1))
        );
    }

    #[test]
    fn rejects_every_truncation_of_both_formats() {
        let tris = [tri(1.0, TriClass::M2), tri(1.0, TriClass::M2)];
        for blob in [encode(&tris), encode_shared_corners(&tris)] {
            for len in 0..blob.len() {
                assert_eq!(decode(&blob[..len]), Err(DecodeError::Truncated), "{len}");
            }
            assert_eq!(triangle_count(&blob), Ok(2));
        }
    }

    #[test]
    fn rejects_damaged_shared_corners() {
        let runs = MAX_HEADER_BYTES + 3 * CORNER_BYTES;
        let run = runs + CLASS_BYTES;
        let blob = encode_shared_corners(&[tri(1.0, TriClass::M2), tri(1.0, TriClass::M2)]);
        let damaged = |at: usize, value: u8| {
            let mut blob = blob.clone();
            blob[at] = value;
            decode(&blob)
        };
        assert_eq!(damaged(runs, 9), Err(DecodeError::BadClassTag(9)));
        assert_eq!(damaged(run, 0), Err(DecodeError::BadRunLength(0)));
        assert_eq!(damaged(run, 3), Err(DecodeError::BadRunLength(3)));
        assert!(matches!(
            damaged(run + 2, 1),
            Err(DecodeError::UnknownCorner(_))
        ));
        let mut huge = blob.clone();
        huge[1..HEADER_BYTES].fill(u8::MAX);
        assert_eq!(decode(&huge), Err(DecodeError::Truncated));
    }

    #[test]
    fn shared_corners_store_a_repeated_corner_and_class_once() {
        let quad = [
            tri(1.0, TriClass::M2),
            VmapTri {
                verts: [[1.0, 0.0, 1.0], [1.0, 1.0, 1.0], [0.0, 1.0, 1.0]],
                class: TriClass::M2,
            },
        ];
        let blob = encode_shared_corners(&quad);
        assert_eq!(
            blob.len(),
            MAX_HEADER_BYTES + 4 * CORNER_BYTES + CLASS_BYTES + 2 + 6
        );
        assert_eq!(decode(&blob).unwrap(), quad);
        assert_eq!(encode_shared_corners(&[]).len(), MAX_HEADER_BYTES);
        assert_eq!(decode(&encode_shared_corners(&[])).unwrap(), []);
    }

    #[test]
    fn a_triangle_that_shares_nothing_takes_the_most_bytes() {
        let tris: Vec<VmapTri> = (0..100u32)
            .map(|group_id| {
                tri(
                    group_id as f32,
                    TriClass::Liquid {
                        group_id,
                        magma: false,
                    },
                )
            })
            .collect();
        let most = MAX_HEADER_BYTES + tris.len() * MAX_TRI_BYTES;
        assert_eq!(encode_shared_corners(&tris).len(), most);
        assert!(encode(&tris).len() < most);
    }

    fn assert_formats_agree(tris: &[VmapTri]) {
        let bits = |tris: &[VmapTri]| {
            tris.iter()
                .map(|t| (t.verts.map(|v| v.map(f32::to_bits)), t.class))
                .collect::<Vec<_>>()
        };
        let full = decode(&encode(tris)).unwrap();
        let shared = decode(&encode_shared_corners(tris)).unwrap();
        assert!(bits(&full) == bits(tris) && bits(&shared) == bits(tris));
    }

    // A fixed xorshift sequence keeps the random meshes reproducible.
    fn random(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    fn random_class(state: &mut u64) -> TriClass {
        let id = random(state) as u32;
        match random(state) % 3 {
            0 => TriClass::M2,
            1 => TriClass::Wmo {
                group_id: id,
                mogp_flags: random(state) as u32,
            },
            _ => TriClass::Liquid {
                group_id: id,
                magma: id.is_multiple_of(2),
            },
        }
    }

    #[test]
    fn both_formats_give_the_same_bits_for_random_meshes() {
        let mut state = 0x9e37_79b9_7f4a_7c15;
        for pool in [3u64, 8, 200, 254, 255, 256, 300, 5_000] {
            for count in [1usize, 2, 100, 444, 3_000] {
                // Any bit pattern, so NaN payloads, infinities and both zeros occur.
                let mut corners: Vec<[f32; 3]> = (0..pool)
                    .map(|_| std::array::from_fn(|_| f32::from_bits(random(&mut state) as u32)))
                    .collect();
                corners[0] = [0.0, -0.0, f32::NAN];
                corners[1] = [-0.0, 0.0, -f32::NAN];
                let mut class = TriClass::M2;
                let tris: Vec<VmapTri> = (0..count)
                    .map(|_| {
                        if random(&mut state).is_multiple_of(20) {
                            class = random_class(&mut state);
                        }
                        VmapTri {
                            verts: std::array::from_fn(|_| {
                                corners[(random(&mut state) % pool) as usize]
                            }),
                            class,
                        }
                    })
                    .collect();
                assert_formats_agree(&tris);
            }
        }
    }

    #[test]
    fn corners_and_runs_past_sixteen_bits_keep_the_same_bits() {
        let mut tris: Vec<VmapTri> = (0..70_000).map(|i| tri(i as f32, TriClass::M2)).collect();
        // The first corners stay in reach; the last ones are too far to name.
        tris.extend([tri(0.0, TriClass::M2), tri(60_000.0, TriClass::M2)]);
        tris.push(tri(60_000.0, TriClass::M2));
        assert_formats_agree(&tris);
    }

    // A closed building of about `faces` triangles that mimics how a WMO shares its corners.
    fn building(faces: usize) -> Vec<VmapTri> {
        let side = ((faces / 2) as f32).sqrt() as usize;
        let at = |i: usize, j: usize| {
            let (u, v) = (i as f32 / side as f32, j as f32 / side as f32);
            let (sin, cos) = (u * std::f32::consts::TAU).sin_cos();
            [1216.0 + 9.0 * cos, 1216.0 + 9.0 * sin, 40.0 + 20.0 * v]
        };
        let class = TriClass::Wmo {
            group_id: 3,
            mogp_flags: 0,
        };
        (0..side)
            .flat_map(|j| (0..side).map(move |i| (i, j)))
            .flat_map(|(i, j)| {
                let next = (i + 1) % side;
                let (a, b, c, d) = (at(i, j), at(next, j), at(next, j + 1), at(i, j + 1));
                [[a, b, c], [a, c, d]].map(|verts| VmapTri { verts, class })
            })
            .collect()
    }

    #[test]
    fn a_mesh_leaves_out_only_what_a_vertical_ray_misses() {
        use crate::spatial::MAP_COORD_MAX;
        use crate::terrain::{CELL_SIZE, QUAD};
        let mut state = 7;
        let mut left_out = 0;
        for _ in 0..4_000 {
            let mut near =
                |spread: f32| (random(&mut state) as f32 / u64::MAX as f32 - 0.5) * spread;
            let cell = [near(900.0), near(900.0)].map(|c| (c + 512.0) as u16);
            let square = [near(8.0), near(8.0)].map(|c| (c + 4.0).min(7.0) as u16);
            let high = [0, 1].map(|axis| {
                let corner = MAP_COORD_MAX - f32::from(cell[axis]) * CELL_SIZE;
                corner - f32::from(square[axis]) * QUAD
            });
            let low = high.map(|c| c - QUAD);
            let mut tris = Vec::new();
            for shape in 0..24 {
                let corner = [low[0] + near(60.0), low[1] + near(60.0), near(40.0)];
                let mut verts = [corner; 3];
                for v in &mut verts[1..] {
                    let along = near(50.0);
                    *v = match shape % 4 {
                        // Walls, also at an angle, where only rounding keeps the area from zero.
                        0 => [corner[0] + along, corner[1] + along * 0.3, near(40.0)],
                        1 => [corner[0], corner[1] + along, near(40.0)],
                        2 => [corner[0] + near(1.0), corner[1] + near(1.0), near(40.0)],
                        _ => [corner[0] + near(90.0), corner[1] + near(90.0), near(40.0)],
                    };
                }
                tris.push(VmapTri {
                    verts,
                    class: TriClass::M2,
                });
            }
            for tri in &tris {
                let mesh = Mesh::of((cell[0], cell[1]), &[*tri]);
                for step in 0..30 {
                    let mut x = low[0] + step as f32 / 29.0 * QUAD;
                    let mut y = low[1] + near(QUAD) + QUAD / 2.0;
                    // Points on the line through a wall are where rounding decides.
                    if step % 2 == 0 {
                        let [a, b, _] = tri.verts;
                        y = a[1] + (x - a[0]) * ((b[1] - a[1]) / (b[0] - a[0]));
                    }
                    let mut end = near(60.0);
                    // Points next to a corner are where the triangle ends.
                    if step % 4 == 1 {
                        let corner = tri.verts[step / 4 % 3];
                        (x, y) = (corner[0] + near(0.01), corner[1] + near(0.01));
                        end = corner[2] + near(1.0);
                    }
                    (x, y) = (x.clamp(low[0], high[0]), y.max(low[1]).min(high[1]));
                    for (top, bottom) in [
                        (50.0, -50.0),
                        (2.0, -10_000.0),
                        (-1.0, 11.0),
                        (end, near(60.0)),
                        (near(480.0), end),
                        (10_000.0, end),
                    ] {
                        let (a, b) = ([x, y, top], [x, y, bottom]);
                        if mesh.along(a, b).next().is_none() {
                            left_out += 1;
                            assert_eq!(segment_tri_hit(a, b, tri.verts), None, "{tri:?}");
                        }
                    }
                }
            }
        }
        assert!(left_out > 9_000_000, "{left_out}");
    }

    #[test]
    fn a_column_names_the_only_area_that_a_vertical_ray_in_it_can_find() {
        let mut state = 0x6a09_e667_f3bc_c909;
        let mut within = |range: f32| (random(&mut state) as u32) as f32 / u32::MAX as f32 * range;
        let floors: Vec<_> = (0..60)
            .map(|n| {
                let (x, y, z) = (within(30.0), within(30.0), within(20.0));
                let area = [0, 10, 20][n % 3];
                VmapTri {
                    verts: [[x, y, z], [x + 3.0, y, z], [x, y + 3.0, z]],
                    class: TriClass::Wmo {
                        group_id: area_group(n as u32, area).unwrap(),
                        mogp_flags: 0,
                    },
                }
            })
            .collect();
        let cell = crate::terrain::cell_index(15.0).unwrap();
        let mesh = Mesh::of((cell, cell), &floors);
        let (mut found, mut alone) = (0, 0);
        for _ in 0..4_000 {
            let (x, y) = (within(33.0), within(33.0));
            let hit = cast_ray_area(&mut |_, _| Some(&mesh), [x, y, 30.0], [x, y, -5.0]);
            let hit = hit.and_then(|info| info.area_id);
            found += usize::from(hit.is_some());
            for area in [10, 20] {
                if mesh.has_only_area(x, y, area) {
                    assert!(hit.is_none_or(|hit| hit == area), "{x} {y}");
                    alone += usize::from(hit.is_some());
                }
            }
        }
        assert!(found > 100 && alone > 100, "{found} {alone}");
    }

    #[test]
    fn the_nearest_of_many_triangles_stops_the_ray_and_the_first_of_equals_wins() {
        let floor = |size: f32, z: f32, group_id| VmapTri {
            verts: [[0.0, 0.0, z], [size, 0.0, z], [0.0, size, z]],
            class: TriClass::Wmo {
                group_id,
                mogp_flags: 0,
            },
        };
        let (top, bottom) = ([1.0, 1.0, 10.0], [1.0, 1.0, 0.0]);
        for count in 1..2 * LANES + 2 {
            for nearest in 0..count {
                let height = |at| if at == nearest { 8.0 } else { at as f32 * 0.25 };
                let mut tris: Vec<_> = (0..count)
                    .map(|at| floor(8.0, height(at), at as u32))
                    .collect();
                // A smaller floor comes first in the mesh.
                tris.push(floor(4.0, 8.0, 99));
                let hit = nearest_hit(
                    &mut |x, y| Some(Mesh::of((x, y), &tris)),
                    top,
                    bottom,
                    |_| true,
                );
                let alone = segment_tri_hit(top, bottom, tris[nearest].verts);
                assert_eq!(hit, alone.map(|t| (t, tris[nearest].class)));
            }
        }
    }

    #[test]
    fn a_closed_building_is_less_than_half_the_size_and_stops_the_same_rays() {
        let tris = building(444);
        assert_formats_agree(&tris);
        let (full, shared) = (encode(&tris), encode_shared_corners(&tris));
        assert!(shared.len() * 2 < full.len());
        let cells = [full, shared].map(|blob| decode(&blob).unwrap());
        for step in 0..64 {
            let (sin, cos) = (step as f32 * 0.1).sin_cos();
            let to = [1216.0 + 15.0 * cos, 1216.0 + 15.0 * sin, 50.0];
            let [a, b] = [&cells[0], &cells[1]].map(|tris| {
                let from = [1216.0, 1216.0, 45.0];
                cast_ray(
                    &mut |x, y| Some(Mesh::of((x, y), tris)),
                    from,
                    to,
                    RayFlavor::Los,
                )
            });
            assert!(a.is_some());
            assert_eq!(a, b);
        }
    }

    #[test]
    #[ignore = "a benchmark; docs/operations/vmap-rollout.md#query-time has the command"]
    fn collision_query_time() {
        use std::hint::black_box;
        use std::time::Instant;
        for faces in [100usize, 444, 4_000] {
            let tris = building(faces);
            let shards = |encode: fn(&[VmapTri]) -> Vec<u8>| -> Vec<Vec<u8>> {
                tris.chunks(444).map(encode).collect()
            };
            for (name, blobs) in [
                ("full corners", shards(encode)),
                ("shared corners", shards(encode_shared_corners)),
            ] {
                let rounds = 2_000_000 / tris.len();
                let start = Instant::now();
                for _ in 0..rounds {
                    // Copy the bytes first, as a row read does.
                    black_box(cast_ray(
                        &mut |x, y| {
                            let mut cell = Vec::new();
                            for blob in &blobs {
                                cell.append(&mut decode(&black_box(blob).clone()).unwrap());
                            }
                            Some(Mesh::of((x, y), &cell))
                        },
                        [1216.0, 1216.0, 45.0],
                        [1217.0, 1216.0, 45.0],
                        RayFlavor::Los,
                    ));
                }
                println!(
                    "{name}: {} triangles, {} bytes, {:.2} us per query",
                    tris.len(),
                    blobs.iter().map(Vec::len).sum::<usize>(),
                    start.elapsed().as_secs_f64() * 1e6 / rounds as f64
                );
            }
        }
    }

    fn wall_cell(class: TriClass) -> (u16, u16, Vec<VmapTri>) {
        use crate::spatial::MAP_COORD_MAX;
        use crate::terrain::CELL_SIZE;
        let (cx, cy): (u16, u16) = (500, 500);
        let x_hi = MAP_COORD_MAX - cx as f32 * CELL_SIZE;
        let x_lo = x_hi - CELL_SIZE;
        let wall_y = MAP_COORD_MAX - (cy as f32 * CELL_SIZE + CELL_SIZE / 2.0);
        let tris = vec![
            VmapTri {
                verts: [
                    [x_lo, wall_y, 0.0],
                    [x_hi, wall_y, 0.0],
                    [x_lo, wall_y, 10.0],
                ],
                class,
            },
            VmapTri {
                verts: [
                    [x_hi, wall_y, 0.0],
                    [x_hi, wall_y, 10.0],
                    [x_lo, wall_y, 10.0],
                ],
                class,
            },
        ];
        (cx, cy, tris)
    }

    #[test]
    fn a_ray_through_a_wall_hits_with_a_plausible_first_hit_point() {
        let (cx, cy, tris) = wall_cell(TriClass::Wmo {
            group_id: 1,
            mogp_flags: 0,
        });
        let mut fetch =
            |fx: u16, fy: u16| (fx == cx && fy == cy).then(|| Mesh::of((fx, fy), &tris));
        let wall_y = tris[0].verts[0][1];
        let mid_x = tris[0].verts[0][0].midpoint(tris[0].verts[1][0]);
        let start = [mid_x, wall_y - 20.0, 5.0];
        let end = [mid_x, wall_y + 20.0, 5.0];
        let hit = cast_ray(&mut fetch, start, end, RayFlavor::Collision);
        let p = hit.expect("segment through the wall must hit");
        assert!(
            (p[1] - wall_y).abs() < 1e-2,
            "hit y should sit on the wall: {p:?}"
        );
        assert!(
            (p[2] - 5.0).abs() < 1e-2,
            "hit z should match the segment's height: {p:?}"
        );
    }

    #[test]
    fn a_clear_segment_misses() {
        let (cx, cy, tris) = wall_cell(TriClass::Wmo {
            group_id: 1,
            mogp_flags: 0,
        });
        let mut fetch =
            |fx: u16, fy: u16| (fx == cx && fy == cy).then(|| Mesh::of((fx, fy), &tris));
        let wall_y = tris[0].verts[0][1];
        let start = [tris[0].verts[0][0], wall_y - 20.0, 5.0];
        let end = [tris[0].verts[0][0], wall_y - 10.0, 5.0];
        assert_eq!(cast_ray(&mut fetch, start, end, RayFlavor::Collision), None);
    }

    #[test]
    fn a_nearer_hit_in_a_later_cell_beats_a_farther_hit_duplicated_into_an_earlier_cell() {
        use crate::spatial::MAP_COORD_MAX;
        use crate::terrain::CELL_SIZE;
        let (cx_a, cy): (u16, u16) = (500, 500);
        let cx_b = cx_a + 1;
        let x_hi_a = MAP_COORD_MAX - cx_a as f32 * CELL_SIZE;
        let y_world = MAP_COORD_MAX - (cy as f32 * CELL_SIZE + CELL_SIZE / 2.0);

        fn wall_at(x: f32, y_world: f32, class: TriClass) -> VmapTri {
            VmapTri {
                verts: [
                    [x, y_world - 50.0, 0.0],
                    [x, y_world + 50.0, 0.0],
                    [x, y_world - 50.0, 50.0],
                ],
                class,
            }
        }
        let wmo = |id| TriClass::Wmo {
            group_id: id,
            mogp_flags: 0,
        };
        let x_far = x_hi_a - CELL_SIZE - 20.0;
        let x_near = x_hi_a - CELL_SIZE - 5.0;
        let far_wall = wall_at(x_far, y_world, wmo(1));
        let near_wall = wall_at(x_near, y_world, wmo(2));

        let cell_a_tris = vec![far_wall];
        let cell_b_tris = vec![far_wall, near_wall];
        let mut fetch = |fx: u16, fy: u16| {
            if fx == cx_a && fy == cy {
                Some(Mesh::of((fx, fy), &cell_a_tris))
            } else if fx == cx_b && fy == cy {
                Some(Mesh::of((fx, fy), &cell_b_tris))
            } else {
                None
            }
        };
        let start = [x_hi_a - 1.0, y_world, 5.0];
        let end = [x_far - 10.0, y_world, 5.0];
        let hit = cast_ray(&mut fetch, start, end, RayFlavor::Collision)
            .expect("segment must hit something");
        assert!(
            (hit[0] - x_near).abs() < 1e-2,
            "must report the nearer obstruction (x={x_near}), not the farther duplicate found \
             in the earlier cell: {hit:?}"
        );
    }

    #[test]
    fn a_doodad_blocks_the_collision_ray_but_not_the_los_ray() {
        let (cx, cy, tris) = wall_cell(TriClass::M2);
        let mut fetch =
            |fx: u16, fy: u16| (fx == cx && fy == cy).then(|| Mesh::of((fx, fy), &tris));
        let wall_y = tris[0].verts[0][1];
        let mid_x = tris[0].verts[0][0].midpoint(tris[0].verts[1][0]);
        let start = [mid_x, wall_y - 20.0, 5.0];
        let end = [mid_x, wall_y + 20.0, 5.0];
        assert!(cast_ray(&mut fetch, start, end, RayFlavor::Collision).is_some());
        assert_eq!(cast_ray(&mut fetch, start, end, RayFlavor::Los), None);
    }

    fn floor_cell(group_id: u32, mogp_flags: u32) -> (u16, u16, Vec<VmapTri>) {
        use crate::spatial::MAP_COORD_MAX;
        use crate::terrain::CELL_SIZE;
        let (cx, cy): (u16, u16) = (500, 500);
        let x_hi = MAP_COORD_MAX - cx as f32 * CELL_SIZE;
        let x_lo = x_hi - CELL_SIZE;
        let y_hi = MAP_COORD_MAX - cy as f32 * CELL_SIZE;
        let y_lo = y_hi - CELL_SIZE;
        let class = TriClass::Wmo {
            group_id,
            mogp_flags,
        };
        let tris = vec![
            VmapTri {
                verts: [[x_lo, y_lo, 10.0], [x_hi, y_lo, 10.0], [x_lo, y_hi, 10.0]],
                class,
            },
            VmapTri {
                verts: [[x_hi, y_lo, 10.0], [x_hi, y_hi, 10.0], [x_lo, y_hi, 10.0]],
                class,
            },
        ];
        (cx, cy, tris)
    }

    #[test]
    fn area_probe_distinguishes_stacked_groups_and_legacy_floors() {
        assert_eq!(group_area(7), None);
        assert_eq!(area_group(65536, 2), None);
        let (cx, cy, mut floors) = floor_cell(area_group(893, 2104).unwrap(), 0);
        let (_, _, mut upper) = floor_cell(area_group(894, 2105).unwrap(), 0);
        for tri in &mut upper {
            for point in &mut tri.verts {
                point[2] += 6.0;
            }
        }
        floors.extend(upper);
        let x = floors[0].verts[0][0].midpoint(floors[0].verts[1][0]);
        let y = floors[0].verts[0][1].midpoint(floors[0].verts[2][1]);
        let decoded = decode(&encode(&floors)).unwrap();
        let mut fetch = |fx, fy| (fx == cx && fy == cy).then(|| Mesh::of((fx, fy), &decoded));
        for (z, group, area) in [(10., 893, 2104), (16., 894, 2105)] {
            let info = cast_ray_area(&mut fetch, [x, y, z + 2.], [x, y, z - 10.]).unwrap();
            assert_eq!((info.group_id, info.area_id), (group, Some(area)));
        }
    }

    #[test]
    fn only_the_outdoor_bit_decides_a_found_group() {
        assert!(
            group_is_indoor(0),
            "neither bit set — a found group is indoor"
        );
        assert!(
            group_is_indoor(0x2000),
            "0x2000 is not the outdoor bit and must not make a group outdoor"
        );
        assert!(!group_is_indoor(WMO_GROUP_OUTDOOR_FLAG));
        assert!(
            !group_is_indoor(WMO_GROUP_OUTDOOR_FLAG | 0x2000),
            "the outdoor bit wins whatever else is set"
        );
    }

    #[test]
    fn a_probe_no_longer_than_the_area_budget_misses_a_distant_floor() {
        let (cx, cy, tris) = floor_cell(3, 0);
        let mut fetch =
            |fx: u16, fy: u16| (fx == cx && fy == cy).then(|| Mesh::of((fx, fy), &tris));
        let x = tris[0].verts[0][0].midpoint(tris[0].verts[1][0]);
        let y = tris[0].verts[0][1].midpoint(tris[0].verts[2][1]);
        let stand_z = 10.0 + AREA_PROBE_DOWN_YD * 3.0;
        assert_eq!(
            cast_ray_area(
                &mut fetch,
                [x, y, stand_z],
                [x, y, stand_z - AREA_PROBE_DOWN_YD]
            ),
            None,
            "a point well above a floor must not be reported as inside its group"
        );
        assert!(
            cast_ray_area(&mut fetch, [x, y, stand_z], [x, y, stand_z - 200.0]).is_some(),
            "the long ray/floor budget WOULD have found it — that is exactly the bug"
        );
    }

    #[test]
    fn a_probe_over_an_indoor_group_floor_reports_indoor_and_its_group() {
        let (cx, cy, tris) = floor_cell(7, 0);
        let mut fetch =
            |fx: u16, fy: u16| (fx == cx && fy == cy).then(|| Mesh::of((fx, fy), &tris));
        let x = tris[0].verts[0][0].midpoint(tris[0].verts[1][0]);
        let y = tris[0].verts[0][1].midpoint(tris[0].verts[2][1]);
        let above = [x, y, 15.0];
        let below = [x, y, -5.0];
        let info = cast_ray_area(&mut fetch, above, below).expect("probe must hit the floor");
        assert_eq!(info.group_id, 7);
        assert!(info.indoor, "outdoor bit unset — must report indoor");
        assert!((info.point[2] - 10.0).abs() < 1e-2);
    }

    #[test]
    fn a_probe_over_an_outdoor_group_floor_reports_not_indoor() {
        let (cx, cy, tris) = floor_cell(9, WMO_GROUP_OUTDOOR_FLAG);
        let mut fetch =
            |fx: u16, fy: u16| (fx == cx && fy == cy).then(|| Mesh::of((fx, fy), &tris));
        let x = tris[0].verts[0][0].midpoint(tris[0].verts[1][0]);
        let y = tris[0].verts[0][1].midpoint(tris[0].verts[2][1]);
        let info = cast_ray_area(&mut fetch, [x, y, 15.0], [x, y, -5.0])
            .expect("probe must hit the floor");
        assert_eq!(info.group_id, 9);
        assert!(!info.indoor, "outdoor bit set — must not report indoor");
    }

    #[test]
    fn a_probe_with_no_wmo_geometry_in_range_finds_no_area() {
        let mut fetch = |_fx: u16, _fy: u16| None::<Mesh>;
        assert_eq!(
            cast_ray_area(&mut fetch, [0.0, 0.0, 15.0], [0.0, 0.0, -5.0]),
            None
        );
    }

    #[test]
    fn a_doodad_alone_never_produces_area_info() {
        let (cx, cy, tris) = wall_cell(TriClass::M2);
        let mut fetch =
            |fx: u16, fy: u16| (fx == cx && fy == cy).then(|| Mesh::of((fx, fy), &tris));
        let wall_y = tris[0].verts[0][1];
        let mid_x = tris[0].verts[0][0].midpoint(tris[0].verts[1][0]);
        assert_eq!(
            cast_ray_area(
                &mut fetch,
                [mid_x, wall_y - 20.0, 5.0],
                [mid_x, wall_y + 20.0, 5.0]
            ),
            None
        );
    }
}
