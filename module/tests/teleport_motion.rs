mod support;

use support::Standalone;

const CHARACTER_GUID: u64 = 1;
const HEARTBEAT: u32 = lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_connected_character_leaves_the_world_until_world_port_acknowledgement() {
    let mut standalone = Standalone::start("teleport-motion");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("install_guid_range", &["0"]);
    standalone.assert_call("debug_spawn_player_entity", &[&CHARACTER_GUID.to_string()]);
    standalone.assert_sql(&format!(
        "UPDATE game_character SET online = true WHERE guid = {CHARACTER_GUID}"
    ));

    move_to(&standalone, 100.0, 100.0, 1);

    standalone.assert_call(
        "debug_teleport",
        &[
            &CHARACTER_GUID.to_string(),
            "0",
            "200.0",
            "200.0",
            "20.0",
            "0.0",
        ],
    );
    assert_eq!(
        row_count(&standalone, "game_world_entity"),
        1,
        "a same-map teleport keeps the live entity"
    );
    move_to(&standalone, 201.0, 200.0, 2);

    standalone.assert_call(
        "debug_teleport",
        &[
            &CHARACTER_GUID.to_string(),
            "1",
            "300.0",
            "300.0",
            "30.0",
            "0.0",
        ],
    );
    assert_eq!(
        row_count(&standalone, "game_world_entity"),
        0,
        "a map change removes the live entity until world entry"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_sessionless_map_change_keeps_the_character_live_at_the_destination() {
    let mut standalone = Standalone::start("sessionless-teleport-motion");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("install_guid_range", &["0"]);
    standalone.assert_call("debug_spawn_player_entity", &[&CHARACTER_GUID.to_string()]);

    move_to(&standalone, 100.0, 100.0, 1);

    standalone.assert_call(
        "debug_teleport",
        &[
            &CHARACTER_GUID.to_string(),
            "1",
            "300.0",
            "300.0",
            "30.0",
            "0.0",
        ],
    );
    for table in ["game_world_entity", "game_character"] {
        let rows = standalone.query_rows(&format!(
            "SELECT map_id, x, y, z FROM {table} WHERE guid = {CHARACTER_GUID}"
        ));
        assert_eq!(rows.len(), 1, "{table}: {rows:?}");
        assert_eq!(support::number::<u32>(&rows[0], "map_id"), 1);
        assert_eq!(support::position(&rows[0]), (300.0, 300.0, 30.0));
    }
}

fn move_to(standalone: &Standalone, x: f32, y: f32, move_time_ms: u32) {
    let args = [
        support::actor(CHARACTER_GUID),
        HEARTBEAT.to_string(),
        "[]".to_string(),
        x.to_string(),
        y.to_string(),
        "20.0".to_string(),
        "0.0".to_string(),
        move_time_ms.to_string(),
    ];
    standalone.assert_call(
        "gw_movement_update",
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
    );
}

fn row_count(standalone: &Standalone, table: &str) -> usize {
    standalone
        .query_rows(&format!(
            "SELECT * FROM {table} WHERE guid = {CHARACTER_GUID}"
        ))
        .len()
}
