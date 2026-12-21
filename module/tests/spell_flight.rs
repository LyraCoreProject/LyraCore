mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_protocol::codec;
use lyracore_shared::spell::taxonomy::{
    A_MOD_SPEED, CAST_FLAG_ALWAYS_HIT, CAST_FLAG_CANNOT_CRIT, CAST_FLAG_IGNORE_RESISTANCES,
    E_DAMAGE, E_ENERGIZE, E_POWER_BURN, P_SPEED_KIND, SPEED_MOVE, T_TARGET_ENEMY,
};
use serde_json::json;
use support::{event_rows, fence_subscription, subscribe_with_fence, Standalone};

const PLAYER: u64 = 1;
const WOLF_HEALTH: u32 = 100_000;
const SLOW_BOLT: u32 = 5_136_301;
const FROST: u8 = 0x10;
const DAMAGE_CLASS_MAGIC: u8 = 1;
const BOLT_POINTS: i32 = 59;
const SLOW_POINTS: i32 = -50;
const DURATION_MS: u32 = 10_000;
const BOLT_SPEED_YPS: f32 = 28.0;
const APART_YD: f32 = 15.0;
// 20 ticks of 50 ms pass the 535 ms flight over 15 yards at 28 yd/s.
const FLIGHT_TICKS: &str = "20";

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_travelling_spells_slow_lands_with_its_damage_not_at_launch() {
    let mut standalone = Standalone::start("spell-flight-slow-at-impact");
    let wolf = stage(&mut standalone);

    cast(&standalone, wolf);
    let in_combat = |guid: u64| {
        let rows = standalone.query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE guid = {guid}"
        ));
        rows[0]["unit_flags"].parse::<u32>().unwrap()
            & lyracore_shared::constants::unit_flags::IN_COMBAT
            != 0
    };
    let retaliation = || {
        standalone.query_rows(&format!(
            "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {wolf}"
        ))
    };
    assert!(
        retaliation().is_empty(),
        "the wolf cannot pursue a missile still in flight"
    );
    assert!(in_combat(PLAYER), "the caster enters combat at launch");
    assert!(!in_combat(wolf), "the missile has not reached its victim");
    assert_eq!(
        slow_stacks(&standalone, wolf),
        None,
        "vmangos applies a travelling spell's Aura when it reaches its target"
    );
    assert_eq!(health(&standalone, wolf), WOLF_HEALTH);
    assert_eq!(
        standalone
            .query_rows(&format!(
                "SELECT scheduled_id FROM game_pending_spell_impact WHERE target_guid = {wolf}"
            ))
            .len(),
        1,
        "one impact carries the damage and the slow"
    );

    standalone.assert_call("debug_advance_roll_batch", &[FLIGHT_TICKS]);
    assert!(slow_stacks(&standalone, wolf).is_some());
    assert!(health(&standalone, wolf) < WOLF_HEALTH);
    assert_eq!(retaliation()[0]["target_guid"], PLAYER.to_string());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_travelling_spell_awards_no_table_threat_when_its_target_becomes_friendly() {
    let mut shard = Standalone::start("spell-flight-friendly-no-threat");
    let wolf = stage(&mut shard);
    shard.insert_row(
        "game_spell_threat",
        &[
            ("spell_id", &SLOW_BOLT),
            ("threat", &100),
            ("multiplier", &1.0),
            ("inverse_effect_mask", &0),
        ],
    );
    cast(&shard, wolf);
    let impacts = || {
        shard.query_rows(&format!(
            "SELECT scheduled_id FROM game_pending_spell_impact WHERE target_guid = {wolf}"
        ))
    };
    assert_eq!(impacts().len(), 1);
    let faction = 5_136_399;
    shard.insert_row(
        "game_faction_template",
        &[
            ("id", &faction),
            ("faction", &faction),
            ("faction_group", &1),
            ("friend_group", &1),
        ],
    );
    for guid in [PLAYER, wolf] {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET faction_template = {faction} WHERE guid = {guid}"
        ));
    }

    shard.assert_call("debug_advance_roll_batch", &[FLIGHT_TICKS]);

    assert!(impacts().is_empty());
    assert_eq!(health(&shard, wolf), WOLF_HEALTH);
    assert!(shard
        .query_rows(&format!(
            "SELECT threat FROM game_threat WHERE creature_guid = {wolf} AND source_guid = {PLAYER}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_target_that_dies_while_the_spell_travels_gets_no_aura() {
    let mut standalone = Standalone::start("spell-flight-dead-target");
    let wolf = stage(&mut standalone);
    let auras = subscribe_with_fence(
        &standalone,
        &[&format!(
            "SELECT * FROM game_aura WHERE target_guid = {wolf}"
        )],
    );

    cast(&standalone, wolf);
    standalone.assert_call(
        "debug_kill_creature",
        &[&PLAYER.to_string(), &wolf.to_string()],
    );
    assert_eq!(
        standalone.query_rows(&format!(
            "SELECT dead FROM game_world_entity WHERE guid = {wolf}"
        ))[0]["dead"],
        "true"
    );

    standalone.assert_call("debug_advance_roll_batch", &[FLIGHT_TICKS]);
    fence_subscription(&standalone, &auras);
    assert!(
        auras.inserts("game_aura").is_empty(),
        "vmangos Unit::AddSpellAuraHolder refuses an Aura on a dead unit, so none is ever placed"
    );
    assert!(standalone
        .query_rows(&format!(
            "SELECT scheduled_id FROM game_pending_spell_impact WHERE target_guid = {wolf}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_travelling_spell_from_a_character_that_logs_out_does_not_land() {
    let mut standalone = Standalone::start("spell-flight-caster-logs-out");
    let wolf = stage(&mut standalone);
    cast(&standalone, wolf);

    standalone.assert_call("debug_logout_character", &[&PLAYER.to_string()]);
    standalone.assert_call("debug_advance_roll_batch", &[FLIGHT_TICKS]);

    assert_eq!(
        (health(&standalone, wolf), slow_stacks(&standalone, wolf)),
        (WOLF_HEALTH, None),
        "vmangos kills the caster's spell events with the caster, so nothing lands"
    );
    assert!(standalone
        .query_rows(&format!(
            "SELECT scheduled_id FROM game_pending_spell_impact WHERE caster_guid = {PLAYER}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn boarding_a_taxi_absorbs_launch_damage_but_the_slow_lands() {
    let mut shard = Standalone::start("spell-flight-taxi");
    let wolf = stage(&mut shard);
    let events = subscribe_with_fence(&shard, &["SELECT * FROM game_spell_impact_event_live"]);
    cast(&shard, wolf);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {} WHERE guid = {wolf}",
        lyracore_shared::constants::unit_flags::TAXI_FLIGHT
    ));
    shard.assert_call("debug_advance_roll_batch", &[FLIGHT_TICKS]);
    fence_subscription(&shard, &events);
    let logs = event_rows(&events, "game_spell_impact_event_live");
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0]["damage"], "0");
    assert_eq!(logs[0]["absorbed"], BOLT_POINTS.to_string());
    assert_eq!(health(&shard, wolf), WOLF_HEALTH);
    assert!(slow_stacks(&shard, wolf).is_some());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_travelling_energize_logs_the_full_grant_once_at_impact() {
    let mut shard = Standalone::start("spell-flight-energize");
    let wolf = stage(&mut shard);
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([PLAYER]))
        .unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_0 = 0, power = 98, max_power = 100 WHERE guid = {wolf}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET kind = {E_ENERGIZE} WHERE id = {}",
        packed_spell_effect_id(SLOW_BOLT, 0)
    ));
    let launch = wire
        .call("debug_cast_at", json!([PLAYER, SLOW_BOLT, wolf]))
        .unwrap();
    assert!(launch
        .packets()
        .iter()
        .all(|p| p.opcode != Some(codec::SMSG_SPELLENERGIZELOG_OPCODE)));
    let impact = wire.call("debug_advance_roll_batch", json!([20])).unwrap();
    let logs: Vec<_> = impact
        .packets()
        .iter()
        .filter(|p| p.opcode == Some(codec::SMSG_SPELLENERGIZELOG_OPCODE))
        .map(|p| p.body.clone())
        .collect();
    assert_eq!(
        logs,
        [codec::build_spell_energize_log(
            wolf,
            PLAYER,
            SLOW_BOLT,
            0,
            BOLT_POINTS as u32
        )]
    );
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT power FROM game_world_entity WHERE guid = {wolf}"
        ))[0]["power"],
        "100"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_delayed_power_burn_joins_launch_damage_in_one_impact_log() {
    let mut shard = Standalone::start("spell-flight-burn");
    let wolf = stage(&mut shard);
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SLOW_BOLT, 2)),
            ("spell_id", &SLOW_BOLT),
            ("effect_index", &2u8),
            ("kind", &E_POWER_BURN),
            ("base_points", &50),
            ("p_1", &50),
            ("target", &T_TARGET_ENEMY),
        ],
    );
    // Spell::CheckCast (d9173eca, Spell.cpp:5889-5897) checks even the
    // third effect against the explicit target before launching the bolt.
    support::refused(
        &shard,
        "debug_cast_at",
        &[
            &PLAYER.to_string(),
            &SLOW_BOLT.to_string(),
            &wolf.to_string(),
        ],
        "drain requires the target's active power type",
    );
    support::give_active_mana(&shard, wolf, 100);
    let events = subscribe_with_fence(&shard, &["SELECT * FROM game_spell_impact_event_live"]);
    cast(&shard, wolf);
    // EffectPowerBurn caps against the remaining mana on arrival.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET power = 20 WHERE guid = {wolf}"
    ));
    shard.assert_call("debug_advance_roll_batch", &[FLIGHT_TICKS]);
    fence_subscription(&shard, &events);
    let logs = event_rows(&events, "game_spell_impact_event_live");
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0]["damage"], (BOLT_POINTS + 10).to_string());
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT power FROM game_world_entity WHERE guid = {wolf}"
        ))[0]["power"],
        "0"
    );
}

fn stage(standalone: &mut Standalone) -> u64 {
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("install_guid_range", &["0"]);
    standalone.assert_call("debug_spawn_player_entity", &["1"]);
    standalone.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    standalone.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    let wolf = standalone
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .filter_map(|row| row["guid"].parse::<u64>().ok())
        .max()
        .expect("the spawned wolf must exist");
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, armor = 0, level = 1, \
         health = {WOLF_HEALTH}, max_health = {WOLF_HEALTH} WHERE guid = {wolf}"
    ));
    let wolf_row = standalone.query_rows(&format!(
        "SELECT x, y FROM game_world_entity WHERE guid = {wolf}"
    ));
    let wolf_x: f32 = wolf_row[0]["x"].parse().unwrap();
    let wolf_y: f32 = wolf_row[0]["y"].parse().unwrap();
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {}, y = {wolf_y}, orientation = {} WHERE guid = {PLAYER}",
        wolf_x + APART_YD,
        std::f32::consts::PI
    ));
    stage_slow_bolt(standalone);
    wolf
}

fn stage_slow_bolt(standalone: &Standalone) {
    standalone.insert_row(
        "game_spell",
        &[
            ("spell_id", &SLOW_BOLT),
            ("name", &"Slow bolt fixture"),
            ("school_mask", &FROST),
            ("damage_class", &DAMAGE_CLASS_MAGIC),
            ("range_yd", &30),
            ("speed_yps", &BOLT_SPEED_YPS),
            ("duration_ms", &DURATION_MS),
            ("is_negative", &true),
            (
                "cast_flags",
                &(CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CANNOT_CRIT | CAST_FLAG_IGNORE_RESISTANCES),
            ),
        ],
    );
    standalone.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SLOW_BOLT, 0)),
            ("spell_id", &SLOW_BOLT),
            ("effect_index", &0u8),
            ("kind", &E_DAMAGE),
            ("base_points", &BOLT_POINTS),
            ("target", &T_TARGET_ENEMY),
        ],
    );
    standalone.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SLOW_BOLT, 1)),
            ("spell_id", &SLOW_BOLT),
            ("effect_index", &1u8),
            ("kind", &A_MOD_SPEED),
            ("base_points", &SLOW_POINTS),
            ("target", &T_TARGET_ENEMY),
            ("p_0", &i32::from(SPEED_MOVE)),
            ("p_0_kind", &P_SPEED_KIND),
        ],
    );
}

fn cast(standalone: &Standalone, wolf: u64) {
    standalone.assert_call(
        "debug_cast_at",
        &[
            &PLAYER.to_string(),
            &SLOW_BOLT.to_string(),
            &wolf.to_string(),
        ],
    );
}

fn slow_stacks(standalone: &Standalone, wolf: u64) -> Option<u8> {
    standalone
        .query_rows(&format!(
            "SELECT stacks FROM game_aura WHERE target_guid = {wolf} AND spell_id = {SLOW_BOLT}"
        ))
        .first()
        .map(|row| row["stacks"].parse().unwrap())
}

fn health(standalone: &Standalone, guid: u64) -> u32 {
    standalone.query_rows(&format!(
        "SELECT health FROM game_world_entity WHERE guid = {guid}"
    ))[0]["health"]
        .parse()
        .unwrap()
}
