mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{
    A_ABSORB, A_INERT, A_PERIODIC_DAMAGE, A_PERIODIC_ENERGIZE, A_PERIODIC_HEAL,
    A_PERIODIC_SELF_TRIGGER, A_PERIODIC_TRIGGER, A_PROC_TRIGGER, CAST_FLAG_ALWAYS_HIT,
    CAST_FLAG_CHANNELED, CAST_FLAG_IGNORE_RESISTANCES, E_DAMAGE, E_HEAL, PERIODIC_PERCENT_OF_MAX,
    P_POWER_TYPE, P_SCHOOL_MASK, T_AREA_NOT_HOSTILE, T_SELF, T_TARGET_ENEMY,
};
use lyracore_shared::spell_custom::CHAN_NO_DIST_LIMIT;
use support::{
    event_rows, fence_subscription, number, subscribe_with_fence, Field, Standalone,
    TableSubscription,
};

const CHARACTER: u64 = 1;
const HEALTH: u32 = 100_000;
const DOT: u32 = 5_153_501;
const HOT: u32 = 5_153_502;
const TRIGGER: u32 = 5_153_503;
const TRIGGERED_STACK: u32 = 5_153_504;
const DRAIN: u32 = 5_153_505;
const TAKEN_PERIODIC_PROC: u32 = 5_153_506;
const TAKEN_PERIODIC_STACK: u32 = 5_153_507;
const DEALT_PERIODIC_PROC: u32 = 5_153_508;
const DEALT_PERIODIC_STACK: u32 = 5_153_509;
const TAKEN_DAMAGE_PROC: u32 = 5_153_510;
const TAKEN_DAMAGE_STACK: u32 = 5_153_511;
const RANGED_DRAIN: u32 = 5_153_512;
const LONG_DOT: u32 = 5_153_513;
const CHANNEL_TRIGGER: u32 = 5_153_514;
const PROC_STRIKE_PROC: u32 = 5_153_515;
const PROC_STRIKE: u32 = 5_153_516;
const FOOD: u32 = 5_153_517;
const HOSTILE_STRIKE: u32 = 5_153_518;
const SECOND_LONG_DOT: u32 = 5_153_519;
const STRIKE_DAMAGE: i32 = 25;
// AURA_INTERRUPT_DAMAGE_CANCELS, kept in `aura_interrupt` bit 0.
const BREAKS_ON_DAMAGE: u16 = 0x1;
// AURA_INTERRUPT_HOSTILE_ACTION_RECEIVED_CANCELS, kept in `aura_interrupt` bit 9.
const BREAKS_ON_HOSTILE_ACTION: u16 = 0x200;
// Two ticks 1.25 s apart: the second falls due at the Aura's end, half a second before a pass.
const DURATION_MS: u32 = 2_500;
const PERIOD_MS: u32 = 1_250;
const TICK: i32 = 10;
// 50 ms scheduler ticks from the cast: 2.3 s holds the first tick, 5.3 s every later pass.
const PAST_FIRST_TICK: &str = "46";
const PAST_EXPIRY: &str = "60";
// The 50th map update delivers the final tick and expires the channel.
const BEFORE_END: &str = "49";
const PAST_NEXT_PASS: &str = "10";
// A 15 s damage over time Aura that ticks every 3 s.
const LONG_DURATION_MS: u32 = 15_000;
const LONG_PERIOD_MS: u32 = 3_000;
// Half a second, so a cast after it ticks between Aura passes.
const OFF_PASS: &str = "10";
// One step short of a long period, the long Aura's whole duration, and 14 s.
const BEFORE_LONG_TICK: &str = "59";
const LONG_DURATION: &str = "300";
const BEFORE_LONG_END: &str = "280";
// From a cast on a pass: 1.25 s, when the first short tick falls due between two 100 ms map
// updates, then from the next map update at 1.3 s to the end at 2.5 s.
const FIRST_TICK_DUE: &str = "25";
const TO_SHORT_END: &str = "24";
const RANGE_YD: u32 = 30;
// vmangos PROC_FLAG_DEAL_HARMFUL_PERIODIC, PROC_FLAG_TAKE_HARMFUL_PERIODIC and
// PROC_FLAG_TAKEN_ANY_DAMAGE.
const DEAL_HARMFUL_PERIODIC: u32 = 0x4_0000;
const TAKE_HARMFUL_PERIODIC: u32 = 0x8_0000;
const TAKEN_ANY_DAMAGE: u32 = 0x10_0000;
/// `debug_fill_aura_slots` gives buff slot 0 spell id 9_000_000.
const SHIELD: u32 = 9_000_000;
// Absorbs the whole first tick and part of the second.
const SHIELD_POOL: i32 = 15;
const ALL_SCHOOLS: i32 = 127;
/// `SpellCastEventKind::Interrupt`.
const INTERRUPT: u8 = 3;
/// `SpellCastEventKind::PeriodicLog`.
const PERIODIC_LOG: u8 = 6;
/// `SpellCastEventKind::PercentPeriodicLog`, the log of an aura 20 or 21 tick.
const PERCENT_PERIODIC_LOG: u8 = 9;
/// `SpellCastEventKind::LeechLog`, the damage log of a leech tick.
const LEECH_LOG: u8 = 7;
const CHARACTER_FACTION: u32 = 9_301;
const WOLF_FACTION: u32 = 9_302;

fn set_mana(shard: &Standalone, guid: u64, mana: u32) {
    let bytes: u32 = number(
        &shard.query_rows(&format!(
            "SELECT unit_bytes_0 FROM game_world_entity WHERE guid = {guid}"
        ))[0],
        "unit_bytes_0",
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_0 = {}, power = {mana}, max_power = 100 WHERE guid = {guid}",
        bytes & 0x00ff_ffff
    ));
}

fn mana(shard: &Standalone, guid: u64) -> u32 {
    number(
        &shard.query_rows(&format!(
            "SELECT power FROM game_world_entity WHERE guid = {guid}"
        ))[0],
        "power",
    )
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn mark_of_kazzak_explodes_from_the_drained_unit_and_ends_early() {
    let (shard, wolf) = stage("periodic-mark-kazzak");
    let ally = spawn_wolf(&shard);
    assert_ne!(ally, wolf);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, health = {HEALTH}, \
         max_health = {HEALTH}, faction_template = {CHARACTER_FACTION} WHERE guid = {ally}"
    ));
    set_mana(&shard, CHARACTER, 7);
    set_mana(&shard, wolf, 30);
    periodic_spell(
        &shard,
        21056,
        0,
        A_PERIODIC_ENERGIZE,
        T_TARGET_ENEMY,
        &[("p_0_kind", &P_POWER_TYPE), ("p_1", &-1)],
    );
    spell(
        &shard,
        21058,
        &[
            (
                "cast_flags",
                &(CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES),
            ),
            ("is_negative", &true),
        ],
    );
    effect(
        &shard,
        21058,
        &[
            ("kind", &E_DAMAGE),
            ("target", &T_AREA_NOT_HOSTILE),
            ("radius_yd", &10.0f32),
            ("base_points", &4000),
        ],
    );
    cast(&shard, wolf, 21056, CHARACTER);
    assert_eq!(auras(&shard, CHARACTER, 21056), 1);
    shard.assert_call("debug_advance_roll_batch", &["26"]);
    assert_eq!(mana(&shard, CHARACTER), 0);
    assert_eq!(mana(&shard, wolf), 30);
    assert_eq!(auras(&shard, CHARACTER, 21056), 0);
    assert!(health(&shard, CHARACTER) < HEALTH);
    assert!(health(&shard, ally) < HEALTH);
    assert_eq!(health(&shard, wolf), HEALTH);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn improved_drain_mana_damages_for_the_drain_even_when_the_gain_is_capped() {
    let (shard, wolf) = stage("periodic-improved-drain");
    set_mana(&shard, wolf, 7);
    set_mana(&shard, CHARACTER, 99);
    stacking_spell(&shard, 18393);
    cast(&shard, CHARACTER, 18393, CHARACTER);
    periodic_spell(
        &shard,
        DRAIN,
        CAST_FLAG_CHANNELED,
        A_PERIODIC_ENERGIZE,
        T_TARGET_ENEMY,
        &[("p_0_kind", &P_POWER_TYPE), ("p_1", &-101)],
    );
    cast(&shard, CHARACTER, DRAIN, wolf);
    shard.assert_call("debug_advance_roll_batch", &["26"]);
    assert_eq!(mana(&shard, wolf), 0);
    assert_eq!(mana(&shard, CHARACTER), 100);
    assert_eq!(health(&shard, wolf), HEALTH - 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_damage_over_time_aura_deals_the_tick_due_at_its_end_between_aura_passes() {
    let (shard, wolf) = stage("periodic-last-tick-damage");
    dot(&shard);
    let logs = spell_events(&shard, DOT, PERIODIC_LOG);

    cast(&shard, CHARACTER, DOT, wolf);

    assert_ticks(&shard, &logs, DOT, wolf);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_heal_over_time_aura_heals_the_tick_due_at_its_end_between_aura_passes() {
    let (shard, _) = stage("periodic-last-tick-heal");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = {} WHERE guid = {CHARACTER}",
        HEALTH / 2
    ));
    periodic_spell(&shard, HOT, 0, A_PERIODIC_HEAL, T_SELF, &[]);
    let logs = spell_events(&shard, HOT, PERIODIC_LOG);

    cast(&shard, CHARACTER, HOT, CHARACTER);

    assert_ticks(&shard, &logs, HOT, CHARACTER);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_periodic_heal_logs_the_full_first_tick_then_skips_the_full_target() {
    let (shard, _) = stage("periodic-overheal");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = {} WHERE guid = {CHARACTER}",
        HEALTH - 1
    ));
    periodic_spell(&shard, HOT, 0, A_PERIODIC_HEAL, T_SELF, &[]);
    let logs = spell_events(&shard, HOT, PERIODIC_LOG);
    cast(&shard, CHARACTER, HOT, CHARACTER);
    shard.assert_call("debug_advance_roll_batch", &[PAST_FIRST_TICK]);
    assert_eq!(health(&shard, CHARACTER), HEALTH);
    assert_eq!(event_count(&shard, &logs), 1);
    assert_eq!(
        number::<u32>(
            &event_rows(&logs, "game_spell_cast_event_live")[0],
            "healed"
        ),
        TICK as u32
    );
    shard.assert_call("debug_advance_roll_batch", &[PAST_EXPIRY]);
    assert_eq!(event_count(&shard, &logs), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_food_aura_heals_a_percent_of_maximum_health_each_tick() {
    let (shard, _) = stage("periodic-percent-heal");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = {} WHERE guid = {CHARACTER}",
        HEALTH / 2
    ));
    let percent: &[Field] = &[("p_1", &PERIODIC_PERCENT_OF_MAX)];
    periodic_spell(&shard, FOOD, 0, A_PERIODIC_HEAL, T_SELF, percent);
    let logs = spell_events(&shard, FOOD, PERCENT_PERIODIC_LOG);

    cast(&shard, CHARACTER, FOOD, CHARACTER);

    assert_ticks(&shard, &logs, FOOD, CHARACTER);
    // vmangos `Aura::PeriodicTick`: SPELL_AURA_OBS_MOD_HEALTH heals GetMaxHealth() * amount / 100.
    for tick in event_rows(&logs, "game_spell_cast_event_live") {
        assert_eq!(number::<u32>(&tick, "healed"), HEALTH * TICK as u32 / 100);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_periodic_trigger_that_is_not_a_channel_casts_the_tick_due_at_its_end_between_aura_passes() {
    let (shard, _) = stage("periodic-last-tick-trigger");
    periodic_spell(
        &shard,
        TRIGGER,
        0,
        A_PERIODIC_TRIGGER,
        T_SELF,
        &[("trigger_spell", &TRIGGERED_STACK)],
    );
    stacking_spell(&shard, TRIGGERED_STACK);

    cast(&shard, CHARACTER, TRIGGER, CHARACTER);

    shard.assert_call("debug_advance_roll_batch", &[PAST_FIRST_TICK]);
    assert_eq!(stacks(&shard, CHARACTER, TRIGGERED_STACK), 1);
    shard.assert_call("debug_advance_roll_batch", &[PAST_EXPIRY]);
    assert_eq!(auras(&shard, CHARACTER, TRIGGER), 0, "the Aura has ended");
    assert_eq!(
        stacks(&shard, CHARACTER, TRIGGERED_STACK),
        2,
        "vmangos Aura::Update casts the trigger due at the Aura's last instant"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_non_channel_child_is_cast_by_the_wearer() {
    let (shard, wolf) = stage("periodic-wearer");
    periodic_spell(
        &shard,
        TRIGGER,
        0,
        A_PERIODIC_TRIGGER,
        T_TARGET_ENEMY,
        &[("trigger_spell", &TRIGGERED_STACK)],
    );
    stacking_spell(&shard, TRIGGERED_STACK);
    cast(&shard, CHARACTER, TRIGGER, wolf);
    shard.assert_call("debug_advance_roll_batch", &[PAST_FIRST_TICK]);
    assert_eq!(stacks(&shard, wolf, TRIGGERED_STACK), 1);
    assert_eq!(stacks(&shard, CHARACTER, TRIGGERED_STACK), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_turret_pays_for_its_last_affordable_shot_then_shuts_down() {
    let (shard, _) = stage("periodic-turret");
    shard.assert_sql("UPDATE game_world_entity SET unit_bytes_0 = 2049, power = 19, max_power = 100 WHERE guid = 1");
    timed_periodic_spell(
        &shard,
        25026,
        0,
        A_PERIODIC_SELF_TRIGGER,
        T_SELF,
        (3000, 300),
        &[("trigger_spell", &TRIGGERED_STACK)],
    );
    stacking_spell(&shard, TRIGGERED_STACK);
    cast(&shard, CHARACTER, 25026, CHARACTER);
    shard.assert_call("debug_advance_roll_batch", &["7"]);
    assert_eq!(stacks(&shard, CHARACTER, TRIGGERED_STACK), 1);
    assert_eq!(auras(&shard, CHARACTER, 25026), 1);
    shard.assert_call("debug_advance_roll_batch", &["6"]);
    assert_eq!(stacks(&shard, CHARACTER, TRIGGERED_STACK), 1);
    assert_eq!(auras(&shard, CHARACTER, 25026), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn restoration_replenishes_a_tenth_of_each_maximum() {
    let (shard, _) = stage("periodic-restoration");
    shard.assert_sql("UPDATE game_world_entity SET unit_bytes_0 = 2049, health = 50000, power = 19, max_power = 109 WHERE guid = 1");
    timed_periodic_spell(
        &shard,
        23493,
        0,
        A_PERIODIC_SELF_TRIGGER,
        T_SELF,
        (3000, 300),
        &[],
    );
    cast(&shard, CHARACTER, 23493, CHARACTER);
    shard.assert_call("debug_advance_roll_batch", &["7"]);
    assert_eq!(health(&shard, CHARACTER), 60000);
    let row = shard
        .query_rows("SELECT power FROM game_world_entity WHERE guid = 1")
        .remove(0);
    assert_eq!(number::<u32>(&row, "power"), 29);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn frenzied_regeneration_spends_at_most_ten_rage_and_heals_for_the_remainder() {
    let (shard, _) = stage("periodic-frenzied-regeneration");
    let druid_rage = (1u32 << 24) | (11 << 8) | 4;
    shard.assert_sql(&format!("UPDATE game_world_entity SET unit_bytes_0 = {druid_rage}, health = 50000, power = 137, max_power = 1000 WHERE guid = 1"));
    timed_periodic_spell(
        &shard,
        22842,
        0,
        A_PERIODIC_SELF_TRIGGER,
        T_SELF,
        (3000, 300),
        &[],
    );
    spell(&shard, 22845, &[]);
    effect(&shard, 22845, &[("kind", &E_HEAL), ("target", &T_SELF)]);
    cast(&shard, CHARACTER, 22842, CHARACTER);
    shard.assert_call("debug_advance_roll_batch", &["7"]);
    assert_eq!(health(&shard, CHARACTER), 50100);
    shard.assert_call("debug_advance_roll_batch", &["6"]);
    assert_eq!(health(&shard, CHARACTER), 50137);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_drain_life_channel_drains_the_tick_due_at_its_end_between_aura_passes() {
    let (shard, wolf) = stage("periodic-last-tick-drain");
    drain(&shard);
    let logs = spell_events(&shard, DRAIN, LEECH_LOG);

    cast(&shard, CHARACTER, DRAIN, wolf);

    assert_ticks(&shard, &logs, DRAIN, wolf);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_channel_checks_range_on_the_next_map_update_before_its_first_tick() {
    let (shard, wolf) = stage("periodic-channel-range");
    let interrupts = cast_ranged_drain(&shard, wolf);
    move_out_of_range(&shard, wolf);
    shard.assert_call("debug_advance_roll_batch", &["1"]);
    assert_eq!(auras(&shard, wolf, RANGED_DRAIN), 1, "only 50 ms elapsed");
    shard.assert_call("debug_advance_roll_batch", &["1"]);
    assert_eq!(auras(&shard, wolf, RANGED_DRAIN), 0);
    assert_eq!(event_count(&shard, &interrupts), 1);
    assert_eq!(health(&shard, wolf), HEALTH);
}

fn cast_ranged_drain(shard: &Standalone, wolf: u64) -> TableSubscription {
    periodic_spell(
        shard,
        RANGED_DRAIN,
        CAST_FLAG_CHANNELED,
        A_PERIODIC_DAMAGE,
        T_TARGET_ENEMY,
        &[("p_1", &100)],
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell SET custom_flags = 0, range_yd = {RANGE_YD} \
         WHERE spell_id = {RANGED_DRAIN}"
    ));
    let interrupts = spell_events(shard, RANGED_DRAIN, INTERRUPT);

    cast(shard, CHARACTER, RANGED_DRAIN, wolf);
    interrupts
}

fn move_out_of_range(shard: &Standalone, wolf: u64) {
    let x: f32 = number(
        &shard
            .query_rows(&format!(
                "SELECT x FROM game_world_entity WHERE guid = {wolf}"
            ))
            .remove(0),
        "x",
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {} WHERE guid = {wolf}",
        x + 100.0
    ));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_channel_whose_target_leaves_range_after_its_end_is_not_cancelled() {
    let (shard, wolf) = stage("periodic-ended-channel-out-of-range");
    let interrupts = cast_ranged_drain(&shard, wolf);
    let ticks = spell_events(&shard, RANGED_DRAIN, LEECH_LOG);
    shard.assert_call("debug_advance_roll_batch", &[BEFORE_END]);
    assert_eq!(auras(&shard, wolf, RANGED_DRAIN), 1);
    assert_eq!(event_count(&shard, &ticks), 1);
    shard.assert_call("debug_advance_roll_batch", &["3"]);
    assert_eq!(
        event_count(&shard, &ticks),
        2,
        "the last tick lands at expiry"
    );
    assert_eq!(auras(&shard, wolf, RANGED_DRAIN), 0);
    move_out_of_range(&shard, wolf);
    shard.assert_call("debug_advance_roll_batch", &[PAST_NEXT_PASS]);

    assert_eq!(
        auras(&shard, wolf, RANGED_DRAIN),
        0,
        "the channel has ended"
    );
    assert_eq!(
        event_count(&shard, &interrupts),
        0,
        "vmangos finishes a channel at its end, so its range check cancels nothing"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_damage_over_time_aura_ticks_when_each_tick_falls_due() {
    let (shard, wolf) = stage("periodic-ticks-on-time");
    long_dot(&shard);
    let logs = spell_events(&shard, LONG_DOT, PERIODIC_LOG);
    shard.assert_call("debug_advance_roll_batch", &[OFF_PASS]);

    cast(&shard, CHARACTER, LONG_DOT, wolf);

    for tick in 1..=(LONG_DURATION_MS / LONG_PERIOD_MS) as usize {
        shard.assert_call("debug_advance_roll_batch", &[BEFORE_LONG_TICK]);
        assert_eq!(
            event_count(&shard, &logs),
            tick - 1,
            "tick {tick} is not due yet"
        );
        shard.assert_call("debug_advance_roll_batch", &["1"]);
        assert_eq!(
            event_count(&shard, &logs),
            tick,
            "vmangos Aura::Update deals tick {tick} on the update it falls due"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_tick_of_one_aura_does_not_delay_the_tick_of_another() {
    let (shard, wolf) = stage("periodic-two-auras-on-time");
    long_dot(&shard);
    long_dot_of(&shard, SECOND_LONG_DOT);
    let logs = spell_events(&shard, SECOND_LONG_DOT, PERIODIC_LOG);
    shard.assert_call("debug_advance_roll_batch", &[OFF_PASS]);
    cast(&shard, CHARACTER, LONG_DOT, wolf);
    // 0.3 s later: the second Aura ticks after the first, and before the next Aura pass.
    shard.assert_call("debug_advance_roll_batch", &["6"]);
    cast(&shard, CHARACTER, SECOND_LONG_DOT, wolf);

    for tick in 1..=2 {
        shard.assert_call("debug_advance_roll_batch", &[BEFORE_LONG_TICK]);
        assert_eq!(
            event_count(&shard, &logs),
            tick - 1,
            "tick {tick} is not due yet"
        );
        shard.assert_call("debug_advance_roll_batch", &["1"]);
        assert_eq!(
            event_count(&shard, &logs),
            tick,
            "vmangos Aura::Update deals tick {tick} on the update it falls due"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_tick_due_at_an_auras_end_lands_before_a_dispel_right_after_the_end() {
    let (shard, wolf) = stage("periodic-last-tick-before-dispel");
    long_dot(&shard);
    let logs = spell_events(&shard, LONG_DOT, PERIODIC_LOG);
    shard.assert_call("debug_advance_roll_batch", &[OFF_PASS]);
    cast(&shard, CHARACTER, LONG_DOT, wolf);
    shard.assert_call("debug_advance_roll_batch", &[LONG_DURATION]);

    shard.assert_call(
        "debug_shed_spell_auras",
        &[&wolf.to_string(), &LONG_DOT.to_string()],
    );

    assert_eq!(auras(&shard, wolf, LONG_DOT), 0, "the Aura has gone");
    assert_eq!(
        event_count(&shard, &logs),
        (LONG_DURATION_MS / LONG_PERIOD_MS) as usize,
        "vmangos deals the tick due at the Aura's end on its map update, before a later dispel"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refresh_restarts_the_tick_timer() {
    let (shard, wolf) = stage("periodic-refresh-restarts-ticks");
    long_dot(&shard);
    let logs = spell_events(&shard, LONG_DOT, PERIODIC_LOG);
    shard.assert_call("debug_advance_roll_batch", &[OFF_PASS]);
    cast(&shard, CHARACTER, LONG_DOT, wolf);
    shard.assert_call("debug_advance_roll_batch", &[BEFORE_LONG_END]);
    assert_eq!(event_count(&shard, &logs), 4, "ticks at 3, 6, 9 and 12 s");

    cast(&shard, CHARACTER, LONG_DOT, wolf);

    shard.assert_call("debug_advance_roll_batch", &[BEFORE_LONG_TICK]);
    assert_eq!(
        event_count(&shard, &logs),
        4,
        "vmangos Aura::Refresh restarts the timer, so no tick lands at the old 15 s"
    );
    shard.assert_call("debug_advance_roll_batch", &["1"]);
    assert_eq!(
        event_count(&shard, &logs),
        5,
        "the refreshed Aura ticks one period after the refresh"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_drain_life_channel_drains_each_tick_when_it_falls_due() {
    let (shard, wolf) = stage("periodic-channel-on-time");
    drain(&shard);
    let logs = spell_events(&shard, DRAIN, LEECH_LOG);

    cast(&shard, CHARACTER, DRAIN, wolf);

    shard.assert_call("debug_advance_roll_batch", &[FIRST_TICK_DUE]);
    assert_eq!(
        event_count(&shard, &logs),
        0,
        "no map update falls at 1.25 s"
    );
    shard.assert_call("debug_advance_roll_batch", &["1"]);
    assert_eq!(
        event_count(&shard, &logs),
        1,
        "the first tick lands on the map update at 1.3 s, before the pass at 2 s"
    );
    shard.assert_call("debug_advance_roll_batch", &[TO_SHORT_END]);
    assert_eq!(
        event_count(&shard, &logs),
        2,
        "the last tick lands at the channel's end"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_arcane_missiles_channel_casts_each_trigger_when_it_falls_due() {
    let (shard, _) = stage("periodic-trigger-channel-on-time");
    periodic_spell(
        &shard,
        CHANNEL_TRIGGER,
        CAST_FLAG_CHANNELED,
        A_PERIODIC_TRIGGER,
        T_SELF,
        &[("trigger_spell", &TRIGGERED_STACK)],
    );
    stacking_spell(&shard, TRIGGERED_STACK);

    cast(&shard, CHARACTER, CHANNEL_TRIGGER, CHARACTER);

    shard.assert_call("debug_advance_roll_batch", &[FIRST_TICK_DUE]);
    assert_eq!(stacks(&shard, CHARACTER, TRIGGERED_STACK), 0);
    shard.assert_call("debug_advance_roll_batch", &["1"]);
    assert_eq!(stacks(&shard, CHARACTER, TRIGGERED_STACK), 1);
    shard.assert_call("debug_advance_roll_batch", &[TO_SHORT_END]);
    assert_eq!(stacks(&shard, CHARACTER, TRIGGERED_STACK), 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_projectile_spares_the_hostile_action_aura_it_applies_on_impact() {
    let (shard, wolf) = stage("hostile-action-own-aura");
    dot(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET speed_yps = 20.0, aura_interrupt = {BREAKS_ON_HOSTILE_ACTION} \
         WHERE spell_id = {DOT}"
    ));
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(DOT, 1)),
            ("spell_id", &DOT),
            ("effect_index", &1u8),
            ("kind", &E_DAMAGE),
            ("target", &T_TARGET_ENEMY),
            ("base_points", &STRIKE_DAMAGE),
        ],
    );
    let before = health(&shard, wolf);
    cast(&shard, CHARACTER, DOT, wolf);
    assert_eq!(auras(&shard, wolf, DOT), 0);
    shard.assert_call("debug_advance_roll_batch", &["10"]);
    assert!(health(&shard, wolf) < before);
    assert_eq!(auras(&shard, wolf, DOT), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_damaging_spell_hit_ends_the_auras_a_hostile_action_cancels_and_a_tick_does_not() {
    let (shard, wolf) = stage("hostile-action-cancels");
    dot(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET aura_interrupt = {BREAKS_ON_HOSTILE_ACTION} WHERE spell_id = {DOT}"
    ));
    spell(
        &shard,
        HOSTILE_STRIKE,
        &[
            (
                "cast_flags",
                &(CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES),
            ),
            ("is_negative", &true),
        ],
    );
    effect(
        &shard,
        HOSTILE_STRIKE,
        &[
            ("kind", &E_DAMAGE),
            ("target", &T_TARGET_ENEMY),
            ("base_points", &STRIKE_DAMAGE),
        ],
    );

    cast(&shard, CHARACTER, DOT, wolf);
    shard.assert_call("debug_advance_roll_batch", &[PAST_FIRST_TICK]);
    assert_eq!(
        auras(&shard, wolf, DOT),
        1,
        "a periodic tick is no spell hit"
    );

    cast(&shard, CHARACTER, HOSTILE_STRIKE, wolf);
    assert_eq!(
        auras(&shard, wolf, DOT),
        0,
        "vmangos Spell::DoSpellHitOnUnit ends it at a hostile hit that deals damage"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_dot_and_its_refresh_each_trigger_one_spell_hit_before_the_first_tick() {
    const HARMFUL_SPELL_HIT: u32 = 0x10000;
    let (shard, wolf) = stage("periodic-application-hit");
    dot(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET damage_class = 1 WHERE spell_id = {DOT}"
    ));
    proc_aura(
        &shard,
        CHARACTER,
        DEALT_PERIODIC_PROC,
        HARMFUL_SPELL_HIT,
        DEALT_PERIODIC_STACK,
    );
    let before = health(&shard, wolf);
    for expected in 1..=2 {
        shard.assert_call("debug_advance_virtual_clock", &["50000"]);
        cast(&shard, CHARACTER, DOT, wolf);
        assert_eq!(health(&shard, wolf), before);
        assert_eq!(stacks(&shard, CHARACTER, DEALT_PERIODIC_STACK), expected);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_periodic_damage_tick_raises_the_dealers_periodic_proc() {
    let (shard, wolf) = stage("periodic-proc-dealt");
    dot(&shard);
    proc_aura(
        &shard,
        CHARACTER,
        DEALT_PERIODIC_PROC,
        DEAL_HARMFUL_PERIODIC,
        DEALT_PERIODIC_STACK,
    );

    cast(&shard, CHARACTER, DOT, wolf);
    shard.assert_call("debug_advance_roll_batch", &[PAST_FIRST_TICK]);

    assert_eq!(stacks(&shard, CHARACTER, DEALT_PERIODIC_STACK), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_evade_tick_raises_the_dealers_always_proc_without_dealing_damage() {
    let (shard, wolf) = stage("periodic-evade");
    dot(&shard);
    const PROC_EX_TRIGGER_ALWAYS: u32 = 0x1_0000;
    shard.insert_row(
        "game_spell_proc_event",
        &[
            ("spell_id", &DEALT_PERIODIC_PROC),
            ("proc_ex", &PROC_EX_TRIGGER_ALWAYS),
        ],
    );
    proc_aura(
        &shard,
        CHARACTER,
        DEALT_PERIODIC_PROC,
        DEAL_HARMFUL_PERIODIC,
        DEALT_PERIODIC_STACK,
    );
    cast(&shard, CHARACTER, DOT, wolf);
    shard.assert_call("debug_stage_creature_return", &[&wolf.to_string()]);
    shard.assert_call("debug_advance_roll_batch", &[PAST_FIRST_TICK]);
    assert_eq!(health(&shard, wolf), HEALTH);
    assert_eq!(stacks(&shard, CHARACTER, DEALT_PERIODIC_STACK), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spell_a_dots_tick_procs_spares_the_dots_aura_that_damage_breaks() {
    let (shard, wolf) = stage("periodic-proc-spares-raising-spell");
    dot(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET aura_interrupt = {BREAKS_ON_DAMAGE} WHERE spell_id = {DOT}"
    ));
    spell(
        &shard,
        PROC_STRIKE_PROC,
        &[
            ("duration_ms", &60_000u32),
            ("proc_flags", &DEAL_HARMFUL_PERIODIC),
            ("proc_chance", &100u8),
        ],
    );
    effect(
        &shard,
        PROC_STRIKE_PROC,
        &[
            ("kind", &A_PROC_TRIGGER),
            ("target", &T_SELF),
            ("trigger_spell", &PROC_STRIKE),
        ],
    );
    spell(
        &shard,
        PROC_STRIKE,
        &[
            (
                "cast_flags",
                &(CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES),
            ),
            ("is_negative", &true),
        ],
    );
    effect(
        &shard,
        PROC_STRIKE,
        &[
            ("kind", &E_DAMAGE),
            ("target", &T_TARGET_ENEMY),
            ("base_points", &STRIKE_DAMAGE),
        ],
    );
    cast(&shard, CHARACTER, PROC_STRIKE_PROC, CHARACTER);
    assert_eq!(auras(&shard, CHARACTER, PROC_STRIKE_PROC), 1);

    cast(&shard, CHARACTER, DOT, wolf);
    shard.assert_call("debug_advance_roll_batch", &[PAST_FIRST_TICK]);

    assert!(
        health(&shard, wolf) < HEALTH - TICK as u32,
        "the Proc's strike lands beside the tick"
    );
    assert_eq!(
        auras(&shard, wolf, DOT),
        1,
        "vmangos DealDamage spares the Spell whose hit raised the Proc Trigger"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_periodic_damage_tick_raises_the_victims_procs_only_past_the_absorb() {
    let (shard, wolf) = stage("periodic-proc-taken");
    dot(&shard);
    shard.assert_call(
        "debug_fill_aura_slots",
        &[&wolf.to_string(), &wolf.to_string(), "false", "1"],
    );
    shard.assert_sql(&format!(
        "UPDATE game_aura SET eff_kind = {A_ABSORB}, eff_p0 = {ALL_SCHOOLS}, \
         eff_p0_kind = {P_SCHOOL_MASK}, amount_remaining = {SHIELD_POOL} WHERE spell_id = {SHIELD}"
    ));
    proc_aura(
        &shard,
        wolf,
        TAKEN_PERIODIC_PROC,
        TAKE_HARMFUL_PERIODIC,
        TAKEN_PERIODIC_STACK,
    );
    proc_aura(
        &shard,
        wolf,
        TAKEN_DAMAGE_PROC,
        TAKEN_ANY_DAMAGE,
        TAKEN_DAMAGE_STACK,
    );

    cast(&shard, CHARACTER, DOT, wolf);
    shard.assert_call("debug_advance_roll_batch", &[PAST_FIRST_TICK]);

    assert_eq!(
        health(&shard, wolf),
        HEALTH,
        "the shield takes the first tick"
    );
    assert_eq!(
        stacks(&shard, wolf, TAKEN_PERIODIC_STACK),
        0,
        "vmangos Aura::CanProcFrom fires no Proc without a family mask on a tick that dealt nothing"
    );
    assert_eq!(
        stacks(&shard, wolf, TAKEN_DAMAGE_STACK),
        0,
        "a tick the shield takes whole damages nothing"
    );
    shard.assert_call("debug_advance_roll_batch", &[PAST_EXPIRY]);
    assert!(
        health(&shard, wolf) < HEALTH,
        "the second tick passes the shield"
    );
    assert_eq!(stacks(&shard, wolf, TAKEN_PERIODIC_STACK), 1);
    assert_eq!(stacks(&shard, wolf, TAKEN_DAMAGE_STACK), 1);
}

fn spawn_wolf(shard: &Standalone) -> u64 {
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&CHARACTER.to_string(), &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .filter_map(|row| row["guid"].parse::<u64>().ok())
        .max()
        .expect("the spawned wolf must exist")
}

/// A hostile wolf a yard from the Character, both at `HEALTH`; the virtual clock starts on a pass.
fn stage(name: &str) -> (Standalone, u64) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let wolf = spawn_wolf(&shard);
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = false, health = {HEALTH}, \
         max_health = {HEALTH}, faction_template = {CHARACTER_FACTION} WHERE guid = {CHARACTER}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, health = {HEALTH}, \
         max_health = {HEALTH}, faction_template = {WOLF_FACTION} WHERE guid = {wolf}"
    ));
    shard.insert_rows(
        "game_faction_template",
        &[
            &[
                ("id", &CHARACTER_FACTION),
                ("faction", &CHARACTER_FACTION),
                ("faction_group", &1),
                ("friend_group", &1),
                ("enemy_group", &2),
            ],
            &[
                ("id", &WOLF_FACTION),
                ("faction", &WOLF_FACTION),
                ("faction_group", &2),
                ("friend_group", &2),
                ("enemy_group", &1),
            ],
        ],
    );
    (shard, wolf)
}

fn spell(shard: &Standalone, spell_id: u32, extra: &[Field]) {
    let name = format!("Periodic tick fixture {spell_id}");
    let mut fields: Vec<Field> = vec![
        ("spell_id", &spell_id),
        ("name", &name),
        ("gcd_ms", &0u32),
        ("spell_level", &1u32),
    ];
    fields.extend_from_slice(extra);
    shard.insert_row("game_spell", &fields);
}

fn effect(shard: &Standalone, spell_id: u32, extra: &[Field]) {
    let id = packed_spell_effect_id(spell_id, 0);
    let mut fields: Vec<Field> = vec![("id", &id), ("spell_id", &spell_id), ("effect_index", &0u8)];
    fields.extend_from_slice(extra);
    shard.insert_row("game_spell_effect", &fields);
}

/// A spell of `DURATION_MS` that always lands whole, with one periodic effect of `TICK` points.
fn periodic_spell(
    shard: &Standalone,
    spell_id: u32,
    channel: u32,
    kind: u8,
    target: u8,
    extra_effect: &[Field],
) {
    let timing = (DURATION_MS, PERIOD_MS);
    timed_periodic_spell(shard, spell_id, channel, kind, target, timing, extra_effect);
}

/// As `periodic_spell`, lasting `duration_ms` and ticking every `period_ms`.
fn timed_periodic_spell(
    shard: &Standalone,
    spell_id: u32,
    channel: u32,
    kind: u8,
    target: u8,
    (duration_ms, period_ms): (u32, u32),
    extra_effect: &[Field],
) {
    let cast_flags = CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES | channel;
    let harmful = target == T_TARGET_ENEMY;
    spell(
        shard,
        spell_id,
        &[
            ("duration_ms", &duration_ms),
            ("cast_flags", &cast_flags),
            ("custom_flags", &CHAN_NO_DIST_LIMIT),
            ("is_negative", &harmful),
        ],
    );
    let mut fields: Vec<Field> = vec![
        ("kind", &kind),
        ("target", &target),
        ("base_points", &TICK),
        ("period_ms", &period_ms),
    ];
    fields.extend_from_slice(extra_effect);
    effect(shard, spell_id, &fields);
}

fn dot(shard: &Standalone) {
    periodic_spell(shard, DOT, 0, A_PERIODIC_DAMAGE, T_TARGET_ENEMY, &[]);
}

fn long_dot(shard: &Standalone) {
    long_dot_of(shard, LONG_DOT);
}

fn long_dot_of(shard: &Standalone, spell_id: u32) {
    let timing = (LONG_DURATION_MS, LONG_PERIOD_MS);
    timed_periodic_spell(
        shard,
        spell_id,
        0,
        A_PERIODIC_DAMAGE,
        T_TARGET_ENEMY,
        timing,
        &[],
    );
}

/// A Drain Life channel: a leech heals its caster by the damage times `p_1`, in hundredths.
fn drain(shard: &Standalone) {
    periodic_spell(
        shard,
        DRAIN,
        CAST_FLAG_CHANNELED,
        A_PERIODIC_DAMAGE,
        T_TARGET_ENEMY,
        &[("p_1", &100)],
    );
}

/// An Inert Aura on its caster that each cast adds a stack to.
fn stacking_spell(shard: &Standalone, spell_id: u32) {
    spell(
        shard,
        spell_id,
        &[("duration_ms", &60_000u32), ("max_stacks", &10u8)],
    );
    effect(shard, spell_id, &[("kind", &A_INERT), ("target", &T_SELF)]);
}

/// `carrier` holds a Proc on `proc_flags` that always casts `stack_spell` at itself.
fn proc_aura(shard: &Standalone, carrier: u64, spell_id: u32, proc_flags: u32, stack_spell: u32) {
    spell(
        shard,
        spell_id,
        &[
            ("duration_ms", &60_000u32),
            ("proc_flags", &proc_flags),
            ("proc_chance", &100u8),
        ],
    );
    effect(
        shard,
        spell_id,
        &[
            ("kind", &A_PROC_TRIGGER),
            ("target", &T_SELF),
            ("trigger_spell", &stack_spell),
        ],
    );
    stacking_spell(shard, stack_spell);
    cast(shard, carrier, spell_id, carrier);
    assert_eq!(auras(shard, carrier, spell_id), 1, "the Proc must land");
}

fn cast(shard: &Standalone, caster: u64, spell_id: u32, target: u64) {
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &caster.to_string(),
            &spell_id.to_string(),
            &target.to_string(),
        ],
    );
}

fn spell_events(shard: &Standalone, spell_id: u32, kind: u8) -> TableSubscription {
    subscribe_with_fence(
        shard,
        &[&format!(
            "SELECT * FROM game_spell_cast_event_live WHERE spell_id = {spell_id} AND kind = {kind}"
        )],
    )
}

/// The Aura on `holder` ticks once by 2.3 s and `DURATION_MS / PERIOD_MS` times in all, the last
/// at its end, before the next whole-second Aura pass.
fn assert_ticks(shard: &Standalone, logs: &TableSubscription, spell_id: u32, holder: u64) {
    shard.assert_call("debug_advance_roll_batch", &[PAST_FIRST_TICK]);
    assert_eq!(event_count(shard, logs), 1);
    shard.assert_call("debug_advance_roll_batch", &[PAST_EXPIRY]);
    assert_eq!(auras(shard, holder, spell_id), 0, "the Aura has ended");
    assert_eq!(
        event_count(shard, logs),
        (DURATION_MS / PERIOD_MS) as usize,
        "vmangos Aura::Update deals the tick due at the Aura's last instant"
    );
}

fn event_count(shard: &Standalone, logs: &TableSubscription) -> usize {
    fence_subscription(shard, logs);
    event_rows(logs, "game_spell_cast_event_live").len()
}

fn auras(shard: &Standalone, holder: u64, spell_id: u32) -> usize {
    shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = {holder} AND spell_id = {spell_id}"
        ))
        .len()
}

fn stacks(shard: &Standalone, holder: u64, spell_id: u32) -> u32 {
    shard
        .query_rows(&format!(
            "SELECT stacks FROM game_aura WHERE target_guid = {holder} AND spell_id = {spell_id}"
        ))
        .first()
        .map_or(0, |row| number(row, "stacks"))
}

fn health(shard: &Standalone, guid: u64) -> u32 {
    number(
        &shard
            .query_rows(&format!(
                "SELECT health FROM game_world_entity WHERE guid = {guid}"
            ))
            .remove(0),
        "health",
    )
}
