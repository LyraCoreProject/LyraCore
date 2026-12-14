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

const OTHER_MAP: u32 = 1;
const OTHER_MAP_REST_AREA: u32 = 5_099_301;
const OTHER: (f32, f32) = (100.0, 100.0);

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

fn at(at: (f32, f32), area_id: u32) -> support::TerrainCellRow {
    let (cell_x, cell_y) = cell(at);
    support::TerrainCellRow {
        map_id: MAP_ID,
        cell_x,
        cell_y,
        height: 60.0,
        area_id,
    }
}

fn stage(shard: &Standalone, generation_id: u64, expected_cells: u32) {
    support::stage_geometry_generation(
        shard,
        generation_id,
        support::TERRAIN,
        MAP_ID,
        expected_cells,
    );
}

fn append(shard: &Standalone, generation_id: u64, cells: &[((f32, f32), u32)]) {
    let rows: Vec<_> = cells
        .iter()
        .map(|(place, area)| at(*place, *area))
        .collect();
    support::append_terrain_cells(shard, generation_id, &rows);
}

fn import(shard: &Standalone, generation_id: u64, cells: &[((f32, f32), u32)]) {
    let rows: Vec<_> = cells
        .iter()
        .map(|(place, area)| at(*place, *area))
        .collect();
    support::import_terrain_generation(shard, generation_id, &rows);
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
fn underwater_arrival_dry_reentry_and_lethal_drowning_use_the_terrain_sample() {
    use lyracore_test_support::NativeAudience;

    let shard = shard("terrain-drowning");
    let (cx, cy) = cell(NEAR);
    let mut water = support::flat_terrain_cell(cx, cy, 60.0, ELWYNN);
    water["has_liquid"] = json!(true);
    water["liquid_level"] = json!(65.0);
    water["deep_water_tiles"] = json!(u64::MAX);
    shard.assert_call(
        "debug_put_terrain_cells",
        &["0", &json!([water]).to_string()],
    );
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    // The login rebuilds the live entity underwater. No heartbeat sets SWIMMING.
    zone_at(&shard, NEAR, 1000);
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([PLAYER_GUID]))
        .unwrap();

    // No movement after login. Both timers must already be running.
    shard.assert_call("debug_advance_roll_batch", &["20"]);
    let breath = "SELECT remaining_air_micros FROM game_breath_state WHERE entity_guid = 1";
    let fatigue = "SELECT remaining_micros FROM game_fatigue_state WHERE entity_guid = 1";
    assert_eq!(
        shard.query_rows(breath)[0]["remaining_air_micros"],
        "59000000"
    );
    assert_eq!(shard.query_rows(fatigue)[0]["remaining_micros"], "59000000");
    // Leave and return in the same client clock second.
    zone_at(&shard, FAR, 1100);
    assert_eq!(count(&shard, breath), 0);
    assert_eq!(count(&shard, fatigue), 0);
    zone_at(&shard, NEAR, 1200);
    assert_eq!(
        shard.query_rows(breath)[0]["remaining_air_micros"],
        "60000000"
    );
    assert_eq!(shard.query_rows(fatigue)[0]["remaining_micros"], "60000000");

    // Expire breath alone. Level one makes the roll deterministic.
    shard.assert_sql("UPDATE game_breath_state SET remaining_air_micros = 1 WHERE entity_guid = 1");
    shard.assert_sql(
        "UPDATE game_world_entity SET health = 1, max_health = 100, level = 1 WHERE guid = 1",
    );
    let tick = wire.call("debug_advance_roll_batch", json!([20])).unwrap();
    let hit = lyracore_protocol::world::encode(
        &lyracore_protocol::codec::build_drowning_damage_log(PLAYER_GUID, 20),
    )
    .unwrap();
    assert!(tick.packets().iter().any(|packet| {
        packet.opcode == Some(hit.opcode)
            && packet.body == hit.body
            && matches!(
                packet.audience,
                NativeAudience::Aoi {
                    entity_guid: PLAYER_GUID,
                    exclude_connection: None,
                    ..
                }
            )
    }));
    assert_eq!(count(&shard, breath), 0);
    assert_eq!(count(&shard, fatigue), 0);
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
    let (cell_x, cell_y) = cell(NEAR);
    let fixture = json!([support::flat_terrain_cell(cell_x, cell_y, 60.0, ELWYNN)]).to_string();
    let refusal = shard.call("debug_put_terrain_cells", &[&MAP_ID.to_string(), &fixture]);
    assert!(
        !refusal.status.success(),
        "a fixture never changes an imported generation"
    );
    let refusal = shard.call(
        "debug_put_terrain_cells",
        &[&OTHER_MAP.to_string(), &fixture],
    );
    let stderr = String::from_utf8_lossy(&refusal.stderr);
    assert!(
        !refusal.status.success() && stderr.contains("imported"),
        "a fixture writes no map of a Shard that imported terrain: {stderr}"
    );
    assert_eq!(zone_at(&shard, FAR, 6000), WESTFALL.to_string());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn legacy_terrain_stays_read_per_map_until_that_map_has_a_generation_and_is_then_removable() {
    let shard = shard("terrain-generation-legacy");
    shard.insert_row(
        "game_area",
        &[
            ("id", &OTHER_MAP_REST_AREA),
            ("map_id", &OTHER_MAP),
            ("area_bit", &3),
            ("flags", &0x100),
            ("name", &"Other map capital"),
        ],
    );
    let legacy = |at: (f32, f32), area_id: u32| {
        let (cell_x, cell_y) = cell(at);
        support::flat_terrain_cell(cell_x, cell_y, 60.0, area_id)
    };
    let mut deep_water = legacy(NEAR, ELWYNN);
    deep_water["has_liquid"] = json!(true);
    deep_water["liquid_level"] = json!(60.0);
    deep_water["deep_water_tiles"] = json!(u64::MAX);
    shard.assert_call(
        "debug_put_legacy_terrain",
        &[
            &MAP_ID.to_string(),
            &json!([deep_water, legacy(FAR, WESTFALL)]).to_string(),
        ],
    );
    shard.assert_call(
        "debug_put_legacy_terrain",
        &[
            &OTHER_MAP.to_string(),
            &json!([legacy(OTHER, OTHER_MAP_REST_AREA)]).to_string(),
        ],
    );
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(zone_at(&shard, NEAR, 1000), ELWYNN.to_string());
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT in_deep_water FROM game_fatigue_state WHERE entity_guid = {PLAYER_GUID}"
        ))[0]["in_deep_water"],
        "true",
        "legacy deep water is read from its own table"
    );
    let refusal = shard.call("remove_legacy_terrain", &[&MAP_ID.to_string(), "0"]);
    assert!(
        !refusal.status.success(),
        "legacy terrain without a replacement stays"
    );
    let fixture = json!([legacy(FAR, ELWYNN)]).to_string();
    let refusal = shard.call("debug_put_terrain_cells", &[&MAP_ID.to_string(), &fixture]);
    assert!(
        !refusal.status.success(),
        "a fixture generation would hide the legacy terrain"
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
    assert_eq!(
        count(&shard, "SELECT key FROM game_terrain_chunk"),
        1,
        "the other map keeps its legacy row"
    );
    assert_eq!(count(&shard, "SELECT key FROM game_terrain_deep_water"), 0);
    assert_eq!(cells_of(&shard, 1), 1);
    shard.assert_call(
        "debug_check_rest_at",
        &[
            &PLAYER_GUID.to_string(),
            &OTHER_MAP.to_string(),
            &OTHER.0.to_string(),
            &OTHER.1.to_string(),
        ],
    );
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT resting FROM game_world_entity WHERE guid = {PLAYER_GUID}"
        ))[0]["resting"],
        "true",
        "a map without a generation still reads its legacy area"
    );
}

fn coverage(shard: &Standalone, generation_id: u64) -> (Vec<f32>, Vec<String>) {
    let base_z = shard
        .query_rows(&format!(
            "SELECT base_z FROM game_vmap_nav_coverage WHERE generation_id = {generation_id}"
        ))
        .iter()
        .map(|row| row["base_z"].parse().unwrap())
        .collect();
    let complete = shard
        .query_rows(&format!(
            "SELECT complete FROM game_vmap_nav_coverage_manifest WHERE generation_id = {generation_id}"
        ))
        .iter()
        .map(|row| row["complete"].clone())
        .collect();
    (base_z, complete)
}

fn import_heights(shard: &Standalone, generation_id: u64, height: f32) {
    let (cell_x, cell_y) = cell(NEAR);
    support::import_terrain_generation(
        shard,
        generation_id,
        &[support::TerrainCellRow {
            map_id: MAP_ID,
            cell_x,
            cell_y,
            height,
            area_id: ELWYNN,
        }],
    );
}

/// Stages, verifies and activates vmap generation `id` with one wall in the cell under `NEAR`,
/// `shift` yards along y.
fn activate_vmap(shard: &Standalone, id: u64, shift: f32) {
    use lyracore_shared::vmap::{encode, TriClass, VmapTri};
    let (cell_x, cell_y) = cell(NEAR);
    let blob = encode(&[VmapTri {
        verts: [
            [NEAR.0, NEAR.1 - 8.0 + shift, 0.0],
            [NEAR.0, NEAR.1 + 8.0 + shift, 0.0],
            [NEAR.0, NEAR.1 + shift, 40.0],
        ],
        class: TriClass::M2,
    }]);
    let key = cell_key(MAP_ID, cell_x, cell_y);
    let mut digest = blake3::Hasher::new();
    digest.update(b"lyracore-vmap-manifest-v1");
    digest.update(&key.to_le_bytes());
    digest.update(&0u32.to_le_bytes());
    digest.update(&(blob.len() as u32).to_le_bytes());
    digest.update(&blob);
    let vmap = id.to_string();
    shard.assert_call(
        "stage_vmap_generation",
        &[
            &vmap,
            &MAP_ID.to_string(),
            "1",
            &blob.len().to_string(),
            &json!(digest.finalize().to_hex().to_string()).to_string(),
            "\"coverage-test\"",
            &json!(format!("wall-{shift}")).to_string(),
        ],
    );
    let hex: String = blob.iter().map(|byte| format!("{byte:02x}")).collect();
    let packed = format!("0,{MAP_ID},{cell_x},{cell_y},{hex}");
    shard.assert_call(
        "append_vmap_generation_chunks",
        &[&vmap, &json!(packed).to_string()],
    );
    shard.assert_call("verify_vmap_generation", &[&vmap]);
    shard.assert_call("activate_vmap_generation", &[&vmap]);
}

fn prepare_coverage(shard: &Standalone, id: u64) -> (bool, bool) {
    let (cell_x, cell_y) = cell(NEAR);
    let cells = json!([{"cell_x": cell_x, "cell_y": cell_y}]).to_string();
    let vmap = id.to_string();
    let prepared = shard.call("prepare_vmap_nav_coverage", &[&vmap, &cells]);
    let finalized = shard.call("finalize_vmap_nav_coverage", &[&vmap]);
    (prepared.status.success(), finalized.status.success())
}

/// The coverage a leg planned from `NEAR` merges, as `debug_nav_leg` logs it.
fn leg_coverage(shard: &Standalone) -> String {
    shard.assert_call(
        "debug_nav_leg",
        &[
            &MAP_ID.to_string(),
            &NEAR.0.to_string(),
            &NEAR.1.to_string(),
            &(NEAR.0 + 5.0).to_string(),
            &NEAR.1.to_string(),
        ],
    );
    let logs = String::from_utf8_lossy(&shard.module_logs(50).stdout).into_owned();
    let leg = logs
        .lines()
        .rev()
        .find_map(|line| line.split_once("raw=").map(|(_, rest)| rest.to_owned()))
        .expect("the leg logs its planning");
    leg.split_whitespace().next().unwrap().to_owned()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn navigation_coverage_is_derived_again_from_the_heights_a_terrain_activation_brings() {
    const VMAP: u64 = 900;
    let shard = shard("terrain-generation-coverage");
    shard.assert_call("debug_set_nav_coverage_enabled", &["true"]);
    import_heights(&shard, 1, 10.0);
    activate_vmap(&shard, VMAP, 0.0);
    assert_eq!(prepare_coverage(&shard, VMAP), (true, true));
    assert_eq!(
        coverage(&shard, VMAP),
        (vec![10.0], vec!["true".to_string()])
    );
    let merged = format!("coverage=generation:{VMAP}");
    assert_eq!(
        leg_coverage(&shard),
        merged,
        "leg planning merges complete coverage"
    );

    import_heights(&shard, 2, 20.0);
    assert_eq!(
        coverage(&shard, VMAP),
        (vec![10.0], vec!["false".to_string()]),
        "the terrain activation marks the coverage built on the old heights stale"
    );
    assert_eq!(
        leg_coverage(&shard),
        "coverage=off",
        "leg planning merges no stale coverage"
    );
    assert_eq!(
        prepare_coverage(&shard, VMAP),
        (false, false),
        "stale coverage is neither prepared further nor marked complete again"
    );
    assert_eq!(coverage(&shard, VMAP).1, vec!["false".to_string()]);

    shard.assert_call("clear_vmap_nav_coverage", &[&VMAP.to_string()]);
    assert_eq!(
        coverage(&shard, VMAP),
        (Vec::new(), Vec::new()),
        "the last clear call deletes the stale rows and their manifest"
    );
    assert_eq!(prepare_coverage(&shard, VMAP), (true, true));
    assert_eq!(
        coverage(&shard, VMAP),
        (vec![20.0], vec!["true".to_string()]),
        "the next preparation derives the coverage from the new heights"
    );
    assert_eq!(leg_coverage(&shard), merged);
    let refusal = shard.call("clear_vmap_nav_coverage", &[&VMAP.to_string()]);
    assert!(
        !refusal.status.success(),
        "complete coverage is not cleared"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_terrain_activation_leaves_a_discarded_vmap_generations_coverage_alone() {
    let shard = shard("terrain-generation-discarded-coverage");
    import_heights(&shard, 1, 10.0);
    activate_vmap(&shard, 901, 0.0);
    assert_eq!(prepare_coverage(&shard, 901), (true, true));
    activate_vmap(&shard, 902, 1.0);
    assert_eq!(prepare_coverage(&shard, 902), (true, true));
    assert_eq!(
        coverage(&shard, 901).1,
        vec!["true".to_string()],
        "a discarded generation keeps its manifest until its removal deletes it"
    );

    import_heights(&shard, 2, 20.0);
    assert_eq!(coverage(&shard, 902).1, vec!["false".to_string()]);
    assert_eq!(
        coverage(&shard, 901).1,
        vec!["true".to_string()],
        "a discarded generation's coverage is not marked stale, so no refresh is owed for it"
    );
    let refusal = shard.call("clear_vmap_nav_coverage", &["901"]);
    assert!(
        !refusal.status.success(),
        "a discarded generation's coverage is not cleared"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn increased_breath_preserves_air_spent_and_survives_the_next_tick() {
    use lyracore_package_delta::packed_spell_effect_id;
    use lyracore_shared::spell::taxonomy::{A_FLAG, P_FLAG, T_SELF};
    const SPELL: u32 = 5_099_302;

    let shard = shard("terrain-long-breath");
    let (cx, cy) = cell(NEAR);
    let mut water = support::flat_terrain_cell(cx, cy, 60.0, ELWYNN);
    water["has_liquid"] = json!(true);
    water["liquid_level"] = json!(65.0);
    shard.assert_call(
        "debug_put_terrain_cells",
        &["0", &json!([water]).to_string()],
    );
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &SPELL),
            ("name", &"Long breath"),
            ("duration_ms", &600_000),
            ("spell_level", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SPELL, 0)),
            ("spell_id", &SPELL),
            ("kind", &A_FLAG),
            ("target", &T_SELF),
            ("base_points", &50),
            ("p_0_kind", &P_FLAG),
            ("p_1", &155),
        ],
    );
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    zone_at(&shard, NEAR, 1000);
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([PLAYER_GUID]))
        .unwrap();
    shard.assert_call("debug_advance_roll_batch", &["20"]);
    let cast = wire
        .call("debug_force_cast", json!([PLAYER_GUID, SPELL]))
        .unwrap();
    let timer = lyracore_protocol::world::encode(
        &lyracore_protocol::codec::build_breath_timer_start(true, 89_000, 90_000),
    )
    .unwrap();
    assert!(cast
        .packets()
        .iter()
        .any(|p| p.opcode == Some(timer.opcode) && p.body == timer.body));
    let air = || {
        shard.query_rows("SELECT remaining_air_micros FROM game_breath_state WHERE entity_guid = 1")
            [0]["remaining_air_micros"]
            .clone()
    };
    shard.assert_call("debug_advance_roll_batch", &["20"]);
    assert_eq!(air(), "88000000");
    zone_at(&shard, FAR, 1100);
    zone_at(&shard, NEAR, 1200);
    assert_eq!(air(), "90000000");
    shard.assert_call("debug_shed_spell_auras", &["1", &SPELL.to_string()]);
    assert_eq!(air(), "60000000");
}
