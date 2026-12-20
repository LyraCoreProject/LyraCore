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
        fn take<const N: usize>(input: &mut &[u8]) -> Option<[u8; N]> {
            let (head, tail) = input.split_at_checked(N)?;
            *input = tail;
            head.try_into().ok()
        }
        let id = u32::from_le_bytes(take(bytes)?);
        let climb = f32::from_le_bytes(take(bytes)?);
        let [n, d, t] = take(bytes)?;
        if !(3..=6).contains(&n) || !climb.is_finite() || climb < 0.0 {
            return None;
        }
        let mut point = || {
            let mut p = [0.0; 3];
            for c in &mut p {
                *c = f32::from_le_bytes(take(bytes)?);
                if !c.is_finite() {
                    return None;
                }
            }
            Some(p)
        };
        let vertices = (0..n).map(|_| point()).collect::<Option<_>>()?;
        let detail = (0..d).map(|_| point()).collect::<Option<_>>()?;
        let neighbours = (0..n)
            .map(|_| Some(u16::from_le_bytes(take(bytes)?)))
            .collect::<Option<_>>()?;
        let mut triangles = Vec::new();
        for _ in 0..t {
            let tri: [u8; 4] = take(bytes)?;
            if tri[..3]
                .iter()
                .any(|&i| usize::from(i) >= usize::from(n) + usize::from(d))
            {
                return None;
            }
            triangles.push(tri);
        }
        Some(Self {
            id,
            climb,
            vertices,
            neighbours,
            detail,
            triangles,
        })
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
