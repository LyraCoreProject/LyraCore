mod support;

use lyracore_package_delta::fixture_ids::{
    FIXTURE_MOUNT_SPELL, MINOR_HEALING_SPELL, TEST_WOLF_ENTRY,
};
use serde_json::json;
use support::{actor, number, Standalone};

fn stage(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_sql("UPDATE game_world_entity SET godmode = true WHERE guid = 1");

    shard
}

fn creature(shard: &Standalone, reaction: u8) -> String {
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "2"],
    );
    let target = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .into_iter()
        .map(|row| row["guid"].parse::<u64>().unwrap())
        .max()
        .unwrap()
        .to_string();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = true, health = 1000, \
         max_health = 1000 WHERE guid = {target}"
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_ai_state WHERE creature_guid = {target}"
    ));
    shard.insert_row(
        "game_creature_ai_state",
        &[
            ("creature_guid", &target),
            ("engagement_id", &1),
            ("react_state", &reaction),
        ],
    );
    target
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn damage_adds_threat_but_only_nonpassive_creatures_retaliate() {
    let shard = stage("creature-reaction");
    for reaction in [0, 1, 2] {
        let target = creature(&shard, reaction);
        shard.assert_call(
            "debug_stage_virtual_spell_impact",
            &["1", &target, "10", "50000"],
        );
        shard.assert_call("debug_advance_virtual_clock", &["50000"]);
        assert_eq!(
            shard.query_rows(&format!(
                "SELECT health FROM game_world_entity WHERE guid = {target}"
            ))[0]["health"],
            "990"
        );
        assert_eq!(
            shard.query_rows(&format!(
                "SELECT threat FROM game_threat WHERE creature_guid = {target} AND source_guid = 1"
            ))[0]["threat"],
            "10"
        );
        assert_eq!(
            shard
                .query_rows(&format!(
                    "SELECT attacker_guid FROM game_melee_attack WHERE attacker_guid = {target}"
                ))
                .is_empty(),
            reaction == 0,
            "reaction state {reaction} after spell damage"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn scheduled_retaliation_turns_an_away_facing_defender_and_swings() {
    let shard = stage("retaliation-turn");
    // Spawn two yards ahead, facing away. Leave both movement and melee
    // scheduled, unlike the frozen movement fixtures in swing_clock.
    shard.assert_sql("UPDATE game_world_entity SET orientation = 0 WHERE guid = 1");
    let wolf = creature(&shard, 1);
    // This check needs an already-ready hand, independent of the turn.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET world_entry_micros = 1799999997000000 WHERE guid = {wolf}"
    ));
    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &["1", &wolf, "10", "50000"],
    );
    shard.assert_call("debug_advance_roll_batch", &["30"]);
    let position = shard.query_rows(&format!(
        "SELECT orientation FROM game_world_entity WHERE guid = {wolf}"
    ));
    assert!(
        (number::<f32>(&position[0], "orientation").abs() - std::f32::consts::PI).abs() < 0.001
    );
    let attack = shard.query_rows(&format!(
        "SELECT target_guid, last_swing_ms, swing_interval_ms FROM game_melee_attack WHERE attacker_guid = {wolf}"
    ));
    assert_eq!(attack[0]["target_guid"], "1");
    let elapsed =
        number::<u32>(&attack[0], "last_swing_ms").wrapping_sub(1_800_000_000_000u64 as u32);
    assert!((1..=1500).contains(&elapsed));
    // A blocked hand stamps only a retry (at most one 400 ms batch).
    assert_eq!(attack[0]["swing_interval_ms"], "2000");
}

// Creature::UpdateEntry starts the hand at creation. AttackStop does
// not rewind it, and a same-entry respawn skips UpdateEntry.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_creature_hand_runs_from_creation_across_contacts_but_not_from_same_entry_respawn() {
    let shard = stage("creature-initial-hand");
    shard.assert_sql("UPDATE game_world_entity SET orientation = 0 WHERE guid = 1");
    let wolf = creature(&shard, 1);
    let hit = || {
        shard.assert_call(
            "debug_stage_virtual_spell_impact",
            &["1", &wolf, "10", "50000"],
        )
    };
    let advance = |ticks: u32| shard.assert_call("debug_advance_roll_batch", &[&ticks.to_string()]);
    let attack = || {
        shard.query_rows(&format!("SELECT last_swing_ms, swing_interval_ms FROM game_melee_attack WHERE attacker_guid = {wolf}"))
    };
    let stamp = || {
        let rows = attack();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["swing_interval_ms"], "2000");
        number::<u32>(&rows[0], "last_swing_ms").wrapping_sub(1_800_000_000_000u64 as u32)
    };
    advance(5);
    hit();
    advance(25);
    assert_eq!(
        stamp(),
        0,
        "a newly created defender still waits at 1500 ms"
    );
    advance(15);
    let first = stamp();
    assert!((2000..=2250).contains(&first), "first swing at {first}");

    shard.assert_call("debug_logout_character", &["1"]);
    assert!(attack().is_empty());
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_sql("UPDATE game_world_entity SET godmode = true WHERE guid = 1");
    hit();
    advance(10);
    assert_eq!(
        stamp(),
        first,
        "the next contact keeps the remaining interval"
    );
    advance(36);
    assert!((first + 2000..=first + 2250).contains(&stamp()));

    // The corpse outlasts the old hand. Hit inside the first two seconds
    // of its second life to distinguish respawn from a fresh creation.
    shard.assert_sql(&format!(
        "UPDATE game_creature_spawn SET respawn_secs = 3 WHERE guid = {wolf}"
    ));
    shard.assert_call("debug_kill_creature", &["1", &wolf]);
    advance(80);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT life_seq FROM game_creature_spawn WHERE guid = {wolf}"
        ))[0]["life_seq"],
        "2"
    );
    hit();
    advance(16);
    assert!(
        (8550..=9350).contains(&stamp()),
        "same entry skips the creation reset"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn passive_threat_keeps_both_units_in_combat_without_regeneration() {
    let shard = stage("passive-combat-threat");
    let target = creature(&shard, 0);
    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &["1", &target, "10", "50000"],
    );
    shard.assert_call("debug_advance_roll_batch", &["200"]);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT health FROM game_world_entity WHERE guid = {target}"
        ))[0]["health"],
        "990"
    );
    for guid in ["1", &target] {
        let flags = shard.query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE guid = {guid}"
        ))[0]["unit_flags"]
            .parse::<u32>()
            .unwrap();
        assert_ne!(flags & lyracore_shared::constants::unit_flags::IN_COMBAT, 0);
    }
    assert!(shard
        .query_rows(&format!(
            "SELECT attacker_guid FROM game_melee_attack WHERE attacker_guid = {target}"
        ))
        .is_empty());
    move_by(&shard, 100.0);
    shard.assert_call("debug_advance_roll_batch", &["700"]);
    assert!(
        !shard
            .query_rows(&format!(
                "SELECT id FROM game_threat WHERE creature_guid = {target}"
            ))
            .is_empty(),
        "passive combat must survive the ordinary melee leash while its grid stays active"
    );
    escape(&shard, 1000.0);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT health FROM game_world_entity WHERE guid = {target}"
        ))[0]["health"],
        "1000",
        "evade restores the passive creature's health"
    );
    for guid in ["1", &target] {
        let flags = shard.query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE guid = {guid}"
        ))[0]["unit_flags"]
            .parse::<u32>()
            .unwrap();
        assert_eq!(flags & lyracore_shared::constants::unit_flags::IN_COMBAT, 0);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn healing_adds_threat_to_a_passive_creatures_combat() {
    let shard = stage("passive-healing-threat");
    let target = creature(&shard, 0);
    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &["1", &target, "10", "50000"],
    );
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    shard.assert_sql("UPDATE game_world_entity SET health = 90, max_health = 100 WHERE guid = 1");
    shard.assert_call(
        "debug_cast_at",
        &["1", &MINOR_HEALING_SPELL.to_string(), "1"],
    );
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT threat FROM game_threat WHERE creature_guid = {target} AND source_guid = 1"
        ))[0]["threat"],
        "15"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn natural_escape_from_passive_combat_restores_mounting_and_logout() {
    let shard = stage("passive-mount-gate");
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([1])).unwrap();
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_learn_riding", &["1", "75"]);
    let target = creature(&shard, 0);
    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &["1", &target, "10", "50000"],
    );
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    let refused = shard.call(
        "debug_cast_at",
        &["1", &FIXTURE_MOUNT_SPELL.to_string(), "1"],
    );
    assert!(!refused.status.success());
    assert!(format!(
        "{}{}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    )
    .contains("combat"));
    let refused = wire
        .call("native_world_receive", json!([0x4bu32, Vec::<u8>::new()]))
        .unwrap();
    assert!(
        refused
            .packets()
            .iter()
            .any(|packet| packet.opcode == Some(0x4c) && packet.body == [1, 0, 0, 0, 0]),
        "the wire refuses logout while the passive creature retains threat"
    );
    escape(&shard, 1000.0);
    shard.assert_call(
        "debug_cast_at",
        &["1", &FIXTURE_MOUNT_SPELL.to_string(), "1"],
    );
    // Resting permits instant logout only after combat ends.
    let character = shard.query_rows("SELECT player_flags FROM game_world_entity WHERE guid = 1");
    let flags = number::<u32>(&character[0], "player_flags")
        | lyracore_shared::constants::player_flags::RESTING;
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET player_flags = {flags} WHERE guid = 1"
    ));
    let accepted = wire
        .call("native_world_receive", json!([0x4bu32, Vec::<u8>::new()]))
        .unwrap();
    assert!(accepted
        .packets()
        .iter()
        .any(|packet| packet.opcode == Some(0x4c) && packet.body == [0, 0, 0, 0, 1]));
    assert!(
        accepted
            .packets()
            .iter()
            .any(|packet| packet.opcode == Some(0x4d)),
        "the wire completes logout after natural evade"
    );
    assert!(shard
        .query_rows("SELECT guid FROM game_world_entity WHERE guid = 1")
        .is_empty());
}

fn resist_fireball(shard: &Standalone) -> String {
    let target = creature(shard, 0);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 60 WHERE guid = {target}"
    ));
    shard.insert_row(
        "game_conformance_spell_random",
        &[
            ("character_guid", &1),
            ("target_guid", &target),
            ("state", &1),
        ],
    );
    shard.assert_call("debug_cast_at", &["1", "133", &target]);
    // Spell::DoAllEffectOnTarget adds initial threat on impact, even on
    // resist. Fireball travels at 24 yd/s with a five-yard minimum (208 ms).
    assert!(shard
        .query_rows(&format!(
            "SELECT threat FROM game_threat WHERE creature_guid = {target} AND source_guid = 1"
        ))
        .is_empty());
    shard.assert_call("debug_advance_roll_batch", &["5"]);
    target
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_resisted_hostile_spell_keeps_initial_threat_without_a_loot_tag() {
    let shard = stage("passive-initial-threat");
    let target = resist_fireball(&shard);
    let threats = shard.query_rows(&format!(
        "SELECT threat FROM game_threat WHERE creature_guid = {target} AND source_guid = 1"
    ));
    assert_eq!(threats.len(), 1);
    assert_eq!(threats[0]["threat"], "0");
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT health FROM game_world_entity WHERE guid = {target}"
        ))[0]["health"],
        "1000"
    );
    assert!(shard
        .query_rows(&format!(
            "SELECT creature_guid FROM game_creature_quest_tap WHERE creature_guid = {target}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn taxi_takeoff_clears_a_passive_creatures_threat_only_combat() {
    use lyracore_shared::constants::{taxi_fixture as taxi, unit_flags};

    let shard = stage("passive-taxi-threat");
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    let target = creature(&shard, 0);
    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &["1", &target, "10", "50000"],
    );
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    shard.assert_sql(&format!(
        "UPDATE game_threat SET threat = 0 WHERE creature_guid = {target} AND source_guid = 1"
    ));
    assert!(shard
        .query_rows("SELECT * FROM game_melee_attack")
        .is_empty());
    let in_combat = |guid: &str| {
        shard.query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE guid = {guid}"
        ))[0]["unit_flags"]
            .parse::<u32>()
            .unwrap()
            & unit_flags::IN_COMBAT
            != 0
    };
    assert!(in_combat(&target));
    shard.insert_row(
        "game_active_taxi_flight",
        &[
            ("character_guid", &1),
            ("path_id", &taxi::PATH_ID),
            ("source_node_id", &taxi::SOURCE_NODE_STORAGE_ID),
            ("destination_node_id", &taxi::DESTINATION_NODE_STORAGE_ID),
            ("mount_display_id", &1147),
            ("fare", &25),
        ],
    );
    shard.assert_call("gw_arm_taxi_flight", &[r#"{"guid":1,"ownership":null}"#]);
    assert!(shard
        .query_rows(&format!(
            "SELECT id FROM game_threat WHERE creature_guid = {target} AND source_guid = 1"
        ))
        .is_empty());
    assert!(
        !in_combat(&target),
        "a passive creature must leave combat after its last hostile reference goes offline"
    );
    assert!(
        !in_combat("1"),
        "arming an ordinary flight clears passenger combat"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_passive_creature_runs_its_script_once_on_each_combat_entry() {
    let shard = stage("passive-combat-script");
    let rules = "900001,aggro,100,4294967295,once,all,ordinary,any-posture,phase:1+help:20";
    let subject = &format!("entry:{TEST_WOLF_ENTRY}");
    shard.assert_call(
        "import_creature_ai_definitions",
        &[&lyracore_shared::eventai::encode_definition(subject, rules)],
    );
    let target = creature(&shard, 0);
    let ally = creature(&shard, 2);
    let phase = || {
        shard.query_rows(&format!(
            "SELECT phase FROM game_creature_ai_state WHERE creature_guid = {target}"
        ))[0]["phase"]
            .clone()
    };
    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &["1", &target, "10", "50000"],
    );
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    assert_eq!(phase(), "1");
    assert!(shard
        .query_rows(&format!(
            "SELECT attacker_guid FROM game_melee_attack WHERE attacker_guid = {ally}"
        ))
        .is_empty());
    shard.assert_sql(&format!(
        "UPDATE game_creature_ai_state SET phase = 2 WHERE creature_guid = {target}"
    ));
    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &["1", &target, "10", "50000"],
    );
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    assert_eq!(phase(), "2");
    escape(&shard, 1000.0);
    move_by(&shard, -1000.0);
    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &["1", &target, "10", "50000"],
    );
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    assert_eq!(phase(), "1");
}

fn move_by(shard: &Standalone, dx: f32) {
    let pose = shard.query_rows("SELECT x,y,z,last_move_ms FROM game_world_entity WHERE guid = 1");
    let time_ms = number::<u32>(&pose[0], "last_move_ms").wrapping_add(1000);
    let [x, y, z] = ["x", "y", "z"].map(|axis| number::<f32>(&pose[0], axis));
    shard.assert_call(
        "gw_movement_update",
        &[
            &actor("1"),
            &lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT.to_string(),
            "[0,0,0,0]",
            &(x + dx).to_string(),
            &y.to_string(),
            &z.to_string(),
            "0",
            &time_ms.to_string(),
        ],
    );
}

fn escape(shard: &Standalone, distance: f32) {
    move_by(shard, distance);
    shard.assert_call("debug_advance_roll_batch", &["700"]);
    assert!(
        shard
            .query_rows("SELECT id FROM game_threat WHERE source_guid = 1")
            .is_empty(),
        "an inactive creature grid must evade and discard threat"
    );
}

fn script(shard: &Standalone, rules: &str) {
    let subject = &format!("entry:{TEST_WOLF_ENTRY}");
    shard.assert_call(
        "import_creature_ai_definitions",
        &[&lyracore_shared::eventai::encode_definition(subject, rules)],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn passive_combat_suppresses_out_of_combat_timers_without_running_victim_events() {
    let shard = stage("passive-eventai-timers");
    script(&shard, "900001,aggro,100,4294967295,once,all,ordinary,any-posture,phase:1~900002,timer-ooc:0:0,100,4294967295,once,all,ordinary,any-posture,phase:2~900003,timer-combat:0:0,100,4294967295,once,all,ordinary,any-posture,phase:3~900004,health:0:100,100,4294967295,once,all,ordinary,any-posture,phase:4");
    let target = creature(&shard, 0);
    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &["1", &target, "10", "50000"],
    );
    shard.assert_call("debug_advance_roll_batch", &["20"]);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT phase FROM game_creature_ai_state WHERE creature_guid = {target}"
        ))[0]["phase"],
        "1"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn retained_passive_threat_retries_attack_start_after_becoming_defensive() {
    let shard = stage("passive-becomes-defensive");
    let target = resist_fireball(&shard);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT threat FROM game_threat WHERE creature_guid = {target}"
        ))[0]["threat"],
        "0"
    );
    shard.assert_call("debug_advance_roll_batch", &["80"]);
    assert!(shard
        .query_rows(&format!(
            "SELECT attacker_guid FROM game_melee_attack WHERE attacker_guid = {target}"
        ))
        .is_empty());
    shard.assert_sql(&format!(
        "UPDATE game_creature_ai_state SET react_state = 1 WHERE creature_guid = {target}"
    ));
    shard.assert_call("debug_advance_roll_batch", &["80"]);
    let attacks = shard.query_rows(&format!(
        "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {target}"
    ));
    assert_eq!(
        attacks.len(),
        1,
        "defensive reaction retries AttackStart for retained zero threat"
    );
    assert_eq!(attacks[0]["target_guid"], "1");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_active_object_keeps_passive_combat_until_its_grid_can_deactivate() {
    let shard = stage("passive-active-grid");
    let target = creature(&shard, 0);
    shard.assert_sql(&format!(
        "UPDATE game_creature_ai_state SET active_object = true WHERE creature_guid = {target}"
    ));
    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &["1", &target, "10", "50000"],
    );
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    move_by(&shard, 1000.0);
    shard.assert_call("debug_advance_roll_batch", &["700"]);
    assert!(
        !shard
            .query_rows(&format!(
                "SELECT id FROM game_threat WHERE creature_guid = {target}"
            ))
            .is_empty(),
        "an active object prevents grid deactivation even after the Character escapes"
    );
    shard.assert_sql(&format!(
        "UPDATE game_creature_ai_state SET active_object = false WHERE creature_guid = {target}"
    ));
    let at = shard
        .query_rows(&format!(
            "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {target}"
        ))
        .remove(0);
    shard.assert_call(
        "debug_spawn_gameobject",
        &[
            "5289001",
            "5",
            "0",
            "0",
            &at["map_id"],
            &at["x"],
            &at["y"],
            &at["z"],
            "0",
            "0",
            "0",
            "0",
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_gameobject SET spawn_flags = {} WHERE template_entry = 5289001",
        lyracore_shared::constants::creature_spawn_flags::ACTIVE
    ));
    shard.assert_call("debug_advance_roll_batch", &["700"]);
    assert!(
        !shard
            .query_rows(&format!(
                "SELECT id FROM game_threat WHERE creature_guid = {target}"
            ))
            .is_empty(),
        "a resident active GameObject keeps the same grid awake on its own"
    );
    shard.assert_sql(
        "UPDATE game_gameobject SET despawned = true, respawn_at_micros = 0 WHERE template_entry = 5289001"
    );
    shard.assert_call("debug_advance_roll_batch", &["700"]);
    assert!(shard
        .query_rows(&format!(
            "SELECT id FROM game_threat WHERE creature_guid = {target}"
        ))
        .is_empty());
}

fn set_pose(shard: &Standalone, guid: &str, (x, y): (f32, f32)) {
    use lyracore_shared::spatial::{grid_cell, grid_cell_id};
    let (gx, gy) = grid_cell(x, y);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {x}, y = {y}, grid_x = {gx}, grid_y = {gy}, \
         cell = {} WHERE guid = {guid}",
        grid_cell_id(gx, gy)
    ));
}

fn arrival_fixture(name: &str) -> (Standalone, String) {
    let shard = stage(name);
    for (id, faction, group, friends, enemies) in [(1, 1, 3, 2, 12), (14, 16, 8, 0, 1)] {
        shard.assert_sql(&format!(
            "DELETE FROM game_faction_template WHERE id = {id}"
        ));
        shard.insert_row(
            "game_faction_template",
            &[
                ("id", &id),
                ("faction", &faction),
                ("faction_group", &group),
                ("friend_group", &friends),
                ("enemy_group", &enemies),
            ],
        );
    }
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET aggro_range = 60 WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    let wolf = creature(&shard, 2);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = 14 WHERE guid = {wolf}"
    ));

    shard.assert_sql("UPDATE game_character SET played_total_secs = 1 WHERE guid = 1");
    (shard, wolf)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn arrival_aggro_turns_a_stationary_creature_only_on_its_movement_update() {
    let (shard, wolf) = arrival_fixture("arrival-facing");
    script(
        &shard,
        "900001,select-attacking:0:30,100,4294967295,once,all,ordinary,any-posture,phase:1",
    );
    let player = shard
        .query_rows("SELECT x, y, z FROM game_world_entity WHERE guid = 1")
        .remove(0);
    set_pose(
        &shard,
        &wolf,
        (number::<f32>(&player, "x") + 2.5, number(&player, "y")),
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET orientation = 0, z = {} WHERE guid = {wolf}",
        player["z"]
    ));
    shard.assert_sql("UPDATE game_world_entity SET godmode = false WHERE guid = 1");
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([1])).unwrap();
    let facing = || {
        number::<f32>(
            &shard.query_rows(&format!(
                "SELECT orientation FROM game_world_entity WHERE guid = {wolf}"
            ))[0],
            "orientation",
        )
    };
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {wolf}"
        ))[0]["target_guid"],
        "1"
    );
    assert_eq!(facing(), 0.0);
    // Before either unit deals damage, EventAI must be able to select the
    // noticed player without granting that player loot rights.
    let threat = shard.query_rows(&format!(
        "SELECT source_guid, threat, current_victim FROM game_threat WHERE creature_guid = {wolf}"
    ));
    assert_eq!(threat.len(), 1);
    assert_eq!(threat[0]["source_guid"], "1");
    assert_eq!(threat[0]["threat"], "0");
    assert_eq!(threat[0]["current_victim"], "true");
    assert!(shard
        .query_rows(&format!(
            "SELECT character_guid FROM game_creature_quest_tap WHERE creature_guid = {wolf}"
        ))
        .is_empty());
    shard.assert_call("debug_advance_roll_batch", &["20"]);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT phase FROM game_creature_ai_state WHERE creature_guid = {wolf}"
        ))[0]["phase"],
        "1"
    );
    assert!((facing().abs() - std::f32::consts::PI).abs() < 0.001);

    // The same target crosses behind the wolf while its hand becomes ready.
    // The melee pass must recheck facing before it resolves this swing.
    set_pose(
        &shard,
        "1",
        (number::<f32>(&player, "x") + 5.0, number(&player, "y")),
    );
    shard.assert_sql(&format!(
        "UPDATE game_melee_attack SET last_swing_ms = 0, swing_interval_ms = 0, swing_check_ms = 0 WHERE attacker_guid = {wolf}"
    ));
    shard.assert_call("debug_advance_roll_batch", &["2"]);
    assert!(facing().abs() < 0.001);
    let attack = shard.query_rows(&format!(
        "SELECT last_swing_ms, swing_error, swing_interval_ms FROM game_melee_attack WHERE attacker_guid = {wolf}"
    ));
    assert_ne!(attack[0]["last_swing_ms"], "0");
    assert_eq!(attack[0]["swing_error"], "0");
    assert_eq!(attack[0]["swing_interval_ms"], "2000");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_arriving_character_is_noticed_by_a_creature_whose_leg_draws_it_in_range() {
    use lyracore_shared::spatial::{grid_cell, GRID_CELL_SIZE, MAP_COORD_MAX};
    let (shard, wolf) = arrival_fixture("arrival-aggro-on-a-leg");
    // The leg draws the wolf inside the relocation notifier's 40 yd limit.
    // Its stored point in the same cell is outside the 100 yd visibility radius.
    let character = shard
        .query_rows("SELECT map_id, x, y, z FROM game_world_entity WHERE guid = 1")
        .remove(0);
    let (x, y): (f32, f32) = (number(&character, "x"), number(&character, "y"));
    let (gx, gy) = grid_cell(x, y);
    let east = MAP_COORD_MAX - gx as f32 * GRID_CELL_SIZE;
    let south = MAP_COORD_MAX - (gy + 1) as f32 * GRID_CELL_SIZE;
    let arrival = (east - 38.0, south + 1.0);
    let drawn = (east + 1.0, south + 1.0);
    let stored = (east + 49.75, south + 49.75);
    assert_eq!(grid_cell(drawn.0, drawn.1), grid_cell(stored.0, stored.1));
    assert!((stored.0 - arrival.0).hypot(stored.1 - arrival.1) > 100.0);
    shard.assert_call(
        "debug_teleport",
        &[
            "1",
            &character["map_id"],
            &arrival.0.to_string(),
            &arrival.1.to_string(),
            &character["z"],
            "0",
        ],
    );
    shard.assert_sql("UPDATE game_world_entity SET godmode = false WHERE guid = 1");
    set_pose(&shard, &wolf, stored);
    shard.assert_call(
        "debug_encounter_move",
        &[
            &wolf,
            &drawn.0.to_string(),
            &drawn.1.to_string(),
            &character["z"],
            "false",
        ],
    );
    // Halfway along a leg from the stored point past the drawn point to twice as far.
    let now: i64 = number(
        &shard.query_rows("SELECT now_micros FROM game_conformance_clock WHERE id = 0")[0],
        "now_micros",
    );
    shard.assert_sql(&format!(
        "UPDATE game_creature_spline SET sx = {}, sy = {}, dx = {}, dy = {}, dur_ms = 10000, \
         start_micros = {} WHERE guid = {wolf}",
        stored.0,
        stored.1,
        2.0 * drawn.0 - stored.0,
        2.0 * drawn.1 - stored.1,
        now - 5_000_000
    ));

    // Exercise the arrival notifier itself. A first-login cinematic makes
    // the Character untargetable until a later proximity check.
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([1])).unwrap();
    let attack = shard.query_rows(&format!(
        "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {wolf}"
    ));
    assert_eq!(
        attack.first().map(|row| row["target_guid"].as_str()),
        Some("1"),
        "the wolf its leg draws 39 yd away notices the arriving Character"
    );
}
