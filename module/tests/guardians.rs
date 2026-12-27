mod support;

use lyracore_package_delta::fixture_ids::{FLIGHT_MASTER_ENTRY, TEST_WOLF_ENTRY};
use lyracore_package_delta::packed_spell_effect_id;
use std::time::Duration;
use support::{poll_until, Standalone};

const SPELL: u32 = 5_090_701;

fn stage(duration_ms: u32) -> (Standalone, String) {
    let mut shard = Standalone::start("spell-guardians");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    if duration_ms != 0 {
        shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    }
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_set_level", &["1", "60"]);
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
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &FLIGHT_MASTER_ENTRY.to_string(), "2"],
    );
    let owner = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {FLIGHT_MASTER_ENTRY}"
        ))
        .into_iter()
        .map(|row| row["guid"].parse::<u64>().unwrap())
        .max()
        .unwrap()
        .to_string();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = 14 WHERE guid = {owner}"
    ));
    shard.assert_sql(&format!("UPDATE game_creature_template SET faction_template = 35, level = 19, max_level = 20 WHERE entry = {TEST_WOLF_ENTRY}"));
    let rules = "1,spawn,100,4294967295,once,all,ordinary,npc-flags:gossip-and-quest~2,aggro,100,4294967295,once,all,ordinary,phase:2";
    shard.assert_call(
        "import_creature_ai_definitions",
        &[
            &serde_json::to_string(&lyracore_shared::eventai::encode_definition(
                &format!("entry:{TEST_WOLF_ENTRY}"),
                rules,
            ))
            .unwrap(),
        ],
    );
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &SPELL),
            ("name", &"Guardian fixture"),
            ("duration_ms", &duration_ms),
            ("school_mask", &1),
            ("max_duration_ms", &duration_ms),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SPELL, 0)),
            ("spell_id", &SPELL),
            ("kind", &39),
            ("base_points", &2),
            ("die_sides", &1),
            ("p_0", &TEST_WOLF_ENTRY),
            ("p_0_kind", &9),
        ],
    );
    shard.assert_call(
        "debug_cast_spell_at",
        &[&owner, &SPELL.to_string(), &owner, "0", "0", "0"],
    );
    (shard, owner)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn guardians_attack_players_survive_owner_death_and_expire_in_combat() {
    let (shard, owner) = stage(12_000);
    let rows = shard.query_rows(&format!(
        "SELECT guid,faction_template,level,npc_flags FROM game_world_entity WHERE owner_guid = {owner}"
    ));
    assert_eq!(rows.len(), 2);
    // Owned guardians choose targets on the four-second pet sense cycle.
    // Advance all 32 slices before querying either guardian, including the last slice.
    shard.assert_call("debug_advance_roll_batch", &["80"]);
    for row in &rows {
        assert_eq!(row["faction_template"], "14");
        assert!(matches!(row["level"].as_str(), "19" | "20"));
        assert_eq!(row["level"], rows[0]["level"]);
        assert_eq!(row["npc_flags"], "3");
        let attack = shard.query_rows(&format!(
            "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {}",
            row["guid"]
        ));
        assert_eq!(attack.len(), 1, "guardian {} did not engage", row["guid"]);
        assert_eq!(attack[0]["target_guid"], "1");
        assert_eq!(
            shard.query_rows(&format!(
                "SELECT phase FROM game_creature_ai_state WHERE creature_guid = {}",
                row["guid"]
            ))[0]["phase"],
            "2"
        );
    }
    shard.assert_call("debug_kill_creature", &["1", &owner]);
    shard.assert_call("debug_advance_roll_batch", &["20"]);
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE owner_guid = {owner}"
            ))
            .len(),
        2
    );
    // The original twelve-second lifetime continues after owner death.
    shard.assert_call("debug_advance_roll_batch", &["140"]);
    assert!(shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE owner_guid = {owner}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_guardian_without_a_lifetime_runs_no_timer_and_leaves_an_owner_out_of_range() {
    let (shard, owner) = stage(0);
    let timers = || {
        let mut ids: Vec<u64> = shard
            .query_rows("SELECT scheduled_id FROM game_creature_ai_summon_expiry")
            .iter()
            .map(|row| support::number(row, "scheduled_id"))
            .collect();
        ids.sort_unstable();
        ids
    };
    std::thread::sleep(Duration::from_secs(1));
    let armed = timers();
    assert_eq!(armed.len(), 2);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(timers(), armed, "a guardian's timer waits for a real end");

    let at = &shard.query_rows(&format!(
        "SELECT x FROM game_world_entity WHERE guid = {owner}"
    ))[0];
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, x = {} WHERE guid = {owner}",
        support::number::<f32>(at, "x") + 150.0
    ));
    assert!(poll_until(Duration::from_secs(5), || shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE owner_guid = {owner}"
        ))
        .is_empty()));
    assert!(timers().is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn fifteen_guardians_allow_a_full_cast_and_more_than_fifteen_prevent_another() {
    for (amount, total) in [(1, 16), (2, 17)] {
        let (shard, owner) = stage(0);
        shard.assert_sql(
            "UPDATE game_world_entity SET health = 100000, max_health = 100000 WHERE guid = 1",
        );
        for (amount, expected) in [(13, 15), (amount, total), (2, total)] {
            shard.assert_sql(&format!(
                "UPDATE game_spell_effect SET base_points = {amount} WHERE spell_id = {SPELL}"
            ));
            shard.assert_call(
                "debug_cast_spell_at",
                &[&owner, &SPELL.to_string(), &owner, "0", "0", "0"],
            );
            assert_eq!(
                shard
                    .query_rows(&format!(
                        "SELECT guid FROM game_world_entity WHERE owner_guid = {owner}"
                    ))
                    .len(),
                expected,
            );
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_guardian_leaves_a_non_lootable_corpse_for_fifteen_seconds() {
    let (shard, owner) = stage(0);
    let guardian = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE owner_guid = {owner}"
        ))
        .remove(0)["guid"]
        .clone();
    shard.assert_call("debug_kill_creature", &["1", &guardian]);
    std::thread::sleep(Duration::from_secs(1));
    let corpse = shard.query_rows(&format!(
        "SELECT health,dead,dynamic_flags FROM game_world_entity WHERE guid = {guardian}"
    ));
    assert_eq!(corpse.len(), 1);
    assert_eq!(corpse[0]["health"], "0");
    assert_eq!(corpse[0]["dead"], "true");
    assert_eq!(corpse[0]["dynamic_flags"], "0");
    assert!(poll_until(Duration::from_secs(18), || shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE guid = {guardian}"
        ))
        .is_empty()));
}

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn a_placed_dummy_keeps_its_passive_and_expires_as_a_guardian_corpse() {
    use lyracore_shared::constants::unit_flags;
    use lyracore_shared::spell::taxonomy::{
        A_FLAG, A_PERIODIC_SELF_TRIGGER, E_SUMMON_GUARDIANS, E_THREAT, P_ENTRY, T_AREA_ENEMY,
        T_SELF,
    };

    let mut shard = Standalone::start("target-dummy");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    // The seeded wolf is only sqrt(8² + 5²) yards from the placement.
    // Inspect the cast before the first movement, combat or periodic tick.
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    let player = shard
        .query_rows("SELECT x, y, z, faction_template FROM game_world_entity WHERE guid = 1")
        .remove(0);
    let (x, y, z) = support::position(&player);
    shard.insert_row(
        "game_creature_template",
        &[
            ("entry", &2673),
            ("name", &"Target Dummy"),
            ("level", &20),
            ("max_level", &20),
            ("health", &100),
            ("max_level_health", &100),
            ("scale", &1),
            ("faction_template", &14),
            ("base_attack_time_ms", &2000),
        ],
    );
    for (id, kind, target, duration) in [
        (4071, E_SUMMON_GUARDIANS, T_SELF, 0),
        (4044, A_PERIODIC_SELF_TRIGGER, T_SELF, 0),
        (4507, A_FLAG, T_AREA_ENEMY, 5000),
        (4045, E_THREAT, T_AREA_ENEMY, 0),
    ] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &"Target Dummy"),
                ("range_yd", &10),
                ("duration_ms", &duration),
                ("max_duration_ms", &duration),
                ("school_mask", &1),
            ],
        );
        let (entry, param, aura, period, trigger) = match id {
            4071 => (2673, P_ENTRY, 0, 0, 0),
            4044 => (0, 0, 0, 3000, 4045),
            4507 => (0, 0, 11, 0, 0),
            _ => (0, 0, 0, 0, 0),
        };
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(id, 0)),
                ("spell_id", &id),
                ("kind", &kind),
                ("target", &target),
                ("base_points", &1),
                ("die_sides", &1),
                ("p_0", &entry),
                ("p_0_kind", &param),
                ("p_1", &aura),
                ("period_ms", &period),
                ("trigger_spell", &trigger),
            ],
        );
    }
    shard.assert_call(
        "debug_cast_spell_at",
        &[
            "1",
            "4071",
            "0",
            &(x + 2.).to_string(),
            &y.to_string(),
            &z.to_string(),
        ],
    );
    let dummy = shard.query_rows("SELECT guid, x, y, z, faction_template, unit_flags FROM game_world_entity WHERE entry = 2673 AND owner_guid = 1").remove(0);
    assert_eq!(dummy["faction_template"], player["faction_template"]);
    assert_eq!(
        support::number::<u32>(&dummy, "unit_flags"),
        unit_flags::PLAYER_CONTROLLED
    );
    assert!((support::position(&dummy).0 - x - 2.).abs() < 0.01);
    let guid = &dummy["guid"];
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {guid} AND spell_id = 4044"
            ))
            .len(),
        1
    );
    // TimedDeath expires strictly after 15 s, even if combat has started.
    shard.assert_call("debug_advance_roll_batch", &["320"]);
    let corpse = shard.query_rows(&format!(
        "SELECT dead, health FROM game_world_entity WHERE guid = {guid}"
    ));
    assert_eq!(corpse.len(), 1, "the guardian leaves a corpse");
    assert_eq!(corpse[0]["dead"], "true");
    assert_eq!(corpse[0]["health"], "0");
}
