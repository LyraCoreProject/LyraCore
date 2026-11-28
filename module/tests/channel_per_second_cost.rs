mod support;

use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::packing::power_type::HEALTH;
use lyracore_shared::spell::taxonomy::{A_MOD_HEALTH_REGEN_PCT, CAST_FLAG_CHANNELED, T_SELF};
use support::{event_rows, fence_subscription, number, subscribe_with_fence, Standalone};

const CHARACTER: u64 = 1;
const CHANNEL: u32 = 5_142_101;
// Health Funnel rank 1 (755): manaPerSecond 5, power type health, a 10 second channel.
const COST_PER_SECOND: u32 = 5;
const CHANNEL_MS: u32 = 10_000;
// vmangos SPELL_ATTR_EX2_NO_TARGET_PER_SECOND_COSTS, which every Health Funnel rank carries.
const NO_TARGET_PER_SECOND_COSTS: u32 = 0x800;
const CAST_EVENTS: &str = "SELECT * FROM game_spell_cast_event_live WHERE caster_guid = 1";
// `SpellCastEventKind::Interrupt`.
const INTERRUPT: &str = "3";
// `CastRefusalReason::Fizzle`, which the caster sees as SPELL_FAILED_FIZZLE.
const FIZZLE: &str = "37";
// One debug_advance_roll_batch tick is 50 ms of the virtual clock.
const TICKS_PER_SECOND: u32 = 20;

/// The Character channels on itself at the virtual clock's start; an Aura pass follows each second.
fn stage(name: &str, health: u32, attributes_ex_2: u32) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
    shard.clear_schedule("game_event_reaper_schedule");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = false, health = {health}, max_health = 100000, \
         target_guid = 0 WHERE guid = {CHARACTER}"
    ));
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &CHANNEL),
            ("name", &"Per-second cost fixture"),
            ("power_type", &HEALTH),
            ("cost", &0),
            ("cost_per_second", &COST_PER_SECOND),
            ("duration_ms", &CHANNEL_MS),
            ("cast_flags", &CAST_FLAG_CHANNELED),
            ("attributes_ex_2", &attributes_ex_2),
            ("is_negative", &false),
            ("gcd_ms", &0),
            ("range_yd", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(CHANNEL, 0)),
            ("spell_id", &CHANNEL),
            ("kind", &A_MOD_HEALTH_REGEN_PCT),
            ("target", &T_SELF),
        ],
    );
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call(
        "debug_force_cast",
        &[&CHARACTER.to_string(), &CHANNEL.to_string()],
    );
    assert!(channelling(&shard), "the channel must start");
    shard
}

fn advance_ms(shard: &Standalone, ms: u32) {
    shard.assert_call(
        "debug_advance_roll_batch",
        &[&(ms * TICKS_PER_SECOND / 1000).to_string()],
    );
}

fn health(shard: &Standalone) -> u32 {
    number(
        &shard.query_rows(&format!(
            "SELECT health FROM game_world_entity WHERE guid = {CHARACTER}"
        ))[0],
        "health",
    )
}

fn channelling(shard: &Standalone) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE caster_guid = {CHARACTER} AND spell_id = {CHANNEL}"
        ))
        .is_empty()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_channel_takes_its_per_second_cost_at_each_whole_second() {
    let shard = stage("channel-per-second-cost", 1_000, 0);

    advance_ms(&shard, 950);
    assert_eq!(
        health(&shard),
        1_000,
        "nothing is due before the first second"
    );
    advance_ms(&shard, 50);
    assert_eq!(health(&shard), 995);
    advance_ms(&shard, 1_000);
    assert_eq!(health(&shard), 990);
    assert!(channelling(&shard));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_channel_fizzles_when_health_no_longer_exceeds_its_per_second_cost() {
    let shard = stage("channel-per-second-fizzle", COST_PER_SECOND + 1, 0);
    let events = subscribe_with_fence(&shard, &[CAST_EVENTS]);

    advance_ms(&shard, 1_000);
    assert_eq!(health(&shard), 1, "six health pays a cost of five");
    assert!(channelling(&shard));
    advance_ms(&shard, 1_000);

    assert_eq!(health(&shard), 1, "a channel that cannot pay takes nothing");
    assert!(!channelling(&shard), "the channel must end");
    fence_subscription(&shard, &events);
    let interrupts: Vec<String> = event_rows(&events, "game_spell_cast_event_live")
        .into_iter()
        .filter(|row| row["kind"] == INTERRUPT && row["spell_id"] == CHANNEL.to_string())
        .map(|row| row["failure_reason"].clone())
        .collect();
    assert_eq!(interrupts, [FIZZLE]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_no_target_per_second_cost_is_taken_only_for_a_unit_that_targets_the_caster() {
    let shard = stage(
        "channel-per-second-target",
        1_000,
        NO_TARGET_PER_SECOND_COSTS,
    );

    advance_ms(&shard, 1_000);
    assert_eq!(
        health(&shard),
        1_000,
        "a Character targeting nobody pays nothing"
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET target_guid = {CHARACTER} WHERE guid = {CHARACTER}"
    ));
    advance_ms(&shard, 1_000);
    assert_eq!(health(&shard), 995, "a Character targeting itself pays");
}
