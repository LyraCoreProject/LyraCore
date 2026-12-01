mod support;

use lyracore_shared::terrain::{cell_index, cell_key};
use serde_json::json;
use support::{actor, Standalone};

const PLAYER_GUID: u64 = 1;
const MAP_ID: u32 = 0;
const HEARTBEAT: u32 = lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT;

const ELWYNN: u32 = 12;
const WESTFALL: u32 = 40;

const NEAR: (f32, f32) = (-8900.0, -132.0);
const FAR: (f32, f32) = (-9000.0, -132.0);

fn cell((x, y): (f32, f32)) -> (u16, u16) {
    (cell_index(x).unwrap(), cell_index(y).unwrap())
}

fn shard(name: &str) -> Standalone {
    assert_ne!(cell(NEAR), cell(FAR));
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    for (id, bit, name) in [(ELWYNN, 1, "Elwynn Forest"), (WESTFALL, 2, "Westfall")] {
        shard.insert_row(
            "game_area",
            &[
                ("id", &id),
                ("map_id", &MAP_ID),
                ("area_bit", &bit),
                ("name", &name),
            ],
        );
    }
    shard.assert_sql(&format!(
        "UPDATE game_character SET zone_id = 0 WHERE guid = {PLAYER_GUID}"
    ));
    shard.assert_call("debug_spawn_player_entity", &[&PLAYER_GUID.to_string()]);
    shard
}

/// The BSATN of one `game_terrain_cell` row, in its declared column order.
fn cell_row(generation_id: u64, at: (f32, f32), area_id: u32) -> Vec<u8> {
    let (cell_x, cell_y) = cell(at);
    let mut row = Vec::new();
    row.extend(generation_id.to_le_bytes());
    row.extend(cell_key(MAP_ID, cell_x, cell_y).to_le_bytes());
    row.extend(145u32.to_le_bytes());
    for _ in 0..145 {
        row.extend(60.0f32.to_le_bytes());
    }
    row.extend(0.0f32.to_le_bytes());
    row.push(0);
    row.extend(area_id.to_le_bytes());
    row.extend(0u64.to_le_bytes());
    row
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn stage(shard: &Standalone, generation_id: u64, expected_cells: u32) {
    shard.assert_call(
        "stage_geometry_generation",
        &[
            &generation_id.to_string(),
            &json!({"terrain": []}).to_string(),
            &MAP_ID.to_string(),
            &expected_cells.to_string(),
            &json!(hex(&[generation_id as u8; 32])).to_string(),
            "\"test\"",
        ],
    );
}

fn append(shard: &Standalone, generation_id: u64, cells: &[((f32, f32), u32)]) {
    let mut rows = (cells.len() as u32).to_le_bytes().to_vec();
    for (at, area_id) in cells {
        rows.extend(cell_row(generation_id, *at, *area_id));
    }
    shard.assert_call(
        "append_terrain_cells",
        &[&generation_id.to_string(), &json!(hex(&rows)).to_string()],
    );
}

fn import(shard: &Standalone, generation_id: u64, cells: &[((f32, f32), u32)]) {
    stage(shard, generation_id, cells.len() as u32);
    append(shard, generation_id, cells);
    shard.assert_call(
        "activate_geometry_generation",
        &[&generation_id.to_string()],
    );
}

fn count(shard: &Standalone, query: &str) -> usize {
    shard.query_rows(query).len()
}

fn cells_of(shard: &Standalone, generation_id: u64) -> usize {
    count(
        shard,
        &format!("SELECT key FROM game_terrain_cell WHERE generation_id = {generation_id}"),
    )
}

fn navigation_revision(shard: &Standalone) -> String {
    shard
        .query_rows("SELECT revision FROM game_navigation_revision")
        .first()
        .map_or_else(|| "none".to_string(), |row| row["revision"].clone())
}

/// Moves the player to `at` and returns the zone its terrain cell names.
fn zone_at(shard: &Standalone, at: (f32, f32), move_time_ms: u32) -> String {
    let args = [
        actor(PLAYER_GUID),
        HEARTBEAT.to_string(),
        "[]".to_string(),
        at.0.to_string(),
        at.1.to_string(),
        "60".to_string(),
        "0.0".to_string(),
        move_time_ms.to_string(),
    ];
    shard.assert_call(
        "gw_movement_update",
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    shard.query_rows(&format!(
        "SELECT zone_id FROM game_world_entity WHERE guid = {PLAYER_GUID}"
    ))[0]["zone_id"]
        .clone()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_complete_generation_replaces_the_active_one_in_one_activation_and_an_unfinished_one_is_never_read(
) {
    let shard = shard("terrain-generation");
    import(&shard, 1, &[(NEAR, ELWYNN), (FAR, ELWYNN)]);
    assert_eq!(zone_at(&shard, NEAR, 1000), ELWYNN.to_string());

    let revision = navigation_revision(&shard);
    stage(&shard, 2, 2);
    append(&shard, 2, &[(NEAR, WESTFALL)]);
    let refusal = shard.call("activate_geometry_generation", &["2"]);
    assert!(
        !refusal.status.success(),
        "an incomplete generation must not activate"
    );
    assert!(
        String::from_utf8_lossy(&refusal.stderr).contains("has 1/2 cells"),
        "{}",
        String::from_utf8_lossy(&refusal.stderr)
    );
    assert_eq!(zone_at(&shard, FAR, 2000), ELWYNN.to_string());
    assert_eq!(
        zone_at(&shard, NEAR, 3000),
        ELWYNN.to_string(),
        "a staged cell is not read"
    );
    assert_eq!(
        navigation_revision(&shard),
        revision,
        "staging changes nothing running creatures plan against"
    );

    append(&shard, 2, &[(NEAR, WESTFALL), (FAR, WESTFALL)]);
    assert_eq!(cells_of(&shard, 2), 2, "a resent cell is stored once");
    shard.assert_call("activate_geometry_generation", &["2"]);
    assert_eq!(
        navigation_revision(&shard).parse::<u64>().unwrap(),
        revision.parse::<u64>().unwrap() + 1,
        "activation changes navigation once"
    );
    assert_eq!(zone_at(&shard, FAR, 4000), WESTFALL.to_string());

    assert_eq!(
        cells_of(&shard, 1),
        2,
        "activation keeps its transaction small"
    );
    shard.assert_call("discard_geometry_generation", &["1"]);
    assert_eq!(cells_of(&shard, 1), 0);
    assert_eq!(
        count(
            &shard,
            "SELECT id FROM game_geometry_generation WHERE id = 1"
        ),
        0
    );
    assert_eq!(cells_of(&shard, 2), 2);

    stage(&shard, 3, 2);
    append(&shard, 3, &[(NEAR, ELWYNN)]);
    shard.assert_call("discard_geometry_generation", &["3"]);
    assert_eq!(
        cells_of(&shard, 3),
        0,
        "an abandoned generation is removable"
    );
    assert_eq!(zone_at(&shard, NEAR, 5000), WESTFALL.to_string());
    let refusal = shard.call("discard_geometry_generation", &["2"]);
    assert!(
        !refusal.status.success(),
        "the active generation cannot be discarded"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn legacy_terrain_stays_read_until_its_map_has_a_generation_and_is_then_removable() {
    let shard = shard("terrain-generation-legacy");
    let legacy = |at: (f32, f32), area_id: u32| {
        let (cell_x, cell_y) = cell(at);
        let mut fixture = support::flat_terrain_cell(cell_x, cell_y, 60.0, area_id);
        fixture["deep_water_tiles"] = json!(1);
        fixture
    };
    shard.assert_call(
        "debug_put_legacy_terrain",
        &[
            &MAP_ID.to_string(),
            &json!([legacy(NEAR, ELWYNN), legacy(FAR, WESTFALL)]).to_string(),
        ],
    );
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(zone_at(&shard, NEAR, 1000), ELWYNN.to_string());
    let refusal = shard.call("remove_legacy_terrain", &[&MAP_ID.to_string(), "0"]);
    assert!(
        !refusal.status.success(),
        "legacy terrain without a replacement stays"
    );

    import(&shard, 1, &[(NEAR, WESTFALL)]);
    assert_eq!(
        zone_at(&shard, FAR, 2000),
        ELWYNN.to_string(),
        "a map with an active generation reads none of its legacy cells"
    );
    assert_eq!(zone_at(&shard, NEAR, 3000), WESTFALL.to_string());
    for first_column in (0..1024).step_by(16) {
        shard.assert_call(
            "remove_legacy_terrain",
            &[&MAP_ID.to_string(), &first_column.to_string()],
        );
    }
    assert_eq!(count(&shard, "SELECT key FROM game_terrain_chunk"), 0);
    assert_eq!(count(&shard, "SELECT key FROM game_terrain_deep_water"), 0);
    assert_eq!(cells_of(&shard, 1), 1);
}
