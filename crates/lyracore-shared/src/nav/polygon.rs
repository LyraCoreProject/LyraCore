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
