mod support;

use std::collections::BTreeMap;

use lyracore_shared::spatial::grid_cell;
use lyracore_shared::terrain::cell_index;
use support::Standalone;

const PLAYER_GUID: u64 = 1;
const MAP_ID: u32 = 0;
const HEARTBEAT: u32 = lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT;

const ELWYNN: u32 = 12;
const GOLDSHIRE: u32 = 87;
const WESTFALL: u32 = 40;

const SENTINEL_ZONE: u32 = 999;

const IN_GOLDSHIRE: (f32, f32, f32) = (-8900.0, -132.0, 60.0);
const IN_ELWYNN: (f32, f32, f32) = (-9000.0, -132.0, 60.0);
const IN_WESTFALL: (f32, f32, f32) = (-9100.0, -132.0, 60.0);

type SqlRow = BTreeMap<String, String>;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn accepted_movement_across_a_zone_boundary_updates_the_live_and_durable_zone_once() {
    assert_distinct_cells();

    let mut standalone = Standalone::start("zone-transition");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("install_guid_range", &["0"]);
    import_areas(&standalone);
    import_terrain(&standalone);

    standalone.assert_sql(&format!(
        "UPDATE game_character SET zone_id = 0 WHERE guid = {PLAYER_GUID}"
    ));
    standalone.assert_call("debug_spawn_player_entity", &[&PLAYER_GUID.to_string()]);
    assert_eq!(
        entity_zone(&standalone),
        0,
        "the spawn position is off the imported terrain, so world entry resolves no zone"
    );

    move_to(&standalone, IN_GOLDSHIRE, 1000);
    assert_eq!(entity_zone(&standalone), ELWYNN);
    assert_eq!(character_zone(&standalone), ELWYNN);

    standalone.assert_sql(&format!(
        "UPDATE game_character SET zone_id = {SENTINEL_ZONE} WHERE guid = {PLAYER_GUID}"
    ));
    move_to(&standalone, IN_ELWYNN, 2000);
    assert_eq!(entity_zone(&standalone), ELWYNN);
    assert_eq!(
        character_zone(&standalone),
        SENTINEL_ZONE,
        "movement inside one zone must write neither row"
    );

    move_to(&standalone, IN_WESTFALL, 3000);
    assert_eq!(entity_zone(&standalone), WESTFALL);
    assert_eq!(character_zone(&standalone), WESTFALL);
}

fn boundary_fixture(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    import_areas(&shard);
    shard.assert_sql("UPDATE game_area SET exploration_level = 1 WHERE id = 40");
    let cells = [(1.0, ELWYNN), (-1.0, WESTFALL)].map(|(x, area)| {
        let (cx, cy) = terrain_cell(x, -132.0);
        support::flat_terrain_cell(cx, cy, 0.0, area)
    });
    support::put_terrain_cells(&shard, MAP_ID, &cells);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_short_heartbeat_discovers_a_zone_inside_one_visibility_cell() {
    assert_eq!(grid_cell(1.0, -132.0), grid_cell(-1.0, -132.0));
    let shard = boundary_fixture("short-zone-crossing");
    move_to(&shard, (1.0, -132.0, 1.0), 1000);
    assert_eq!(entity_zone(&shard), ELWYNN);
    move_to(&shard, (-1.0, -132.0, 1.0), 1050);
    assert_eq!(entity_zone(&shard), WESTFALL);
    assert_eq!(character_zone(&shard), WESTFALL);
    let player = shard.query_rows("SELECT xp FROM game_world_entity WHERE guid = 1");
    assert_eq!(support::number::<u32>(&player[0], "xp"), 5);
    assert_eq!(
        shard
            .query_rows(
                "SELECT id FROM game_character_explored WHERE character_guid = 1 AND area_id = 40"
            )
            .len(),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ghost_changes_zone_without_discovering_it() {
    let shard = boundary_fixture("ghost-zone-crossing");
    shard.assert_call("debug_set_health", &["1", "0"]);
    shard.assert_call("debug_repop", &["1"]);
    move_to(&shard, (-1.0, -132.0, 1.0), 1000);
    assert_eq!(entity_zone(&shard), WESTFALL);
    assert_eq!(character_zone(&shard), WESTFALL);
    assert!(shard
        .query_rows(
            "SELECT id FROM game_character_explored WHERE character_guid = 1 AND area_id = 40"
        )
        .is_empty());
}

fn assert_distinct_cells() {
    let cells: Vec<_> = [IN_GOLDSHIRE, IN_ELWYNN, IN_WESTFALL]
        .iter()
        .map(|(x, y, _)| (terrain_cell(*x, *y), grid_cell(*x, *y)))
        .collect();
    for (left, right) in [(0, 1), (1, 2), (0, 2)] {
        assert_ne!(
            cells[left], cells[right],
            "fixture positions {left} and {right} share a cell"
        );
    }
}

fn terrain_cell(x: f32, y: f32) -> (u16, u16) {
    (
        cell_index(x).expect("fixture x is on the map"),
        cell_index(y).expect("fixture y is on the map"),
    )
}

fn import_areas(standalone: &Standalone) {
    standalone.insert_rows(
        "game_area",
        &[
            &[
                ("id", &ELWYNN),
                ("map_id", &MAP_ID),
                ("area_bit", &1),
                ("faction_group", &2),
                ("name", &"Elwynn Forest"),
            ],
            &[
                ("id", &GOLDSHIRE),
                ("map_id", &MAP_ID),
                ("parent_area_id", &ELWYNN),
                ("area_bit", &2),
                ("faction_group", &2),
                ("name", &"Goldshire"),
            ],
            &[
                ("id", &WESTFALL),
                ("map_id", &MAP_ID),
                ("area_bit", &3),
                ("faction_group", &2),
                ("name", &"Westfall"),
            ],
        ],
    );
}

fn import_terrain(standalone: &Standalone) {
    let cells: Vec<_> = [
        (IN_GOLDSHIRE, GOLDSHIRE),
        (IN_ELWYNN, ELWYNN),
        (IN_WESTFALL, WESTFALL),
    ]
    .iter()
    .map(|((x, y, _), area_id)| {
        let (cell_x, cell_y) = terrain_cell(*x, *y);
        support::flat_terrain_cell(cell_x, cell_y, 0.0, *area_id)
    })
    .collect();
    support::put_terrain_cells(standalone, MAP_ID, &cells);
}

fn move_to(standalone: &Standalone, (x, y, z): (f32, f32, f32), move_time_ms: u32) {
    let args = [
        support::actor(PLAYER_GUID),
        HEARTBEAT.to_string(),
        "[]".to_string(),
        x.to_string(),
        y.to_string(),
        z.to_string(),
        "0.0".to_string(),
        move_time_ms.to_string(),
    ];
    standalone.assert_call(
        "gw_movement_update",
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
    );
}

fn entity_zone(standalone: &Standalone) -> u32 {
    zone_of(standalone.query_rows(&format!(
        "SELECT * FROM game_world_entity WHERE guid = {PLAYER_GUID}"
    )))
}

fn character_zone(standalone: &Standalone) -> u32 {
    zone_of(standalone.query_rows(&format!(
        "SELECT * FROM game_character WHERE guid = {PLAYER_GUID}"
    )))
}

fn zone_of(rows: Vec<SqlRow>) -> u32 {
    assert_eq!(rows.len(), 1, "expected exactly one row for the player");
    rows[0]["zone_id"].parse().expect("zone_id is a u32")
}
