use lyracore_shared::nav::{derive_cell, find_leg_ex, sub_center, walk_get, NavCellData, WALK_DIM};
use lyracore_shared::terrain::cell_index;
use lyracore_shared::vmap::{TriClass, VmapTri};

const PLATE_Z: f32 = 59.5;
const STREET_Z: f32 = PLATE_Z + 35.0;
const WATER_Z: f32 = STREET_Z - 2.0;
const BED_Z: f32 = WATER_Z - 9.0;
const WMO: TriClass = TriClass::Wmo {
    group_id: 0,
    mogp_flags: 0,
};
const WATER: TriClass = TriClass::Liquid {
    group_id: 0,
    magma: false,
};
const EDGE: usize = WALK_DIM - 1;

fn cell() -> (u16, u16) {
    (cell_index(-8913.0).unwrap(), cell_index(554.0).unwrap())
}

fn at(nx: usize, ny: usize) -> (f32, f32) {
    let (cx, cy) = cell();
    (sub_center(cx, nx, WALK_DIM), sub_center(cy, ny, WALK_DIM))
}

/// A level rectangle that covers the nodes from `a` to `b`, both included.
fn level(a: (usize, usize), b: (usize, usize), z: f32, class: TriClass) -> [VmapTri; 2] {
    let half = 0.27;
    let ((x1, y1), (x0, y0)) = (at(a.0, a.1), at(b.0, b.1));
    let (x0, y0, x1, y1) = (x0 - half, y0 - half, x1 + half, y1 + half);
    [
        VmapTri {
            verts: [[x0, y0, z], [x1, y0, z], [x1, y1, z]],
            class,
        },
        VmapTri {
            verts: [[x0, y0, z], [x1, y1, z], [x0, y1, z]],
            class,
        },
    ]
}

fn wall(nx: usize, ny: (usize, usize), low: f32, high: f32) -> [VmapTri; 2] {
    let ((x, y0), (_, y1)) = (at(nx, ny.0), at(nx, ny.1));
    [
        VmapTri {
            verts: [[x, y0, low], [x, y1, low], [x, y1, high]],
            class: WMO,
        },
        VmapTri {
            verts: [[x, y0, low], [x, y1, high], [x, y0, high]],
            class: WMO,
        },
    ]
}

fn derive(heights: &[f32], triangles: &[VmapTri]) -> Option<NavCellData> {
    let (cx, cy) = cell();
    derive_cell(cx, cy, Some(heights), triangles)
}

/// The waypoints of a complete route inside the cell.
fn route(data: &NavCellData, from: (usize, usize), to: (usize, usize)) -> Option<usize> {
    let here = cell();
    let mut fetch = |x, y| ((x, y) == here).then(|| data.clone());
    let (path, _, complete) = find_leg_ex(&mut fetch, at(from.0, from.1), at(to.0, to.1), 16_384)?;
    complete.then_some(path.len())
}

/// Two streets with a canal between them, and whatever stands over the canal.
fn canal(over: &[VmapTri]) -> NavCellData {
    let mut triangles = Vec::new();
    triangles.extend(level((0, 0), (19, EDGE), STREET_Z, WMO));
    triangles.extend(level((44, 0), (EDGE, EDGE), STREET_Z, WMO));
    triangles.extend(level((20, 0), (43, EDGE), BED_Z, WMO));
    triangles.extend(level((20, 0), (43, EDGE), WATER_Z, WATER));
    triangles.extend(over);
    derive(&[PLATE_Z; 145], &triangles).expect("the streets and the canal form a cell")
}

#[test]
fn a_wall_on_a_street_far_above_flat_terrain_needs_a_detour() {
    let mut triangles = level((0, 0), (EDGE, EDGE), STREET_Z, WMO).to_vec();
    triangles.extend(wall(32, (0, 40), STREET_Z - 1.0, STREET_Z + 12.0));
    let data = derive(&[PLATE_Z; 145], &triangles).expect("the street has a cell");
    assert!(!walk_get(&data.walk, 32, 20), "the wall blocks");
    assert!(walk_get(&data.walk, 10, 20), "the street is open");
    assert!(route(&data, (10, 20), (54, 20)).expect("a way around the wall") > 1);
}

#[test]
fn a_bridge_carries_the_route_across_a_canal() {
    let deck = level((20, 26), (43, 38), STREET_Z + 0.3, WMO);
    let underside = level((20, 26), (43, 38), STREET_Z - 1.5, WMO);
    let data = canal(&[deck, underside].concat());
    assert!(
        route(&data, (10, 32), (54, 32)).is_some(),
        "over the bridge"
    );
    assert!(
        route(&data, (10, 32), (32, 8)).is_none(),
        "the canal stays below the street"
    );
}

#[test]
fn a_canal_without_a_bridge_separates_its_streets() {
    assert!(route(&canal(&[]), (10, 32), (54, 32)).is_none());
}

#[test]
fn a_roof_high_over_a_canal_is_not_a_bridge() {
    let roof = level((20, 0), (43, 31), WATER_Z + 19.0, WMO);
    let data = canal(&roof);
    assert!(
        route(&data, (32, 8), (32, 56)).is_some(),
        "the canal continues under the roof"
    );
}

#[test]
fn a_high_floor_leaves_uneven_terrain_as_the_ground() {
    let mut heights = [PLATE_Z; 145];
    heights[72] += 0.5;
    let mut triangles = level((0, 0), (EDGE, EDGE), STREET_Z, WMO).to_vec();
    triangles.extend(wall(32, (0, 40), STREET_Z - 1.0, STREET_Z + 12.0));
    assert!(derive(&heights, &triangles).is_none());
}
