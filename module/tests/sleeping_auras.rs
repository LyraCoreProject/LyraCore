//! The pulses and area Auras of creatures that nobody can see: docs/schema.md#sleeping-auras.
mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::type_mask;
use lyracore_shared::guid;
use lyracore_shared::spatial::cell_id_at;
use lyracore_shared::spell::taxonomy::{
    A_FLAG, A_MOD_STAT, A_PERIODIC_SELF_TRIGGER, CAST_FLAG_ALWAYS_HIT, CAST_FLAG_AREA_AURA,
    CAST_FLAG_CHANNELED, CAST_FLAG_IGNORE_RESISTANCES, E_DAMAGE, P_STAT_ID, STAT_STR, T_AREA_ENEMY,
    T_SELF,
};
use support::{number, Field, Standalone};

const CHARACTER: u64 = 1;
const CHARACTER_FACTION: u32 = 13_801;
const HOSTILE_FACTION: u32 = 13_802;
const HEALTH: u32 = 100_000;
// Fire Shield 11966 shape: a permanent self-cast that hurts enemies around the creature.
const FIRE_SHIELD: u32 = 5_198_001;
const FIRE_DAMAGE: u32 = 5_198_002;
const PERIOD_MICROS: i64 = 3_000_000;
// Phasing Stealth 6718 shape: the pulse leaves an Aura on the creature itself.
const PHASING: u32 = 5_198_003;
const PHASED: u32 = 5_198_004;
const TIMED_SHIELD: u32 = 5_198_005;
const TIMED_MS: u32 = 10_000;
// Shadow Channeling 12380 shape: a self-channel whose ticks do nothing.
const CHANNELING: u32 = 5_198_006;
const PARTY_AURA: u32 = 5_198_007;
const PERMANENT_MS: u32 = u32::MAX;
const CREATURE: u64 = guid::compose(guid::UNIT, 13_803);
const PACKMATE: u64 = guid::compose(guid::UNIT, 13_804);
const GUARDIAN: u64 = guid::compose(guid::UNIT, 13_808);
const FAR_CREATURE: u64 = guid::compose(guid::UNIT, 13_809);
const FAR_PACKMATE: u64 = guid::compose(guid::UNIT, 13_810);
// Far past the cells a Character keeps awake.
const ASLEEP_YD: f32 = 1_000.0;
// Of the 50 ms virtual clock.
const SECOND: u32 = 20;
// One creature tick and one area Aura pass, on the next steps of the clock.
const TICK_AND_PASS: u32 = 5;
const SLICED_TICK_MS: &str = "125";

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creatures_pulse_waits_while_it_sleeps_and_keeps_its_beat() {
    let shard = stage("sleeping-pulse-beat");
    creature(&shard, CREATURE, 0, 3.0);
    cast(&shard, CREATURE, FIRE_SHIELD);
    let beat = next_tick(&shard, CREATURE, FIRE_SHIELD);
    advance(&shard, 4 * SECOND);
    assert!(
        health(&shard) < HEALTH,
        "an awake creature burns the player"
    );

    teleport(&shard, ASLEEP_YD);
    advance(&shard, 10 * SECOND);
    let held = next_tick(&shard, CREATURE, FIRE_SHIELD);
    assert!(held < 0, "a sleeping creature holds its pulse");
    advance(&shard, 10 * SECOND);
    assert_eq!(next_tick(&shard, CREATURE, FIRE_SHIELD), held);
    assert!(shard
        .query_rows("SELECT * FROM game_periodic_tick_schedule")
        .is_empty());

    heal(&shard);
    teleport(&shard, -ASLEEP_YD);
    advance(&shard, SECOND);
    let next = next_tick(&shard, CREATURE, FIRE_SHIELD);
    let now = now(&shard);
    assert!(next > now && next <= now + PERIOD_MICROS, "{next} at {now}");
    assert_eq!((next - beat) % PERIOD_MICROS, 0, "the pulse keeps its beat");
    advance(&shard, 4 * SECOND);
    assert!(health(&shard) < HEALTH, "the pulse goes on");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_a_wild_creatures_harmful_or_empty_ticks_wait() {
    let shard = stage("sleeping-pulse-kinds");
    creature(&shard, CREATURE, 0, 3.0);
    creature(&shard, PACKMATE, 0, 6.0);
    creature(&shard, GUARDIAN, CHARACTER, 9.0);
    cast(&shard, CREATURE, FIRE_SHIELD);
    cast(&shard, CREATURE, PHASING);
    cast(&shard, PACKMATE, CHANNELING);
    cast(&shard, GUARDIAN, FIRE_SHIELD);
    cast(&shard, CHARACTER, FIRE_SHIELD);
    teleport(&shard, ASLEEP_YD);
    advance(&shard, 5 * SECOND);
    let ticks = |unit, spell| next_tick(&shard, unit, spell) > 0;
    assert!(!ticks(CREATURE, FIRE_SHIELD));
    assert!(!ticks(PACKMATE, CHANNELING));
    assert!(ticks(CREATURE, PHASING), "a player could find it unphased");
    assert!(ticks(GUARDIAN, FIRE_SHIELD));
    assert!(ticks(CHARACTER, FIRE_SHIELD));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_held_pulse_resumes_where_a_character_or_its_camera_is() {
    let shard = stage("sleeping-pulse-wake");
    creature(&shard, CREATURE, 0, 3.0);
    cast(&shard, CREATURE, FIRE_SHIELD);
    teleport(&shard, ASLEEP_YD);
    let sleep = || {
        advance(&shard, 2 * SECOND);
        assert!(next_tick(&shard, CREATURE, FIRE_SHIELD) < 0);
    };
    let woke = |by: &str| {
        advance(&shard, SECOND);
        assert!(next_tick(&shard, CREATURE, FIRE_SHIELD) > 0, "{by}");
    };
    sleep();
    shard.insert_row(
        "game_creature_ai_state",
        &[
            ("creature_guid", &CREATURE),
            ("active_object", &true),
            ("wakes_cells", &false),
        ],
    );
    // An active object runs on, but nobody sees its pulse.
    sleep();

    let (map_id, x, y, _) = position(&shard, CREATURE);
    shard.assert_sql(&format!(
        "DELETE FROM game_aoi_viewer WHERE guid = {CHARACTER}"
    ));
    shard.insert_row(
        "game_aoi_viewer",
        &[
            ("guid", &CHARACTER),
            ("map_id", &map_id),
            ("cell", &cell_id_at(x, y)),
            ("remote", &true),
        ],
    );
    woke("a remote camera looks at the creature");
    shard.assert_sql(&format!(
        "DELETE FROM game_aoi_viewer WHERE guid = {CHARACTER}"
    ));
    sleep();

    let (_, x, y, _) = position(&shard, CHARACTER);
    let moved = |instance: u64| {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET x = {x}, y = {y}, cell = {}, instance_id = {instance} \
             WHERE guid = {CREATURE}",
            cell_id_at(x, y)
        ));
    };
    moved(77);
    sleep();
    moved(0);
    woke("the creature moved to a Character");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_held_pulse_ends_with_its_aura_and_its_unit() {
    let shard = stage("sleeping-pulse-end");
    let holders = [13_803, 13_805, 13_806, 13_807].map(|low| guid::compose(guid::UNIT, low));
    let [timed, killed, deleted, unlisted] = holders;
    for (unit, offset) in holders.into_iter().zip([3.0, 6.0, 9.0, 12.0]) {
        creature(&shard, unit, 0, offset);
        cast(
            &shard,
            unit,
            if unit == timed {
                TIMED_SHIELD
            } else {
                FIRE_SHIELD
            },
        );
    }
    teleport(&shard, ASLEEP_YD);
    advance(&shard, 4 * SECOND);
    assert!(next_tick(&shard, timed, TIMED_SHIELD) < 0);
    advance(&shard, 7 * SECOND);
    assert_eq!(held_auras(&shard, timed), 0, "it ends on time while asleep");

    shard.assert_call(
        "debug_kill_creature",
        &[&CHARACTER.to_string(), &killed.to_string()],
    );
    assert_eq!(held_auras(&shard, killed), 0);
    shard.assert_sql(&format!(
        "DELETE FROM game_world_entity WHERE guid = {deleted}"
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_aura WHERE target_guid = {unlisted}"
    ));
    cast(&shard, unlisted, FIRE_SHIELD);
    advance(&shard, 2 * SECOND);
    assert!(next_tick(&shard, unlisted, FIRE_SHIELD) < 0);
    teleport(&shard, -ASLEEP_YD);
    advance(&shard, SECOND);
    assert!(
        next_tick(&shard, unlisted, FIRE_SHIELD) > 0,
        "an Aura whose unit SQL deleted stops nothing"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_held_pulse_outlives_a_publish_and_a_restart_forgets_it() {
    let mut shard = stage("sleeping-pulse-publish");
    creature(&shard, CREATURE, 0, 3.0);
    cast(&shard, CREATURE, FIRE_SHIELD);
    teleport(&shard, ASLEEP_YD);
    advance(&shard, 2 * SECOND);
    let held = next_tick(&shard, CREATURE, FIRE_SHIELD);
    assert!(held < 0);

    shard.publish_module();
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(next_tick(&shard, CREATURE, FIRE_SHIELD), held);
    teleport(&shard, -ASLEEP_YD);
    advance(&shard, SECOND);
    let next = next_tick(&shard, CREATURE, FIRE_SHIELD);
    assert!(next > 0);
    assert_eq!((next + held) % PERIOD_MICROS, 0);

    teleport(&shard, ASLEEP_YD);
    advance(&shard, 2 * SECOND);
    shard.start_shard_again();
    assert_eq!(held_auras(&shard, CREATURE), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_area_aura_pass_stops_until_a_caster_or_a_holder_wakes() {
    let shard = stage("sleeping-area-pass");
    shard.assert_call("debug_rearm_creature_tick", &[SLICED_TICK_MS]);
    creature(&shard, CREATURE, 0, 3.0);
    creature(&shard, PACKMATE, 0, 6.0);
    cast(&shard, CREATURE, PARTY_AURA);
    advance(&shard, SECOND);
    assert_eq!(held_auras(&shard, PACKMATE), 1);
    let passes = || area_passes(&shard);
    assert_eq!(passes(), 1);

    teleport(&shard, ASLEEP_YD);
    advance(&shard, 2 * SECOND);
    assert_eq!(passes(), 0, "nobody is there to see the Aura");
    assert_eq!(held_auras(&shard, PACKMATE), 1, "the copy stays");

    let (_, x, y, _) = position(&shard, CHARACTER);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {x}, y = {y}, cell = {} WHERE guid = {PACKMATE}",
        cell_id_at(x, y)
    ));
    advance(&shard, 2 * SECOND);
    assert_eq!(
        held_auras(&shard, PACKMATE),
        0,
        "a holder in an awake cell loses the copy of a caster out of range"
    );
    assert_eq!(passes(), 0);

    teleport(&shard, -ASLEEP_YD);
    advance(&shard, SECOND);
    assert_eq!(passes(), 1, "the caster is awake again");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_caster_that_wakes_spreads_its_aura_with_the_next_creature_tick() {
    let shard = stage_creature_ticks("sleeping-area-wake");
    teleport(&shard, ASLEEP_YD);
    advance(&shard, TICK_AND_PASS);
    assert_eq!(held_auras(&shard, FAR_PACKMATE), 1);
    teleport(&shard, -ASLEEP_YD);
    advance(&shard, TICK_AND_PASS);
    assert_eq!(area_passes(&shard), 1, "the near caster runs again");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_tick_at_another_pace_leaves_no_old_awake_cells() {
    let shard = stage_creature_ticks("sleeping-area-pace");
    shard.assert_call("debug_rearm_creature_tick", &["500"]);
    teleport(&shard, ASLEEP_YD);
    advance(&shard, SECOND);
    assert_eq!(held_auras(&shard, FAR_PACKMATE), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_a_remote_camera_keeps_a_caster_awake_between_creature_ticks() {
    let shard = stage_creature_ticks("sleeping-area-camera");
    teleport(&shard, -ASLEEP_YD);
    let (map_id, x, y, _) = position(&shard, FAR_CREATURE);
    // The row of a Character that looks from its own body can lag behind it.
    for (remote, running) in [(false, 0), (true, 1)] {
        shard.assert_sql(&format!(
            "DELETE FROM game_aoi_viewer WHERE guid = {CHARACTER}"
        ));
        shard.insert_row(
            "game_aoi_viewer",
            &[
                ("guid", &CHARACTER),
                ("map_id", &map_id),
                ("cell", &cell_id_at(x, y)),
                ("remote", &remote),
            ],
        );
        advance_past_sql(&shard);
        assert_eq!(area_passes(&shard), running);
        assert_eq!(held_auras(&shard, FAR_PACKMATE), running);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_caster_in_the_same_cell_of_another_instance_or_map_sleeps() {
    let shard = stage_creature_ticks("sleeping-area-elsewhere");
    let (_, x, y, _) = position(&shard, CHARACTER);
    let cell = cell_id_at(x, y);
    for place in ["instance_id = 77", "instance_id = 0, map_id = 1"] {
        for unit in [FAR_CREATURE, FAR_PACKMATE] {
            shard.assert_sql(&format!(
                "UPDATE game_world_entity SET x = {x}, y = {y}, cell = {cell}, {place} \
                 WHERE guid = {unit}"
            ));
        }
        advance_past_sql(&shard);
        assert_eq!(held_auras(&shard, FAR_PACKMATE), 0, "{place}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_stopped_area_aura_pass_runs_soon_after_a_character_arrives() {
    let shard = stage("sleeping-area-arrival");
    creature(&shard, FAR_CREATURE, 0, ASLEEP_YD);
    creature(&shard, FAR_PACKMATE, 0, ASLEEP_YD + 3.0);
    shard.assert_call("debug_rearm_creature_tick", &[SLICED_TICK_MS]);
    advance_past_sql(&shard);
    let shed = |unit: u64| {
        let args = [unit.to_string(), PARTY_AURA.to_string()];
        shard.assert_call("debug_shed_spell_auras", &[&args[0], &args[1]]);
    };
    for phase in 0..SECOND {
        for cast_on_arrival in [true, false] {
            advance(&shard, SECOND + phase);
            assert_eq!(area_passes(&shard), 0);
            teleport(&shard, ASLEEP_YD);
            if cast_on_arrival {
                cast(&shard, FAR_CREATURE, PARTY_AURA);
            }
            advance(&shard, TICK_AND_PASS);
            assert_eq!(
                held_auras(&shard, FAR_PACKMATE),
                1,
                "phase {phase}, new source: {cast_on_arrival}"
            );
            teleport(&shard, -ASLEEP_YD);
            shed(FAR_PACKMATE);
        }
        shed(FAR_CREATURE);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_instance_with_its_own_creature_tick_keeps_its_area_aura_pass() {
    const INSTANCE: u64 = 77;
    let shard = stage_creature_ticks("sleeping-area-instance");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET instance_id = {INSTANCE}"
    ));
    shard.assert_call(
        "debug_arm_instance_tick",
        &[&INSTANCE.to_string(), SLICED_TICK_MS],
    );
    advance_past_sql(&shard);
    assert_eq!(area_passes(&shard), 1);
}

/// Two casters with the Character at the near one, after creature ticks that no SQL interrupted.
fn stage_creature_ticks(name: &str) -> Standalone {
    let shard = stage(name);
    creature(&shard, CREATURE, 0, 3.0);
    creature(&shard, FAR_CREATURE, 0, ASLEEP_YD);
    creature(&shard, FAR_PACKMATE, 0, ASLEEP_YD + 3.0);
    shard.assert_call("debug_rearm_creature_tick", &[SLICED_TICK_MS]);
    advance(&shard, SECOND);
    cast(&shard, CREATURE, PARTY_AURA);
    cast(&shard, FAR_CREATURE, PARTY_AURA);
    advance(&shard, SECOND);
    assert_eq!(area_passes(&shard), 1);
    assert_eq!(held_auras(&shard, FAR_PACKMATE), 0, "its caster sleeps");
    shard
}

/// After SQL the Module holds nothing until the creature ticks of a second call.
fn advance_past_sql(shard: &Standalone) {
    advance(shard, SECOND);
    advance(shard, SECOND);
}

fn area_passes(shard: &Standalone) -> usize {
    shard
        .query_rows("SELECT * FROM game_ground_area_schedule")
        .len()
}

fn stage(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
    for (id, own, enemy) in [(CHARACTER_FACTION, 1, 2), (HOSTILE_FACTION, 2, 1)] {
        shard.insert_row(
            "game_faction_template",
            &[
                ("id", &id),
                ("faction", &id),
                ("faction_group", &own),
                ("friend_group", &own),
                ("enemy_group", &enemy),
            ],
        );
    }
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 60, max_health = {HEALTH}, \
         faction_template = {CHARACTER_FACTION} WHERE guid = {CHARACTER}"
    ));
    heal(&shard);
    let pulse = |id, duration_ms, child: u32| {
        spell(
            &shard,
            id,
            duration_ms,
            0,
            &[
                ("kind", &A_PERIODIC_SELF_TRIGGER),
                ("target", &T_SELF),
                ("period_ms", &3_000),
                ("trigger_spell", &child),
            ],
        );
    };
    pulse(FIRE_SHIELD, PERMANENT_MS, FIRE_DAMAGE);
    pulse(TIMED_SHIELD, TIMED_MS, FIRE_DAMAGE);
    pulse(PHASING, PERMANENT_MS, PHASED);
    spell(
        &shard,
        FIRE_DAMAGE,
        0,
        CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES,
        &[
            ("kind", &E_DAMAGE),
            ("target", &T_AREA_ENEMY),
            ("radius_yd", &10.0f32),
            ("base_points", &5_000),
        ],
    );
    let flag: &[Field] = &[("kind", &A_FLAG), ("target", &T_SELF)];
    spell(&shard, PHASED, 1_000, 0, flag);
    spell(&shard, CHANNELING, PERMANENT_MS, CAST_FLAG_CHANNELED, flag);
    spell(
        &shard,
        PARTY_AURA,
        PERMANENT_MS,
        CAST_FLAG_AREA_AURA,
        &[
            ("kind", &A_MOD_STAT),
            ("target", &T_SELF),
            ("base_points", &5),
            ("radius_yd", &30.0f32),
            ("p_0", &i32::from(STAT_STR)),
            ("p_0_kind", &P_STAT_ID),
        ],
    );
    shard
}

fn spell(shard: &Standalone, id: u32, duration_ms: u32, cast_flags: u32, effect: &[Field]) {
    let name = format!("Sleeping aura fixture {id}");
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &id),
            ("name", &name.as_str()),
            ("duration_ms", &duration_ms),
            ("spell_level", &1),
            ("cast_flags", &cast_flags),
        ],
    );
    let effect_id = packed_spell_effect_id(id, 0);
    let mut fields: Vec<Field> = vec![("id", &effect_id), ("spell_id", &id)];
    fields.extend_from_slice(effect);
    shard.insert_row("game_spell_effect", &fields);
}

/// A creature of `owner` `offset` yards along +x from the Character.
fn creature(shard: &Standalone, creature_guid: u64, owner: u64, offset: f32) {
    let (map_id, x, y, z) = position(shard, CHARACTER);
    let no_identity = format!("0x{}", "00".repeat(32));
    shard.insert_row(
        "game_world_entity",
        &[
            ("guid", &creature_guid),
            ("owner_identity", &no_identity),
            ("map_id", &map_id),
            ("x", &(x + offset)),
            ("y", &y),
            ("z", &z),
            ("cell", &cell_id_at(x + offset, y)),
            ("type_mask", &type_mask::CREATURE),
            ("entry", &TEST_WOLF_ENTRY),
            ("scale_x", &1.0f32),
            ("level", &60),
            ("health", &HEALTH),
            ("max_health", &HEALTH),
            ("faction_template", &HOSTILE_FACTION),
            ("owner_guid", &owner),
        ],
    );
}

fn cast(shard: &Standalone, caster: u64, spell_id: u32) {
    let caster = caster.to_string();
    shard.assert_call(
        "debug_force_cast_at",
        &[&caster, &spell_id.to_string(), &caster],
    );
}

fn advance(shard: &Standalone, ticks: u32) {
    shard.assert_call("debug_advance_roll_batch", &[&ticks.to_string()]);
}

fn teleport(shard: &Standalone, yards: f32) {
    let (map_id, x, y, z) = position(shard, CHARACTER);
    shard.assert_call(
        "debug_teleport",
        &[
            &CHARACTER.to_string(),
            &map_id.to_string(),
            &(x + yards).to_string(),
            &y.to_string(),
            &z.to_string(),
            "0",
        ],
    );
}

fn heal(shard: &Standalone) {
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = {HEALTH} WHERE guid = {CHARACTER}"
    ));
}

fn health(shard: &Standalone) -> u32 {
    let query = format!("SELECT health FROM game_world_entity WHERE guid = {CHARACTER}");
    number(&shard.query_rows(&query)[0], "health")
}

fn now(shard: &Standalone) -> i64 {
    let query = "SELECT now_micros FROM game_conformance_clock WHERE id = 0";
    number(&shard.query_rows(query)[0], "now_micros")
}

fn next_tick(shard: &Standalone, unit: u64, spell_id: u32) -> i64 {
    let rows = shard.query_rows(&format!(
        "SELECT next_tick_micros FROM game_aura WHERE target_guid = {unit} \
         AND caster_guid = {unit} AND spell_id = {spell_id}"
    ));
    number(&rows[0], "next_tick_micros")
}

fn held_auras(shard: &Standalone, unit: u64) -> usize {
    shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = {unit}"
        ))
        .len()
}

fn position(shard: &Standalone, unit: u64) -> (u32, f32, f32, f32) {
    let row = shard
        .query_rows(&format!(
            "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {unit}"
        ))
        .remove(0);
    (
        number(&row, "map_id"),
        number(&row, "x"),
        number(&row, "y"),
        number(&row, "z"),
    )
}
