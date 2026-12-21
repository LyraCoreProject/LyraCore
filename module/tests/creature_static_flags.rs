mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::creature_traits::{
    DESPAWNS_INSTANTLY, NO_MELEE, NO_REGENERATION, UNKILLABLE,
};
use lyracore_shared::constants::unit_flags::IN_COMBAT;
use lyracore_shared::guid;
use lyracore_shared::spell::taxonomy::{CAST_FLAG_IGNORE_RESISTANCES, E_DAMAGE, T_TARGET_ENEMY};
use std::time::{Duration, Instant};
use support::{
    enter_viewer, event_rows, fence_subscription, load_spawns, number, poll_until,
    subscribe_with_fence, world_spawn, NativeAudience, ReducerConnection, Row, Standalone,
    POLL_TIMEOUT,
};

const DAMAGE_SPELL: u32 = 5_150_401;
const PLAYER_HEALTH: u32 = 10_000;
// vmangos SpellMissInfo in game_spell_cast_event_live.miss_info.
const MISS_NONE: &str = "0";
const SMSG_ATTACKSTART: u16 = 0x0143;

fn publish(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard
}

/// A Shard on the virtual clock with Character 1 in the world.
fn stage(name: &str) -> Standalone {
    let shard = publish(name);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = {PLAYER_HEALTH}, max_health = {PLAYER_HEALTH} \
         WHERE guid = 1"
    ));
    shard
}

fn set_template_traits(shard: &Standalone, traits: u32) {
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET traits = {traits} WHERE entry = {TEST_WOLF_ENTRY}"
    ));
}

/// Spawns a passive wolf beside Character 1 from a template carrying `traits`.
fn wolf_with(shard: &Standalone, traits: u32) -> u64 {
    set_template_traits(shard, traits);
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .map(|row| number::<u64>(row, "guid"))
        .max()
        .expect("the spawned wolf must exist");
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_ai_state WHERE creature_guid = {wolf}"
    ));
    shard.insert_row(
        "game_creature_ai_state",
        &[
            ("creature_guid", &wolf),
            ("engagement_id", &1),
            ("react_state", &0),
        ],
    );
    wolf
}

fn entities(shard: &Standalone, guid: u64) -> Vec<Row> {
    shard.query_rows(&format!(
        "SELECT * FROM game_world_entity WHERE guid = {guid}"
    ))
}

fn entity(shard: &Standalone, guid: u64) -> Row {
    entities(shard, guid)
        .pop()
        .unwrap_or_else(|| panic!("unit {guid} must be in the world"))
}

fn health(shard: &Standalone, guid: u64) -> u32 {
    number(&entity(shard, guid), "health")
}

/// The units that have broadcast SMSG_ATTACKSTART, read once `last` has.
fn attack_starters(viewer: &mut ReducerConnection, last: u64) -> Vec<u64> {
    let deadline = Instant::now() + POLL_TIMEOUT;
    let mut packets = viewer.drain_packets();
    loop {
        let starters: Vec<u64> = packets
            .iter()
            .filter(|packet| packet.opcode == Some(SMSG_ATTACKSTART))
            .filter_map(|packet| match packet.audience {
                NativeAudience::Aoi { entity_guid, .. } => Some(entity_guid),
                _ => None,
            })
            .collect();
        if starters.contains(&last) {
            return starters;
        }
        assert!(
            Instant::now() < deadline,
            "{last} must send SMSG_ATTACKSTART"
        );
        packets.extend(viewer.wait_for_packets(Duration::from_secs(1)).unwrap());
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_unkillable_creature_keeps_its_last_point_of_health() {
    let shard = stage("creature-static-unkillable");
    let wolf = wolf_with(&shard, UNKILLABLE);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &DAMAGE_SPELL),
            ("name", &"Unkillable fixture"),
            ("range_yd", &30),
            ("is_negative", &true),
            ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(DAMAGE_SPELL, 0)),
            ("spell_id", &DAMAGE_SPELL),
            ("effect_index", &0),
            ("kind", &E_DAMAGE),
            ("base_points", &5_000),
            ("target", &T_TARGET_ENEMY),
        ],
    );
    shard.assert_call("debug_set_health", &[&wolf.to_string(), "20"]);
    let events = subscribe_with_fence(
        &shard,
        &["SELECT * FROM game_spell_cast_event_live WHERE kind = 2"],
    );
    shard.assert_call(
        "debug_cast_at",
        &["1", &DAMAGE_SPELL.to_string(), &wolf.to_string()],
    );
    shard.assert_call("debug_advance_roll_batch", &["40"]);
    fence_subscription(&shard, &events);
    assert!(
        event_rows(&events, "game_spell_cast_event_live")
            .iter()
            .any(|go| go["miss_info"] == MISS_NONE),
        "a spell that ignores resistances lands"
    );
    let wolf = entity(&shard, wolf);
    assert_eq!(
        (wolf["health"].as_str(), wolf["dead"].as_str()),
        ("1", "false"),
        "vmangos holds an unkillable creature at 1 health"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_whose_template_has_no_melee_holds_the_fight_and_never_swings() {
    let shard = stage("creature-static-no-melee");
    let (_, mut viewer) = enter_viewer(&shard, "Watcher");
    let wolf = wolf_with(&shard, NO_MELEE);
    let events = subscribe_with_fence(&shard, &["SELECT * FROM game_combat_event_live"]);
    // The hit puts both units in combat. The passive wolf still needs an explicit victim.
    shard.assert_call("debug_apply_damage", &[&wolf.to_string(), "1", "1"]);
    shard.assert_call("debug_engage", &[&wolf.to_string(), "1"]);

    shard.force_melee_swing(wolf);
    shard.assert_call("debug_advance_roll_batch", &["4"]);
    fence_subscription(&shard, &events);
    assert!(event_rows(&events, "game_combat_event_live")
        .iter()
        .all(|swing| swing["attacker_guid"] != wolf.to_string()));
    assert_eq!(health(&shard, 1), PLAYER_HEALTH);
    for unit in [wolf, 1] {
        assert_ne!(
            number::<u32>(&entity(&shard, unit), "unit_flags") & IN_COMBAT,
            0,
            "unit {unit} is in the fight"
        );
    }
    let fighter = wolf_with(&shard, 0);
    shard.assert_call("debug_engage", &[&fighter.to_string(), "1"]);
    assert!(
        !attack_starters(&mut viewer, fighter).contains(&wolf),
        "a creature with no melee sends no SMSG_ATTACKSTART"
    );

    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET traits = 0 WHERE guid = {wolf}"
    ));
    shard.force_melee_swing(wolf);
    shard.assert_call("debug_advance_roll_batch", &["4"]);
    fence_subscription(&shard, &events);
    assert!(
        event_rows(&events, "game_combat_event_live")
            .iter()
            .any(|swing| swing["attacker_guid"] == wolf.to_string()),
        "without the trait the same creature swings"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_that_does_not_regenerate_stays_hurt() {
    let shard = stage("creature-static-no-regen");
    shard.assert_sql("UPDATE game_world_entity SET godmode = true WHERE guid = 1");
    let stays = wolf_with(&shard, NO_REGENERATION);
    let heals = wolf_with(&shard, 0);
    for wolf in [stays, heals] {
        shard.assert_call("debug_set_health", &[&wolf.to_string(), "10"]);
    }

    for _ in 0..20 {
        shard.assert_call("debug_advance_roll_batch", &["20"]);
        if health(&shard, heals) > 10 {
            break;
        }
    }
    assert!(
        health(&shard, heals) > 10,
        "a creature without the trait regenerates out of combat"
    );
    assert_eq!(health(&shard, stays), 10);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spawn_starts_at_its_share_of_health() {
    let shard = publish("creature-static-spawn-health");
    set_template_traits(&shard, NO_REGENERATION);
    let (viewer_guid, _viewer) = enter_viewer(&shard, "Watcher");
    let at = entity(&shard, viewer_guid);
    let wolf = guid::creature(TEST_WOLF_ENTRY, 900_011);
    load_spawns(
        &shard,
        "insert",
        &[lyracore_module::CreatureSpawn {
            health_percent: 60,
            ..world_spawn(
                wolf,
                TEST_WOLF_ENTRY,
                number(&at, "map_id"),
                [
                    number::<f32>(&at, "x") + 5.0,
                    number(&at, "y"),
                    number(&at, "z"),
                ],
                0,
                0,
            )
        }],
    );
    assert!(
        poll_until(POLL_TIMEOUT, || !entities(&shard, wolf).is_empty()),
        "the loaded spawn must enter the world"
    );

    let wolf = entity(&shard, wolf);
    let max: u32 = number(&wolf, "max_health");
    assert_eq!(number::<u32>(&wolf, "health"), (max * 60 / 100).max(1));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_that_despawns_instantly_leaves_no_corpse() {
    let shard = stage("creature-static-despawn");
    let gone = wolf_with(&shard, DESPAWNS_INSTANTLY);
    let lies = wolf_with(&shard, 0);
    for wolf in [gone, lies] {
        shard.assert_call("debug_kill_creature", &["1", &wolf.to_string()]);
    }

    shard.assert_call("debug_advance_roll_batch", &["200"]);

    assert!(
        entities(&shard, gone).is_empty(),
        "vmangos gives this creature's corpse one millisecond"
    );
    assert_eq!(
        entities(&shard, lies).len(),
        1,
        "a corpse without the trait still lies ten seconds after the kill"
    );
}
