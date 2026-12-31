//! Cell-local copies of Detour polygons. The high half of an id identifies
//! the ADT and the low half is the one-based polygon number within the tile.
pub type Point = [f32; 3];

#[derive(Clone, Debug)]
pub struct Polygon {
    pub id: u32,
    pub climb: f32,
    pub vertices: Vec<Point>,
    /// One Detour neighbour per edge. Zero is a wall, bit 15 a tile portal.
    pub neighbours: Vec<u16>,
    pub detail: Vec<Point>,
    pub triangles: Vec<[u8; 4]>,
}

impl Polygon {
    pub fn append(&self, bytes: &mut Vec<u8>) {
        bytes.extend(self.id.to_le_bytes());
        bytes.extend(self.climb.to_le_bytes());
        bytes.extend([
            self.vertices.len() as u8,
            self.detail.len() as u8,
            self.triangles.len() as u8,
        ]);
        for p in self.vertices.iter().chain(&self.detail) {
            for coord in p {
                bytes.extend(coord.to_le_bytes());
            }
        }
        for n in &self.neighbours {
            bytes.extend(n.to_le_bytes());
        }
        for t in &self.triangles {
            bytes.extend(t);
        }
    }

    pub fn read(bytes: &mut &[u8]) -> Option<Self> {
        let stored = Stored::read(bytes)?;
        let (n, d) = (stored.sides(), stored.detail());
        let polygon = Self {
            id: stored.id,
            climb: stored.climb,
            vertices: (0..n).map(|i| stored.vertex(i)).collect(),
            neighbours: (0..n).map(|i| stored.neighbour(i)).collect(),
            detail: (n..n + d).map(|i| stored.vertex(i)).collect(),
            triangles: stored.triangles().collect(),
        };
        let points = polygon.vertices.iter().chain(&polygon.detail);
        let valid = polygon.climb.is_finite()
            && polygon.climb >= 0.0
            && points.flatten().all(|c| c.is_finite());
        valid.then_some(polygon)
    }
}

/// A polygon where it lies in its cell, for a reader that needs few of them. That its numbers are
/// finite, [`Polygon::read`] has checked when the cell was stored.
#[derive(Clone, Copy)]
pub struct Stored<'a> {
    pub id: u32,
    pub climb: f32,
    points: &'a [[u8; 12]],
    neighbours: &'a [[u8; 2]],
    triangles: &'a [[u8; 4]],
}

impl<'a> Stored<'a> {
    pub fn read(bytes: &mut &'a [u8]) -> Option<Self> {
        fn take<'a, const N: usize>(input: &mut &'a [u8], count: usize) -> Option<&'a [[u8; N]]> {
            let (part, rest) = input.split_at_checked(N * count)?;
            *input = rest;
            Some(part.as_chunks().0)
        }
        let id = u32::from_le_bytes(take(bytes, 1)?[0]);
        let climb = f32::from_le_bytes(take(bytes, 1)?[0]);
        let [n, d, t] = take(bytes, 1)?[0].map(usize::from);
        (3..=6).contains(&n).then_some(())?;
        let polygon = Self {
            id,
            climb,
            points: take(bytes, n + d)?,
            neighbours: take(bytes, n)?,
            triangles: take(bytes, t)?,
        };
        let mut corners = polygon.triangles.iter().flat_map(|t| &t[..3]);
        corners.all(|&i| usize::from(i) < n + d).then_some(polygon)
    }

    pub fn sides(&self) -> usize {
        self.neighbours.len()
    }

    fn detail(&self) -> usize {
        self.points.len() - self.sides()
    }

    /// The corners of the outline, then the points of the detail triangles.
    pub fn vertex(&self, i: usize) -> Point {
        let coord = |at| f32::from_le_bytes(std::array::from_fn(|j| self.points[i][at + j]));
        [coord(0), coord(4), coord(8)]
    }

    pub fn vertices(&self) -> impl Iterator<Item = Point> + Clone + use<'a, '_> {
        (0..self.sides()).map(|i| self.vertex(i))
    }

    pub fn neighbour(&self, i: usize) -> u16 {
        u16::from_le_bytes(self.neighbours[i])
    }

    pub fn triangles(&self) -> impl Iterator<Item = [u8; 4]> + use<'a> {
        self.triangles.iter().copied()
    }
}

/// Version one contains ordinary polygons only. Version two appends a
/// separate steep section so rays and random walks can skip it entirely.
pub fn cell_bytes(ordinary: &[u8], steep: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(5 + ordinary.len() + steep.len());
    if steep.is_empty() {
        bytes.push(1);
    } else {
        bytes.push(2);
        bytes.extend(u32::try_from(ordinary.len()).ok()?.to_le_bytes());
    }
    bytes.extend_from_slice(ordinary);
    bytes.extend_from_slice(steep);
    Some(bytes)
}

pub fn cell_sections(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    match bytes.split_first()? {
        (1, body) => Some((body, &[])),
        (2, body) => {
            let (size, body) = body.split_at_checked(4)?;
            body.split_at_checked(u32::from_le_bytes(size.try_into().ok()?) as usize)
        }
        _ => None,
    }
}

#[test]
fn a_triangle_names_only_points_that_exist() {
    let reads = |corner| {
        let polygon = Polygon {
            id: 1,
            climb: 1.0,
            vertices: vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            neighbours: vec![0; 3],
            detail: Vec::new(),
            triangles: vec![[0, 1, corner, 0]],
        };
        let mut bytes = Vec::new();
        polygon.append(&mut bytes);
        Stored::read(&mut &bytes[..]).is_some()
    };
    assert!(reads(2));
    assert!(!reads(3));
}

#[test]
fn legacy_cells_and_steep_sections_are_unambiguous() {
    assert_eq!(cell_bytes(&[7], &[]).unwrap(), [1, 7]);
    assert_eq!(cell_sections(&[1, 7]).unwrap(), (&[7][..], &[][..]));
    for ordinary in [&[][..], &[7, 8][..]] {
        let cell = cell_bytes(ordinary, &[9]).unwrap();
        assert_eq!(cell_sections(&cell).unwrap(), (ordinary, &[9][..]));
    }
    assert!(cell_sections(&[2, 4, 0, 0]).is_none());
    assert!(cell_sections(&[2, 4, 0, 0, 0, 9]).is_none());
}
