use lyracore_shared::nav::{
    derive_cell, derive_cell_on, find_leg_ex, has_los, high_floors, raised_grounds, sub_center,
    walk_get, HighFloors, NavCellData, RaisedGround, WALK_DIM,
};
use lyracore_shared::terrain::{cell_index, CELL_SIZE};
use lyracore_shared::vmap::{TriClass, VmapTri};
use std::collections::HashMap;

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

fn underside(a: (usize, usize), b: (usize, usize), z: f32) -> [VmapTri; 2] {
    level(a, b, z, WMO).map(|mut triangle| {
        triangle.verts.swap(1, 2);
        triangle
    })
}

fn floors_in(cell: (u16, u16), heights: &[f32], triangles: &[VmapTri]) -> Option<HighFloors> {
    high_floors(cell.0, cell.1, heights, triangles)
}

fn shifted(triangles: &[VmapTri], (cells_x, cells_y): (u16, u16)) -> Vec<VmapTri> {
    let mut triangles = triangles.to_vec();
    for vertex in triangles.iter_mut().flat_map(|t| &mut t.verts) {
        vertex[0] -= f32::from(cells_x) * CELL_SIZE;
        vertex[1] -= f32::from(cells_y) * CELL_SIZE;
    }
    triangles
}

/// The ground of the cell in a city whose plate continues in the next cell.
fn ground_beside(next: &[VmapTri], heights: &[f32], triangles: &[VmapTri]) -> Option<RaisedGround> {
    let (cx, cy) = cell();
    let next = floors_in((cx + 1, cy), &[PLATE_Z; 145], next).expect("the city goes on");
    let mut cells = HashMap::from([((cx + 1, cy), next)]);
    cells.extend(floors_in((cx, cy), heights, triangles).map(|floors| ((cx, cy), floors)));
    raised_grounds(cells).remove(&(cx, cy))
}

fn derive(heights: &[f32], triangles: &[VmapTri]) -> Option<NavCellData> {
    let (cx, cy) = cell();
    let far_above = level((0, 0), (EDGE, EDGE), PLATE_Z + 300.0, WMO);
    let ground = ground_beside(&shifted(&far_above, (1, 0)), heights, triangles);
    derive_cell_on(cx, cy, Some(heights), triangles, ground.as_ref())
}

/// The waypoints of a complete route inside the cell.
fn route(data: &NavCellData, from: (usize, usize), to: (usize, usize)) -> Option<usize> {
    let here = cell();
    let mut closed = data.clone();
    closed.walk.fill(0);
    let mut fetch = |x, y| Some(if (x, y) == here { data } else { &closed }.clone());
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
    [deck, underside((20, 26), (43, 38), STREET_Z - 1.5)].concat()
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
fn a_street_with_an_underside_is_open() {
    let street = level((0, 0), (EDGE, EDGE), STREET_Z, WMO);
    let post = wall(50, (50, 55), STREET_Z, STREET_Z + 3.0);
    for thickness in [1.5, 4.0] {
        let below = underside((0, 0), (EDGE, EDGE), STREET_Z - thickness);
        let data = derive(&[PLATE_Z; 145], &[street, below, post].concat()).expect("a cell");
        assert!(sees(&data, STREET_Z, (10, 20), (54, 20)));
        assert!(
            !walk_get(&data.walk, 50, 52),
            "{thickness}: the post blocks"
        );
    }
}

#[test]
fn a_floor_without_standing_room_is_not_the_ground() {
    let street = level((0, 0), (EDGE, EDGE), STREET_Z, WMO);
    let hidden = level((0, 0), (EDGE, EDGE), STREET_Z - 1.5, WMO);
    let post = wall(50, (50, 55), STREET_Z, STREET_Z + 3.0);
    let data = derive(&[PLATE_Z; 145], &[street, hidden, post].concat()).expect("a cell");
    assert_eq!(route(&data, (10, 20), (54, 20)), Some(1));
}

#[test]
fn a_canal_with_steps_to_the_street_still_lies_under_its_bridge() {
    let steps = (0..14).flat_map(|i| {
        let x = 20 + i;
        level((x, 0), (x, 10), STREET_Z - 0.8 * i as f32, WMO)
    });
    let data = canal(&steps.chain(bridge()).collect::<Vec<_>>());
    assert!(route(&data, (10, 32), (54, 32)).is_some());
}

#[test]
fn a_street_runs_straight_over_a_cellar_or_tunnel() {
    for depth in [8.0, 24.0] {
        let mut triangles = walled_floor(35.0);
        triangles.extend(level((10, 45), (30, 60), STREET_Z - depth, WMO));
        let data = derive(&[PLATE_Z; 145], &triangles).expect("the street has a cell");
        assert_eq!(route(&data, (4, 52), (58, 52)), Some(1), "{depth}");
    }
}

#[test]
fn a_street_that_is_wide_only_in_the_next_cell_is_the_ground() {
    let street = level((0, 0), (EDGE, EDGE), STREET_Z, WMO);
    let end = level((0, 0), (15, EDGE), STREET_Z, WMO);
    let next_street = shifted(&street, (1, 0));
    let to_next = level((16, 20), (EDGE, 30), STREET_Z, WMO);
    let yard = level((0, 0), (EDGE, EDGE), STREET_Z - 12.0, WMO);
    let ground = ground_beside(
        &next_street,
        &[PLATE_Z; 145],
        &[end, to_next, yard].concat(),
    )
    .expect("the cell is raised");
    let height = |x: usize, y: usize| ground[(y + 1) * (WALK_DIM + 2) + x + 1].unwrap();
    assert!((height(40, 25) - STREET_Z).abs() < 0.01);
    assert!((height(40, 50) - (STREET_Z - 12.0)).abs() < 0.01);
    assert!((height(WALK_DIM, 50) - STREET_Z).abs() < 0.01, "the collar");
}

#[test]
fn an_overpass_with_stairs_leaves_the_street_as_the_ground() {
    let mut triangles = walled_floor(35.0);
    for step in 0..6 {
        let z = STREET_Z + 0.8 * (step + 1) as f32;
        triangles.extend(level((36, 41 + step), (50, 41 + step), z, WMO));
    }
    triangles.extend(level((36, 47), (50, EDGE), STREET_Z + 5.0, WMO));
    let data = derive(&[PLATE_Z; 145], &triangles).expect("the street has a cell");
    assert_eq!(route(&data, (4, 55), (58, 55)), Some(1));
}

#[test]
fn a_fence_blocks_sight_on_the_higher_of_two_streets() {
    let mut triangles = level((0, 0), (31, EDGE), STREET_Z, WMO).to_vec();
    triangles.extend(level((32, 0), (EDGE, EDGE), STREET_Z + 20.0, WMO));
    triangles.extend(wall(48, (0, EDGE), STREET_Z + 20.0, STREET_Z + 23.0));
    let data = derive(&[PLATE_Z; 145], &triangles).expect("the streets form a cell");
    assert!(!sees(&data, STREET_Z + 20.0, (36, 30), (60, 30)));
}

#[test]
fn a_doodad_on_the_terrain_shows_that_it_is_in_use() {
    let mut triangles = walled_floor(35.0);
    triangles.extend(wall(5, (5, 8), PLATE_Z, PLATE_Z + 3.0).map(|mut t| {
        t.class = TriClass::M2;
        t
    }));
    assert!(floors_in(cell(), &[PLATE_Z; 145], &triangles).is_none());
}

#[test]
fn a_street_over_a_buried_slope_is_the_ground_beside_a_plate_of_two_cells() {
    // The foot of a buried hill rises 16 yards along the cell.
    let slope: [f32; 145] = std::array::from_fn(|i| PLATE_Z + (i / 17) as f32 * 2.0);
    let street = level((0, 0), (EDGE, EDGE), STREET_Z, WMO);
    let (cx, cy) = cell();
    let raised = |flat_cells: u16| {
        let floors = floors_in((cx, cy), &slope, &street).expect("the slope can be buried");
        let mut cells = HashMap::from([((cx, cy), floors)]);
        for i in 1..=flat_cells {
            let tris = shifted(&street, (i, 0));
            let floors = floors_in((cx + i, cy), &[PLATE_Z; 145], &tris).expect("a plate");
            cells.insert((cx + i, cy), floors);
        }
        raised_grounds(cells).contains_key(&(cx, cy))
    };
    assert!(!raised(0));
    assert!(!raised(1), "one flat cell can be a beach");
    assert!(raised(2));
}

#[test]
fn a_cell_on_its_own_keeps_the_terrain_as_the_ground() {
    let (cx, cy) = cell();
    assert!(derive_cell(cx, cy, Some(&[PLATE_Z; 145]), &walled_floor(35.0)).is_none());
}

#[test]
fn a_two_sided_floor_is_open_in_either_triangle_order() {
    let street = level((0, 0), (EDGE, EDGE), STREET_Z, WMO);
    let reversed = underside((0, 0), (EDGE, EDGE), STREET_Z);
    let next = shifted(&street, (1, 0));
    for triangles in [[street, reversed], [reversed, street]] {
        let ground = ground_beside(&next, &[PLATE_Z; 145], &triangles.concat());
        let ground = ground.expect("the street is a floor");
        assert!(ground
            .iter()
            .all(|z| z.is_some_and(|z| (z - STREET_Z).abs() < 0.01)));
    }
}

#[test]
fn a_two_sided_deck_carries_the_route_across_a_canal() {
    let deck = level((20, 26), (43, 38), STREET_Z + 0.3, WMO);
    let reversed = underside((20, 26), (43, 38), STREET_Z + 0.3);
    for bridge in [[deck, reversed], [reversed, deck]] {
        assert!(route(&canal(&bridge.concat()), (10, 32), (54, 32)).is_some());
    }
}

#[test]
fn a_doubled_yard_is_not_wider_than_the_street() {
    let street = level((0, 0), (EDGE, EDGE), STREET_Z, WMO);
    let yard = level((0, 0), (EDGE, 45), STREET_Z - 12.0, WMO);
    let far_above = shifted(&level((0, 0), (EDGE, EDGE), PLATE_Z + 300.0, WMO), (1, 0));
    let triangles = [street, yard, yard].concat();
    let ground = ground_beside(&far_above, &[PLATE_Z; 145], &triangles).expect("a raised cell");
    let height = ground[21 * (WALK_DIM + 2) + 21].expect("a floor");
    assert!((height - STREET_Z).abs() < 0.01);
}

#[test]
fn a_street_that_goes_on_along_y_is_the_ground_up_to_the_collar() {
    let (cx, cy) = cell();
    let street = level((0, 0), (EDGE, EDGE), STREET_Z, WMO);
    let yard = level((0, 0), (EDGE, EDGE), STREET_Z - 12.0, WMO);
    let end = level((20, 32), (30, EDGE), STREET_Z, WMO);
    let floors = |cell, triangles: &[VmapTri]| {
        floors_in(cell, &[PLATE_Z; 145], triangles).expect("a cell of the plate")
    };
    let mut grounds = raised_grounds(HashMap::from([
        ((cx, cy), floors((cx, cy), &[end, yard].concat())),
        (
            (cx, cy + 1),
            floors((cx, cy + 1), &shifted(&street, (0, 1))),
        ),
    ]));
    let ground = grounds.remove(&(cx, cy)).expect("the cell is raised");
    let next = grounds
        .remove(&(cx, cy + 1))
        .expect("the next cell is raised");
    // Index 0 and WALK_DIM + 1 are the collar.
    let height = |ground: &RaisedGround, x: usize, y: usize| {
        let z = ground[y * (WALK_DIM + 2) + x].expect("a floor");
        (z - STREET_Z).round() as i32
    };
    assert_eq!(height(&ground, 25, WALK_DIM), 0, "the street");
    assert_eq!(height(&ground, 50, WALK_DIM), -12, "the yard");
    assert_eq!(height(&ground, 50, WALK_DIM + 1), 0, "the next cell");
    assert_eq!(height(&next, 25, 0), 0, "the street in the first cell");
    assert_eq!(height(&next, 50, 0), -12, "the yard in the first cell");
    assert_eq!(height(&ground, 50, 0), -12, "no raised cell on this side");
}

#[test]
fn liquid_alone_leaves_a_steep_cell_to_the_terrain() {
    let (cx, cy) = cell();
    let cliff: [f32; 145] = std::array::from_fn(|i| if i < 72 { PLATE_Z } else { STREET_Z });
    let water = level((0, 0), (EDGE, EDGE), WATER_Z, WATER);
    assert!(derive_cell(cx, cy, Some(&cliff), &water).is_none());
}
