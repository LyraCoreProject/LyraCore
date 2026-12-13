mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::guid;
use lyracore_shared::packing::power_type::HEALTH;
use lyracore_shared::spell::taxonomy::{
    A_MOD_HEALTH_REGEN_PCT, A_PERIODIC_HEAL, CAST_FLAG_CHANNELED, E_SUMMON_PET, P_ENTRY,
    T_AREA_ALLY, T_CASTER_PET, T_SELF, T_TARGET_ALLY,
};
use support::{actor, event_rows, fence_subscription, number, subscribe_with_fence, Standalone};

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
const FRIENDLY_FACTION: u32 = 9_401;
const SUMMON_PET: u32 = 5_142_102;
const PET: u64 = guid::character_pet(CHARACTER);
// Health Funnel's range, SpellRange.dbc index 3.
const HEALTH_FUNNEL_RANGE_YD: u32 = 20;
const AREA_RADIUS_YD: f32 = 10.0;

/// Who holds the channel's Auras with the caster: a friend it targets, a friend in the channel's
/// area, or its pet as Health Funnel.
#[derive(Clone, Copy, PartialEq)]
enum Holders {
    Caster,
    CasterAndFriend,
    CasterAndFriendInArea,
    CasterAndPet,
}

/// The channel lands at the virtual clock's start; an Aura pass follows each second.
fn stage(name: &str, health: u32, attributes_ex_2: u32, holders: Holders) -> Standalone {
    stage_after(name, health, attributes_ex_2, holders, 0)
}

/// As `stage`, with the channel landing `delay_ms` after the virtual clock's start.
fn stage_after(
    name: &str,
    health: u32,
    attributes_ex_2: u32,
    holders: Holders,
    delay_ms: u32,
) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    let second_holder = match holders {
        Holders::Caster => None,
        Holders::CasterAndFriend | Holders::CasterAndFriendInArea => Some(spawn_friend(&shard)),
        Holders::CasterAndPet => Some(summon_pet(&shard)),
    };
    let (heal_target, range_yd, radius_yd) = match holders {
        Holders::CasterAndPet => (T_CASTER_PET, HEALTH_FUNNEL_RANGE_YD, 0.0),
        Holders::CasterAndFriendInArea => (T_AREA_ALLY, 0, AREA_RADIUS_YD),
        _ => (T_TARGET_ALLY, 0, 0.0),
    };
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
            ("range_yd", &range_yd),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(CHANNEL, 1)),
            ("spell_id", &CHANNEL),
            ("effect_index", &1),
            ("kind", &A_MOD_HEALTH_REGEN_PCT),
            ("target", &T_SELF),
        ],
    );
    if second_holder.is_some() {
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(CHANNEL, 0)),
                ("spell_id", &CHANNEL),
                ("effect_index", &0),
                ("kind", &A_PERIODIC_HEAL),
                ("target", &heal_target),
                ("radius_yd", &radius_yd),
                ("base_points", &1),
                ("period_ms", &1_000),
            ],
        );
    }
    let target = match holders {
        Holders::CasterAndFriend | Holders::CasterAndFriendInArea => {
            second_holder.unwrap_or(CHARACTER)
        }
        _ => CHARACTER,
    };
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET target_guid = {target} WHERE guid = {CHARACTER}"
    ));
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    if delay_ms > 0 {
        advance_ms(&shard, delay_ms);
    }
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &CHARACTER.to_string(),
            &CHANNEL.to_string(),
            &target.to_string(),
        ],
    );
    assert_eq!(
        holder_count(&shard),
        if second_holder.is_some() { 2 } else { 1 },
        "the channel must start on each unit"
    );
    shard
}

fn spawn_friend(shard: &Standalone) -> u64 {
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&CHARACTER.to_string(), &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    let friend = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .filter_map(|row| row["guid"].parse::<u64>().ok())
        .max()
        .expect("the spawned friend must exist");
    befriend(shard, friend);
    friend
}

fn summon_pet(shard: &Standalone) -> u64 {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &SUMMON_PET),
            ("name", &"Summon pet fixture"),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SUMMON_PET, 0)),
            ("spell_id", &SUMMON_PET),
            ("effect_index", &0),
            ("kind", &E_SUMMON_PET),
            ("target", &T_SELF),
            ("p_0", &TEST_WOLF_ENTRY),
            ("p_0_kind", &P_ENTRY),
        ],
    );
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &CHARACTER.to_string(),
            &SUMMON_PET.to_string(),
            &CHARACTER.to_string(),
        ],
    );
    befriend(shard, PET);
    PET
}

// A unit of the Character's own faction template is friendly to it.
fn befriend(shard: &Standalone, unit: u64) {
    shard.insert_row(
        "game_faction_template",
        &[
            ("id", &FRIENDLY_FACTION),
            ("faction", &FRIENDLY_FACTION),
            ("faction_group", &1),
            ("friend_group", &1),
            ("enemy_group", &2),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {FRIENDLY_FACTION} \
         WHERE guid = {CHARACTER}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, target_guid = 0, \
         faction_template = {FRIENDLY_FACTION}, health = 500, max_health = 1000 \
         WHERE guid = {unit}"
    ));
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

fn holder_count(shard: &Standalone) -> usize {
    holders_of(shard, &CHARACTER.to_string()).len()
}

fn holders_of(shard: &Standalone, caster: &str) -> Vec<String> {
    let mut holders: Vec<String> = shard
        .query_rows(&format!(
            "SELECT target_guid FROM game_aura WHERE caster_guid = {caster} \
             AND spell_id = {CHANNEL}"
        ))
        .into_iter()
        .map(|row| row["target_guid"].clone())
        .collect();
    holders.sort();
    holders.dedup();
    holders
}

fn second_holder(shard: &Standalone) -> String {
    holders_of(shard, &CHARACTER.to_string())
        .into_iter()
        .find(|guid| *guid != CHARACTER.to_string())
        .expect("a second unit must hold the channel")
}

fn channelling(shard: &Standalone) -> bool {
    holder_count(shard) > 0
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_channel_with_only_a_per_level_cost_uses_the_live_caster_level() {
    let shard = stage("channel-level-cost", 1_000, 0, Holders::Caster);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cost_per_second = 0, cost_per_second_per_level = 3 WHERE spell_id = {CHANNEL}"
    ));
    shard.assert_sql("UPDATE game_world_entity SET level = 7 WHERE guid = 1");
    advance_ms(&shard, 1_000);
    assert_eq!(health(&shard), 979);
    shard.assert_sql("UPDATE game_world_entity SET level = 8 WHERE guid = 1");
    advance_ms(&shard, 1_000);
    assert_eq!(health(&shard), 955);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_channel_takes_its_per_second_cost_at_each_whole_second() {
    let shard = stage("channel-per-second-cost", 1_000, 0, Holders::Caster);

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
    let shard = stage(
        "channel-per-second-fizzle",
        COST_PER_SECOND + 1,
        0,
        Holders::Caster,
    );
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
fn a_channel_pays_as_its_periodic_effect_ticks_between_aura_passes() {
    let shard = stage_after(
        "channel-per-second-cost-on-tick",
        1_000,
        0,
        Holders::CasterAndFriend,
        500,
    );

    advance_ms(&shard, 950);
    assert_eq!(health(&shard), 1_000, "the pass at 1 s charges nothing");
    advance_ms(&shard, 50);
    assert_eq!(
        health(&shard),
        990,
        "vmangos charges each holder a second after the channel starts"
    );
    advance_ms(&shard, 500);
    assert_eq!(health(&shard), 990, "the pass at 2 s charges nothing more");
    advance_ms(&shard, 500);
    assert_eq!(health(&shard), 980);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn every_unit_holding_the_channel_pays_its_per_second_cost() {
    let shard = stage(
        "channel-per-second-every-holder",
        1_000,
        0,
        Holders::CasterAndFriend,
    );

    advance_ms(&shard, 1_000);
    assert_eq!(health(&shard), 990, "two units hold the channel");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn health_funnel_pays_once_a_second_while_the_warlock_targets_its_pet() {
    let shard = stage(
        "channel-per-second-once",
        1_000,
        NO_TARGET_PER_SECOND_COSTS,
        Holders::CasterAndFriend,
    );

    advance_ms(&shard, 1_000);
    assert_eq!(health(&shard), 995, "one payment, not one for each unit");
    advance_ms(&shard, 1_000);
    assert_eq!(health(&shard), 990);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn health_funnel_heals_the_pet_and_ends_when_the_pet_leaves_its_range() {
    let shard = stage(
        "channel-per-second-pet",
        1_000,
        NO_TARGET_PER_SECOND_COSTS,
        Holders::CasterAndPet,
    );
    let channel_targets: Vec<String> = shard
        .query_rows(&format!(
            "SELECT channel_target FROM game_aura WHERE caster_guid = {CHARACTER} \
             AND spell_id = {CHANNEL}"
        ))
        .into_iter()
        .map(|row| row["channel_target"].clone())
        .collect();
    assert_eq!(channel_targets, [PET.to_string(), PET.to_string()]);

    let pet_auras = shard.query_rows(&format!(
        "SELECT eff_kind FROM game_aura WHERE target_guid = {PET} AND spell_id = {CHANNEL}"
    ));
    assert_eq!(
        pet_auras
            .iter()
            .map(|row| row["eff_kind"].clone())
            .collect::<Vec<_>>(),
        [A_PERIODIC_HEAL.to_string()],
        "the heal lands on the pet"
    );

    advance_ms(&shard, 1_000);
    assert_eq!(health(&shard), 995, "one payment for the pet's Aura");

    let pet_x: f32 = number(
        &shard.query_rows(&format!(
            "SELECT x FROM game_world_entity WHERE guid = {PET}"
        ))[0],
        "x",
    );
    let away = pet_x + 40.0;
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {away} WHERE guid = {PET}"
    ));
    advance_ms(&shard, 100);
    assert!(
        !channelling(&shard),
        "a pet out of range ends the channel between heals"
    );
    assert_eq!(
        health(&shard),
        995,
        "the range check charges no second payment"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn health_funnel_ends_when_its_pet_dies() {
    let shard = stage(
        "channel-ends-with-pet",
        1_000,
        NO_TARGET_PER_SECOND_COSTS,
        Holders::CasterAndPet,
    );
    shard.assert_call(
        "debug_kill_creature",
        &[&CHARACTER.to_string(), &PET.to_string()],
    );
    assert!(
        !channelling(&shard),
        "the Warlock's Aura must end with the pet's"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn health_funnel_ends_when_its_pet_is_dismissed() {
    // CMSG_PET_ACTION data 0x07000003: a command action carrying COMMAND_DISMISS.
    const DISMISS: &str = "117440515";
    let shard = stage(
        "channel-ends-with-dismissed-pet",
        1_000,
        NO_TARGET_PER_SECOND_COSTS,
        Holders::CasterAndPet,
    );
    shard.assert_call("debug_pet_command", &[&CHARACTER.to_string(), DISMISS, "0"]);
    assert!(
        !channelling(&shard),
        "the Warlock's Aura must end with the dismissed pet's"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_area_channel_runs_on_when_a_unit_in_its_area_dies() {
    let shard = stage(
        "channel-area-holder-dies",
        1_000,
        0,
        Holders::CasterAndFriendInArea,
    );
    let friend = second_holder(&shard);

    shard.assert_call("debug_kill_creature", &[&CHARACTER.to_string(), &friend]);
    assert_eq!(
        holder_count(&shard),
        1,
        "the caster still holds the channel"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn cancelling_a_channelled_aura_ends_only_the_cancellers_own_channel() {
    let shard = stage(
        "channel-cancel-own-only",
        1_000,
        0,
        Holders::CasterAndFriend,
    );
    let friend = second_holder(&shard);
    shard.assert_call(
        "debug_force_cast_at",
        &[&friend, &CHANNEL.to_string(), &CHARACTER.to_string()],
    );
    let friend_holders = vec![CHARACTER.to_string(), friend.clone()];
    assert_eq!(holders_of(&shard, &friend), friend_holders);

    shard.assert_call("gw_cancel_aura", &[&actor(CHARACTER), &CHANNEL.to_string()]);
    assert!(!channelling(&shard), "the Character's own channel ends");
    assert_eq!(
        holders_of(&shard, &friend),
        friend_holders,
        "the friend's channel on the Character runs on"
    );
}
