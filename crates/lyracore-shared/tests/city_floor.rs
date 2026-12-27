use lyracore_shared::nav::{
    burial, derive_cell, derive_cell_on, find_leg_ex, has_los, raised_cells, sub_center, walk_get,
    Burial, NavCellData, WALK_DIM,
};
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

/// Two streets with water between them, and whatever stands over or under the water.
fn canal_without_bed(rest: &[VmapTri]) -> NavCellData {
    let mut triangles = Vec::new();
    triangles.extend(level((0, 0), (19, EDGE), STREET_Z, WMO));
    triangles.extend(level((44, 0), (EDGE, EDGE), STREET_Z, WMO));
    triangles.extend(level((20, 0), (43, EDGE), WATER_Z, WATER));
    triangles.extend(rest);
    derive(&[PLATE_Z; 145], &triangles).expect("the streets and the canal form a cell")
}

fn canal(over: &[VmapTri]) -> NavCellData {
    let bed = level((20, 0), (43, EDGE), BED_Z, WMO);
    canal_without_bed(&[&bed, over].concat())
}

/// A bridge at street height with its underside.
fn bridge() -> Vec<VmapTri> {
    let deck = level((20, 26), (43, 38), STREET_Z + 0.3, WMO);
    let underside = level((20, 26), (43, 38), STREET_Z - 1.5, WMO);
    [deck, underside].concat()
}

/// A floor over the whole cell with a wall on it, `height` yards above flat terrain.
fn walled_floor(height: f32) -> Vec<VmapTri> {
    let z = PLATE_Z + height;
    let mut triangles = level((0, 0), (EDGE, EDGE), z, WMO).to_vec();
    triangles.extend(wall(32, (0, 40), z - 1.0, z + 12.0));
    triangles
}

fn sees(data: &NavCellData, z: f32, from: (usize, usize), to: (usize, usize)) -> bool {
    let here = cell();
    let mut fetch = |x, y| ((x, y) == here).then(|| data.clone());
    let ((ax, ay), (bx, by)) = (at(from.0, from.1), at(to.0, to.1));
    has_los(&mut fetch, (ax, ay, z), (bx, by, z))
}

#[test]
fn a_wall_on_a_street_far_above_flat_terrain_needs_a_detour() {
    let data = derive(&[PLATE_Z; 145], &walled_floor(35.0)).expect("the street has a cell");
    assert!(!walk_get(&data.walk, 32, 20), "the wall blocks");
    assert!(walk_get(&data.walk, 10, 20), "the street is open");
    assert!(route(&data, (10, 20), (54, 20)).expect("a way around the wall") > 1);
}

#[test]
fn a_wall_on_a_raised_street_blocks_sight() {
    for height in [35.0, 190.0] {
        let data = derive(&[PLATE_Z; 145], &walled_floor(height)).expect("the street has a cell");
        let z = PLATE_Z + height;
        assert!(!sees(&data, z, (10, 20), (54, 20)), "{height}: the wall");
        assert!(sees(&data, z, (10, 54), (54, 54)), "{height}: the street");
    }
}

#[test]
fn a_street_with_an_underside_is_open() {
    let street = level((0, 0), (EDGE, EDGE), STREET_Z, WMO);
    let underside = level((0, 0), (EDGE, EDGE), STREET_Z - 1.5, WMO);
    let post = wall(50, (50, 55), STREET_Z, STREET_Z + 3.0);
    let data = derive(&[PLATE_Z; 145], &[street, underside, post].concat()).expect("a cell");
    assert_eq!(route(&data, (10, 20), (54, 20)), Some(1));
}

#[test]
fn a_street_runs_straight_over_a_cellar() {
    let mut triangles = walled_floor(35.0);
    triangles.extend(level((10, 45), (30, 60), STREET_Z - 8.0, WMO));
    let data = derive(&[PLATE_Z; 145], &triangles).expect("the street has a cell");
    assert_eq!(route(&data, (4, 52), (58, 52)), Some(1));
}

#[test]
fn an_upper_storey_leaves_the_street_as_the_ground() {
    let mut triangles = walled_floor(35.0);
    triangles.extend(level((10, 45), (30, 60), STREET_Z + 5.0, WMO));
    let data = derive(&[PLATE_Z; 145], &triangles).expect("the street has a cell");
    assert_eq!(route(&data, (4, 52), (58, 52)), Some(1));
}

#[test]
fn a_bridge_carries_the_route_across_a_canal() {
    for data in [canal(&bridge()), canal_without_bed(&bridge())] {
        assert!(
            route(&data, (10, 32), (54, 32)).is_some(),
            "over the bridge"
        );
        assert!(
            route(&data, (10, 32), (32, 8)).is_none(),
            "the canal stays below the street"
        );
    }
}

#[test]
fn a_roof_over_a_bridge_leaves_the_deck_as_the_ground() {
    let roof = level((20, 20), (43, 44), WATER_Z + 9.0, WMO);
    let data = canal(&[&bridge()[..], &roof].concat());
    assert!(route(&data, (10, 32), (54, 32)).is_some());
}

#[test]
fn a_wall_blocks_on_a_bridge_high_over_the_water() {
    let deck_z = WATER_Z + 7.0;
    let deck = level((20, 26), (43, 38), deck_z, WMO);
    let data = canal(&[deck, wall(32, (26, 38), deck_z, deck_z + 3.0)].concat());
    assert!(!walk_get(&data.walk, 32, 32));
}

#[test]
fn a_canal_without_a_bridge_separates_its_streets() {
    assert!(route(&canal(&[]), (10, 32), (54, 32)).is_none());
}

#[test]
fn a_roof_high_over_a_canal_is_not_a_bridge() {
    let roof = level((20, 0), (43, 31), WATER_Z + 12.0, WMO);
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
    assert!(derive(&heights, &walled_floor(35.0)).is_none());
}

#[test]
fn a_floor_within_ten_yards_leaves_flat_terrain_as_the_ground() {
    assert!(derive(&[PLATE_Z; 145], &walled_floor(8.0)).is_none());
    assert!(derive(&[PLATE_Z; 145], &walled_floor(12.0)).is_some());
}

#[test]
fn a_lone_platform_leaves_flat_terrain_as_the_ground() {
    let z = PLATE_Z + 12.0;
    let mut triangles = level((20, 20), (44, 44), z, WMO).to_vec();
    triangles.extend(wall(32, (20, 44), z, z + 5.0));
    assert!(derive(&[PLATE_Z; 145], &triangles).is_none());
}

#[test]
fn a_building_that_stands_on_flat_terrain_leaves_it_as_the_ground() {
    let mut triangles = walled_floor(12.0);
    triangles.extend(wall(5, (5, 8), PLATE_Z - 1.0, PLATE_Z + 12.0));
    let data = derive(&[PLATE_Z; 145], &triangles).expect("the post forms a cell");
    assert!(!walk_get(&data.walk, 5, 6), "the post blocks");
    assert!(walk_get(&data.walk, 32, 20), "the wall is overhead");
}

#[test]
fn a_cell_without_terrain_heights_keeps_its_lowest_model_point_as_the_ground() {
    let (cx, cy) = cell();
    let mut triangles = walled_floor(35.0);
    triangles.push(VmapTri {
        verts: [
            [0.0, 0.0, PLATE_Z],
            [1.0, 0.0, PLATE_Z],
            [0.0, 1.0, PLATE_Z],
        ],
        class: WMO,
    });
    assert!(derive_cell(cx, cy, None, &triangles).is_none());
}

/// Terrain that rises 16 yards along the cell, as the foot of a buried hill does.
fn slope() -> [f32; 145] {
    std::array::from_fn(|i| PLATE_Z + (i / 17) as f32 * 2.0)
}

#[test]
fn a_street_over_a_buried_slope_is_the_ground_beside_a_raised_cell() {
    let (cx, cy) = cell();
    let street = walled_floor(35.0);
    let data = derive_cell_on(cx, cy, Some(&slope()), &street, true).expect("a cell");
    assert!(!walk_get(&data.walk, 32, 20), "the wall blocks");
    assert_eq!(route(&data, (4, 52), (58, 52)), Some(1));
}

#[test]
fn a_slope_with_a_model_near_it_is_in_use() {
    let (cx, cy) = cell();
    let mut models = walled_floor(35.0);
    assert_eq!(burial(cx, cy, &slope(), &models), Some(Burial::Slope));
    models.extend(wall(5, (5, 8), PLATE_Z + 20.0, PLATE_Z + 30.0));
    assert_eq!(burial(cx, cy, &slope(), &models), None);
}

#[test]
fn only_slopes_that_a_plate_reaches_are_raised() {
    let burials = [
        ((10, 10), Burial::Plate),
        ((11, 11), Burial::Slope),
        ((12, 11), Burial::Slope),
        ((14, 11), Burial::Slope),
    ];
    let raised = raised_cells(&burials.into());
    assert_eq!(raised, [(10, 10), (11, 11), (12, 11)].into());
}
