mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_shared::guid;
use std::time::{Duration, Instant};
use support::{event_rows, load_spawns, poll_until, world_spawn, Standalone, POLL_TIMEOUT};

const CREATURE: u64 = guid::creature(TEST_WOLF_ENTRY, 1);

fn definition(enabled: bool) -> String {
    let rules = format!(
        "900001,health:0:100,100,4294967295,once,all,ordinary,any-posture,auto-attack:{}+sheath:2",
        u8::from(enabled)
    );
    packed_definition(&rules)
}

fn packed_definition(rules: &str) -> String {
    lyracore_shared::eventai::encode_definition(&format!("entry:{TEST_WOLF_ENTRY}"), rules)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn zone_speech_resolves_terrain_imported_after_the_creature_spawn() {
    let mut shard = Standalone::start("full-world-zone-speech");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    let creature = shard
        .query_rows(&format!(
            "SELECT * FROM game_world_entity WHERE guid = {CREATURE}"
        ))
        .remove(0);
    assert_eq!(creature["zone_id"], "0");
    shard.assert_call(
        "debug_teleport",
        &[
            "1",
            &creature["map_id"],
            &creature["x"],
            &creature["y"],
            &creature["z"],
            "0",
        ],
    );
    shard.insert_row(
        "game_creature_ai_broadcast_text",
        &[
            ("id", &5099000),
            ("male_text", &"Zone speech"),
            ("chat_type", &6),
        ],
    );
    let speech = shard.subscribe(&[&format!(
        "SELECT * FROM game_chat_event_live WHERE sender_guid = {CREATURE} AND chat_type = 6"
    )]);
    let rules = "900003,health:0:100,100,4294967295,repeat:500:500,all,ordinary,any-posture,auto-attack:0+speak:zone-yell:self:5099000";
    shard.assert_call(
        "debug_stage_eventai_revision_fixture",
        &[&CREATURE.to_string(), "1", &packed_definition(rules)],
    );
    let cell_x = lyracore_shared::terrain::cell_index(creature["x"].parse().unwrap()).unwrap();
    let cell_y = lyracore_shared::terrain::cell_index(creature["y"].parse().unwrap()).unwrap();
    for zone in [5099001, 5099002] {
        shard.insert_row(
            "game_area",
            &[
                ("id", &zone),
                ("map_id", &creature["map_id"]),
                ("name", &"Speech zone"),
            ],
        );
        support::put_terrain_cells(
            &shard,
            creature["map_id"].parse().unwrap(),
            &[support::flat_terrain_cell(cell_x, cell_y, 0.0, zone)],
        );
        assert!(poll_until(POLL_TIMEOUT, || shard.query_rows(&format!(
            "SELECT zone_id FROM game_world_entity WHERE guid = {CREATURE}"
        ))[0]["zone_id"]
            == zone.to_string()));
    }
    assert!(poll_until(POLL_TIMEOUT, || !event_rows(
        &speech,
        "game_chat_event_live"
    )
    .is_empty()));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn authored_auto_attack_switch_controls_real_scheduled_swings() {
    let mut shard = Standalone::start("full-world-eventai");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    let creature = shard
        .query_rows(&format!(
            "SELECT * FROM game_world_entity WHERE guid = {CREATURE}"
        ))
        .remove(0);
    shard.assert_call(
        "debug_teleport",
        &[
            "1",
            &creature["map_id"],
            &creature["x"],
            &creature["y"],
            &creature["z"],
            "0",
        ],
    );
    let stage = |enabled| {
        shard.assert_call(
            "debug_stage_eventai_revision_fixture",
            &[&CREATURE.to_string(), "1", &definition(enabled)],
        )
    };
    stage(false);
    let state_query = format!(
        "SELECT melee_enabled, melee_explicit FROM game_creature_ai_state WHERE creature_guid = {CREATURE}"
    );
    assert!(poll_until(POLL_TIMEOUT, || shard
        .query_rows(&state_query)
        .first()
        .is_some_and(
            |row| row["melee_enabled"] == "true" && row["melee_explicit"] == "(some = false)"
        )));
    let swing_query =
        format!("SELECT last_swing_ms FROM game_melee_attack WHERE attacker_guid = {CREATURE}");
    let last_swing = shard.query_rows(&swing_query).remove(0)["last_swing_ms"].clone();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        assert_eq!(
            shard.query_rows(&swing_query)[0]["last_swing_ms"],
            last_swing
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let creature = shard
        .query_rows(&format!(
            "SELECT unit_bytes_2 FROM game_world_entity WHERE guid = {CREATURE}"
        ))
        .remove(0);
    assert_eq!(creature["unit_bytes_2"].parse::<u32>().unwrap() & 0xff, 2);
    // NO_MELEE supplies the initial posture. An authored enable can
    // override it for one fight without changing the template.
    let no_melee = lyracore_shared::constants::creature_traits::NO_MELEE;
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET traits = {no_melee} WHERE guid = {CREATURE}"
    ));
    stage(true);
    assert!(poll_until(POLL_TIMEOUT, || shard.query_rows(&swing_query)
        [0]["last_swing_ms"]
        != "0"));
    assert_eq!(
        shard.query_rows(&state_query)[0]["melee_explicit"],
        "(some = true)"
    );
    // Exercise the actual leave-combat hook, not just a definition reset.
    let stop = packed_definition(
        "900002,health:0:100,100,4294967295,once,all,ordinary,any-posture,auto-attack:1+combat-stop:self",
    );
    shard.assert_call(
        "debug_stage_eventai_revision_fixture",
        &[&CREATURE.to_string(), "1", &stop],
    );
    assert!(poll_until(POLL_TIMEOUT, || shard
        .query_rows(&swing_query)
        .is_empty()
        && shard.query_rows(&state_query).first().is_some_and(
            |row| row["melee_explicit"] == "(none = ())" && row["melee_enabled"] == "true"
        )));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn instance_copies_inherit_the_source_guid_spawn_rule() {
    let mut shard = Standalone::start("full-world-guid-ai");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    let source = guid::creature(TEST_WOLF_ENTRY, 1_000_036);
    let subject = format!("guid:{source}");
    let rules = "900002,spawn:always,100,4294967295,once,all,ordinary,any-posture,sheath:2";
    shard.assert_call(
        "import_creature_ai_definitions",
        &[&lyracore_shared::eventai::encode_definition(
            &subject, rules,
        )],
    );
    load_spawns(
        &shard,
        "clear",
        &[world_spawn(
            source,
            TEST_WOLF_ENTRY,
            36,
            [10.0, 20.0, 30.0],
            0,
            300,
        )],
    );
    for instance in [901, 902] {
        shard.assert_call(
            "ensure_instance",
            &[&instance.to_string(), "36", "0", &support::actor("1")],
        );
        let rows = shard.query_rows(&format!(
            "SELECT guid FROM game_creature_spawn WHERE instance_id = {instance}"
        ));
        assert_eq!(rows.len(), 1);
        let guid = &rows[0]["guid"];
        assert_ne!(guid, &source.to_string());
        let entity = shard
            .query_rows(&format!(
                "SELECT unit_bytes_2 FROM game_world_entity WHERE guid = {guid}"
            ))
            .remove(0);
        assert_eq!(entity["unit_bytes_2"].parse::<u32>().unwrap() & 0xff, 2);
    }
}
