mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::unit_flags::IN_COMBAT;
use lyracore_shared::spatial::{grid_cell, grid_cell_id};
use lyracore_shared::spell::taxonomy::{
    A_ABSORB, A_FLAG, A_IMMUNITY, A_INERT, A_MOD_SPEED, A_MOD_STAT, A_PERIODIC_DAMAGE,
    A_PERIODIC_SELF_TRIGGER, A_PROC_TRIGGER, A_STEALTH, CAST_FLAG_ALWAYS_HIT, CAST_FLAG_CHANNELED,
    CAST_FLAG_IGNORE_RESISTANCES, E_DAMAGE, E_TELEPORT_UNITS, P_FLAG, P_SCHOOL_MASK, P_SPEED_KIND,
    P_STAT_ID, SPEED_MOVE, SPEED_SWING, STAT_STA, T_AREA_ENEMY, T_GROUND_AREA,
    T_GROUND_AREA_AT_CASTER, T_GROUND_AREA_AT_TARGET_POSITION, T_SELF, T_TARGET_ENEMY,
};
use support::{
    actor, event_rows, fence_subscription, number, refused, subscribe_with_fence, Field, Row,
    Standalone,
};

const CHARACTER: u64 = 1;
const CHARACTER_HEALTH: u32 = 100_000;
const WOLF_HEALTH: u32 = 100_000;
const FIRE: u32 = 0x04;
const FROST: u32 = 0x10;
const FROST_AREA: u32 = 5_123_409;
const FROST_WARD_POOL: i32 = 1_000;
const CHANNELLED_AREA: u32 = 5_123_401;
const PLAIN_AREA: u32 = 5_123_402;
const SHORT_CHANNELLED_AREA: u32 = 5_123_403;
const TIMED_AREA: u32 = 5_123_405;
const TIMED_CAST_MS: u32 = 10_000;
const OTHER_MAP: &str = "1";
const LETHAL_STRIKE: u32 = 5_123_404;
const BLIZZARD_LIKE_AREA: u32 = 5_123_407;
const FIRE_IMMUNITY: u32 = 5_123_408;
// vmangos SPELL_AURA_SCHOOL_IMMUNITY, as Divine Shield carries it.
const SOURCE_SCHOOL_IMMUNITY: i32 = 39;
const BLIZZARD_RANGE_YD: u32 = 30;
const AREA_RADIUS_YD: f32 = 10.0;
const OUTSIDE_YD: f32 = 2.0 * AREA_RADIUS_YD;
const AREA_DURATION_MS: u32 = 6_000;
const SHORT_DURATION_MS: u32 = 3_000;
const PERIOD_MS: u32 = 1_000;
const TICK_DAMAGE: i32 = 10;
// 50 ms scheduler ticks: past one period, past three periods, past the short area's reap.
const ONE_PERIOD_TICKS: &str = "25";
const THREE_PERIOD_TICKS: &str = "61";
const PAST_SHORT_EXPIRY_TICKS: &str = "90";
// Past one Ground Area pass of 100 ms.
const ONE_PASS_TICKS: &str = "3";
const PAST_AREA_EXPIRY_TICKS: &str = "125";
// vmangos SPELL_ATTR_EX3_NO_AVOIDANCE, as Explosive Trap Effect carries it.
const NO_AVOIDANCE: u32 = 0x40;
const RANK_ONE_AREA: u32 = 5_123_410;
const RANK_TWO_AREA: u32 = 5_123_411;
const HELPFUL_AREA: u32 = 5_123_412;
const EXPLOSIVE_TRAP_LIKE: u32 = 5_123_413;
const BLIZZARD_LIKE: u32 = 5_123_414;
const RAIN_OF_FIRE_LIKE: u32 = 5_123_415;
const CONSECRATION_LIKE: u32 = 5_123_416;
const FLAMESTRIKE_LIKE: u32 = 5_123_417;
const FROST_TRAP_LIKE: u32 = 5_123_418;
const HURRICANE_LIKE: u32 = 5_123_419;
const FROST_TRAP_TRIGGER_LIKE: u32 = 5_123_420;
// A stacking self buff, so its stacks count the periodic trigger's casts.
const AREA_TRIGGERED: u32 = 5_123_421;
const HEATED_GROUND_LIKE: u32 = 5_123_422;
const FLARE_LIKE: u32 = 5_123_423;
const STEALTH_LIKE: u32 = 5_123_424;
const EXPLOSIVE_TRAP_EFFECT_LIKE: u32 = 5_123_425;
// A Proc on the Character that each trap activation adds a stack of TRAP_ACTIVATED to.
const TRAP_ACTIVATION_PROC: u32 = 5_123_426;
const TRAP_ACTIVATED: u32 = 5_123_427;
const BANISH_LIKE: u32 = 5_123_428;
const TELEPORT_LIKE: u32 = 5_123_429;
// The Module names Frost Trap Aura by its id, as vmangos's AuraScript does.
const FROST_TRAP_AURA: u32 = 13_810;
// vmangos PROC_FLAG_ON_TRAP_ACTIVATION.
const ON_TRAP_ACTIVATION: u32 = 0x20_0000;
const SPELL_FAMILY_HUNTER: u8 = 9;
// vmangos CF_HUNTER_FIRE_TRAP_EFFECTS and the Freezing Trap that places a trap, which is not one.
const FIRE_TRAP_EFFECTS: u64 = 0x4;
const FREEZING_TRAP_PLACEMENT: u64 = 0x80;
const MECHANIC_BANISH: u8 = 18;
const HOLY: i32 = 0x02;
// vmangos SPELL_ATTR_NOT_IN_COMBAT_ONLY_PEACEFUL.
const NOT_IN_COMBAT_ONLY_PEACEFUL: u32 = 0x1000_0000;
const TRIGGER_PERIOD_MS: u32 = 2_000;
// 50 ms scheduler ticks past one, and then two, 2 s trigger periods, with a pass of slack.
const ONE_TRIGGER_TICKS: &str = "45";
const NEXT_TRIGGER_TICKS: &str = "40";
// vmangos SPELL_AURA_DISPEL_IMMUNITY, kept in an A_FLAG effect's p1, and DISPEL_STEALTH.
const AURA_DISPEL_IMMUNITY: i32 = 41;
const DISPEL_STEALTH: u8 = 5;
// vmangos SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT, as Flare carries it.
const IMMUNITY_PURGES_EFFECT: u32 = 0x8000;
// SpellCastEventKind::Go records the immediate caster and explicit target.
const SPELL_GO: &str = "2";
// SpellCastEventKind::PeriodicLog, which the Native Host sends as SMSG_PERIODICAURALOG.
const PERIODIC_LOG: &str = "6";
// A cast at an equal level target misses at most 4% of the time.
const CAST_ATTEMPTS: usize = 20;
const CHARACTER_FACTION: u32 = 9_201;
const WOLF_FACTION: u32 = 9_202;
// Neutral to both the Character and the wolf; the last two are reputation factions.
const NEUTRAL_FACTION: u32 = 9_203;
const NEUTRAL_REPUTATION_FACTION: u32 = 9_204;
const HOSTILE_REPUTATION_FACTION: u32 = 9_205;
// A base standing at Hostile puts a Character at war with the faction.
const HOSTILE_STANDING: i32 = -6_000;
const START_FORWARD: u32 = lyracore_shared::opcodes::movement::MSG_MOVE_START_FORWARD;
const FORWARD: &str = "[1,0,0,0]";

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_channelled_ground_area_ends_when_its_caster_moves() {
    let (shard, wolf) = stage("channelled-area-caster-moves");
    cast_area(&shard, CHANNELLED_AREA);
    assert_area_placed(&shard);

    step_forward(&shard);

    assert_area_gone(&shard);
    shard.assert_call("debug_advance_roll_batch", &[THREE_PERIOD_TICKS]);
    assert_eq!(
        health(&shard, wolf),
        WOLF_HEALTH,
        "a broken channel deals no tick"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_channelled_ground_area_ends_when_its_caster_dies() {
    let (shard, wolf) = stage("channelled-area-caster-dies");
    cast_area(&shard, CHANNELLED_AREA);
    assert_area_placed(&shard);

    for _ in 0..CAST_ATTEMPTS {
        shard.assert_call(
            "debug_force_cast_at",
            &[
                &wolf.to_string(),
                &LETHAL_STRIKE.to_string(),
                &CHARACTER.to_string(),
            ],
        );
        if is_dead(&shard, CHARACTER) {
            break;
        }
    }
    assert!(
        is_dead(&shard, CHARACTER),
        "the wolf's strike must kill the caster"
    );

    assert_area_gone(&shard);
    shard.assert_call("debug_advance_roll_batch", &[THREE_PERIOD_TICKS]);
    assert_eq!(
        health(&shard, wolf),
        WOLF_HEALTH,
        "a dead caster's area deals no tick"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn queuing_a_next_swing_strike_preserves_the_active_channel() {
    let (shard, wolf) = stage("channelled-area-next-swing");
    let strike = 5_123_499;
    insert_spell(
        &shard,
        strike,
        &[("range_yd", &5)],
        &[
            ("kind", &lyracore_shared::spell::taxonomy::E_NEXT_SWING),
            ("target", &T_TARGET_ENEMY),
        ],
    );
    cast_area(&shard, CHANNELLED_AREA);
    let area = assert_area_placed(&shard);
    shard.assert_call(
        "debug_begin_cast",
        &[
            &CHARACTER.to_string(),
            &strike.to_string(),
            &wolf.to_string(),
        ],
    );
    let rows = shard.query_rows(&format!(
        "SELECT next_swing_spell FROM game_world_entity WHERE guid = {CHARACTER}"
    ));
    assert_eq!(rows[0]["next_swing_spell"], strike.to_string());
    assert_eq!(assert_area_placed(&shard), area);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_new_cast_replaces_the_casters_channelled_ground_area() {
    let (shard, _) = stage("channelled-area-new-cast");
    cast_area(&shard, CHANNELLED_AREA);
    let first = assert_area_placed(&shard);

    cast_area(&shard, CHANNELLED_AREA);

    let second = assert_area_placed(&shard);
    assert_ne!(
        second, first,
        "the new cast must end the first channel's area"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ground_area_without_a_channel_keeps_ticking_after_its_caster_casts_and_moves() {
    let (shard, wolf) = stage("plain-area-outlives-cast");
    cast_area(&shard, PLAIN_AREA);
    let plain = assert_area_placed(&shard);

    cast_area(&shard, CHANNELLED_AREA);
    step_forward(&shard);
    shard.assert_call("debug_advance_roll_batch", &[THREE_PERIOD_TICKS]);

    let ids: Vec<u64> = areas(&shard).iter().map(|row| number(row, "id")).collect();
    assert_eq!(
        ids,
        [plain],
        "only the burn outlives the next cast and the move"
    );
    assert!(
        health(&shard, wolf) < WOLF_HEALTH,
        "the burn keeps dealing damage"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_channelled_ground_area_deals_its_last_tick_and_removes_its_dynamic_object_at_expiry() {
    let (shard, wolf) = stage("channelled-area-expiry");
    cast_area(&shard, SHORT_CHANNELLED_AREA);
    assert_area_placed(&shard);
    let amount: u32 = number(&areas(&shard)[0], "amount");
    assert!(amount > 0, "the area must deal damage");

    shard.assert_call("debug_advance_roll_batch", &[PAST_SHORT_EXPIRY_TICKS]);

    let ticks = SHORT_DURATION_MS / PERIOD_MS;
    assert_eq!(health(&shard, wolf), WOLF_HEALTH - ticks * amount);
    assert_area_gone(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_unit_that_walks_into_a_ground_area_after_the_cast_takes_its_ticks() {
    let (shard, wolf) = stage("ground-area-walk-in");
    let (x, y, z) = position(&shard, CHARACTER);
    let centre = (x + OUTSIDE_YD, y);
    cast_area_at(&shard, BLIZZARD_LIKE_AREA, (centre.0, centre.1, z));
    assert_area_placed(&shard);

    shard.assert_call("debug_advance_roll_batch", &[ONE_PERIOD_TICKS]);
    assert_eq!(
        health(&shard, wolf),
        WOLF_HEALTH,
        "a unit outside the area takes no tick"
    );

    move_unit(&shard, wolf, centre);
    shard.assert_call("debug_advance_roll_batch", &[ONE_PERIOD_TICKS]);

    assert!(
        health(&shard, wolf) < WOLF_HEALTH,
        "a unit that walks in takes the next tick"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_frost_ward_absorbs_a_frost_ground_area_tick() {
    let (shard, wolf) = stage("ground-area-frost-ward");
    insert_spell(
        &shard,
        FROST_AREA,
        &[("duration_ms", &AREA_DURATION_MS), ("school_mask", &FROST)],
        &[
            ("kind", &A_PERIODIC_DAMAGE),
            ("target", &T_GROUND_AREA_AT_CASTER),
            ("base_points", &TICK_DAMAGE),
            ("period_ms", &PERIOD_MS),
            ("radius_yd", &AREA_RADIUS_YD),
        ],
    );
    shard.assert_call(
        "debug_fill_aura_slots",
        &[&wolf.to_string(), &CHARACTER.to_string(), "false", "1"],
    );
    shard.assert_sql(&format!(
        "UPDATE game_aura SET eff_kind = {A_ABSORB}, eff_p0 = {FROST}, eff_p0_kind = {P_SCHOOL_MASK}, \
         amount_remaining = {FROST_WARD_POOL} WHERE target_guid = {wolf}"
    ));
    cast_area(&shard, FROST_AREA);
    assert_area_placed(&shard);

    shard.assert_call("debug_advance_roll_batch", &[ONE_PERIOD_TICKS]);

    assert_eq!(health(&shard, wolf), WOLF_HEALTH, "the ward takes the tick");
    let ward = shard.query_rows(&format!(
        "SELECT amount_remaining FROM game_aura WHERE target_guid = {wolf} AND eff_kind = {A_ABSORB}"
    ));
    assert!(number::<i32>(&ward[0], "amount_remaining") < FROST_WARD_POOL);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_channelled_ground_area_ends_when_its_caster_teleports_on_the_map() {
    let (shard, wolf) = stage("channelled-area-near-teleport");
    cast_area(&shard, CHANNELLED_AREA);
    assert_area_placed(&shard);

    teleport(&shard, None);

    assert_area_gone(&shard);
    shard.assert_call("debug_advance_roll_batch", &[THREE_PERIOD_TICKS]);
    assert_eq!(
        health(&shard, wolf),
        WOLF_HEALTH,
        "a teleported caster's channel deals no tick"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creatures_ground_area_without_a_ground_point_lands_on_its_target() {
    let (shard, wolf) = stage("ground-area-creature-target");
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &wolf.to_string(),
            &BLIZZARD_LIKE_AREA.to_string(),
            &CHARACTER.to_string(),
        ],
    );

    let rows = shard.query_rows(&format!(
        "SELECT x, y FROM game_ground_area WHERE caster_guid = {wolf}"
    ));
    assert_eq!(
        rows.len(),
        1,
        "the wolf must place one ground area: {rows:?}"
    );
    let area: (f32, f32) = (number(&rows[0], "x"), number(&rows[0], "y"));
    let (x, y, _) = position(&shard, CHARACTER);
    assert!(
        (area.0 - x).abs() < 0.01 && (area.1 - y).abs() < 0.01,
        "the area must land on the wolf's target, not on the wolf: {area:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_characters_ground_area_hits_a_neutral_creature_without_reputation() {
    let (shard, wolf) = stage("ground-area-neutral-beast");
    set_faction(&shard, wolf, NEUTRAL_FACTION);

    cast_area(&shard, PLAIN_AREA);
    shard.assert_call("debug_advance_roll_batch", &[ONE_PERIOD_TICKS]);

    assert!(health(&shard, wolf) < WOLF_HEALTH);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_characters_ground_area_hits_a_reputation_faction_only_at_war() {
    let (shard, guard) = stage("ground-area-reputation");
    let enemy = spawn_wolf(&shard, 2.0);
    set_faction(&shard, guard, NEUTRAL_REPUTATION_FACTION);
    set_faction(&shard, enemy, HOSTILE_REPUTATION_FACTION);

    cast_area(&shard, PLAIN_AREA);
    shard.assert_call("debug_advance_roll_batch", &[ONE_PERIOD_TICKS]);

    assert_eq!(
        health(&shard, guard),
        WOLF_HEALTH,
        "a town guard at Neutral is spared"
    );
    assert!(
        health(&shard, enemy) < WOLF_HEALTH,
        "a faction the Character is at war with is hit"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ground_area_without_a_channel_survives_a_teleport_on_the_map_and_ends_at_a_map_change() {
    let (shard, _) = stage("plain-area-teleports");
    cast_area(&shard, PLAIN_AREA);
    let plain = assert_area_placed(&shard);

    teleport(&shard, None);
    assert_eq!(
        assert_area_placed(&shard),
        plain,
        "a same-map teleport keeps the burn"
    );

    teleport(&shard, Some(OTHER_MAP));
    assert_area_gone(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creatures_ground_area_spares_a_creature_neutral_to_it() {
    let (shard, wolf) = stage("ground-area-creature-neutral");
    let critter = spawn_wolf(&shard, 2.0);
    set_faction(&shard, critter, NEUTRAL_FACTION);

    shard.assert_call(
        "debug_force_cast_at",
        &[
            &wolf.to_string(),
            &PLAIN_AREA.to_string(),
            &wolf.to_string(),
        ],
    );
    shard.assert_call("debug_advance_roll_batch", &[ONE_PERIOD_TICKS]);

    assert_eq!(
        health(&shard, critter),
        WOLF_HEALTH,
        "the neutral creature is spared"
    );
    assert!(
        health(&shard, CHARACTER) < CHARACTER_HEALTH,
        "the wolf's enemy is hit"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ground_point_inside_minimum_range_is_too_close() {
    let (shard, _) = stage("ground-area-too-close");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET min_range_yd = 8 WHERE spell_id = {BLIZZARD_LIKE_AREA}"
    ));
    let (x, y, z) = position(&shard, CHARACTER);
    let nonzero = |axis: f32| if axis == 0.0 { 1.0 } else { axis };
    refused(
        &shard,
        "debug_cast_spell_at",
        &[
            &CHARACTER.to_string(),
            &BLIZZARD_LIKE_AREA.to_string(),
            "0",
            &nonzero(x + 4.0).to_string(),
            &nonzero(y).to_string(),
            &nonzero(z).to_string(),
        ],
        "too close",
    );
    assert!(areas(&shard).is_empty(), "a refused cast places no area");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ground_point_out_of_range_is_refused() {
    let (shard, _) = stage("ground-area-out-of-range");
    let (x, y, z) = position(&shard, CHARACTER);
    let far = (x + 3.0 * OUTSIDE_YD).to_string();

    refused(
        &shard,
        "debug_cast_spell_at",
        &[
            &CHARACTER.to_string(),
            &BLIZZARD_LIKE_AREA.to_string(),
            "0",
            &far,
            &y.to_string(),
            &z.to_string(),
        ],
        "out of range",
    );

    assert!(areas(&shard).is_empty(), "a refused cast places no area");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_caster_under_a_school_immunity_still_places_its_ground_area() {
    let (shard, _) = stage("ground-area-immune-caster");
    insert_spell(
        &shard,
        FIRE_IMMUNITY,
        &[("duration_ms", &600_000), ("is_negative", &false)],
        &[
            ("kind", &A_IMMUNITY),
            ("target", &T_SELF),
            ("p_0", &(FIRE as i32)),
            ("p_0_kind", &P_SCHOOL_MASK),
            ("p_1", &SOURCE_SCHOOL_IMMUNITY),
        ],
    );
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &CHARACTER.to_string(),
            &FIRE_IMMUNITY.to_string(),
            &CHARACTER.to_string(),
        ],
    );

    cast_area(&shard, PLAIN_AREA);

    assert_area_placed(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ground_area_without_a_channel_ends_when_its_caster_enters_another_instance_of_the_map() {
    let (shard, _) = stage("plain-area-instance-change");
    cast_area(&shard, PLAIN_AREA);
    assert_area_placed(&shard);

    shard.assert_call("debug_create_fixture_instance", &[&CHARACTER.to_string()]);

    let instance = shard.query_rows(&format!(
        "SELECT instance_id FROM game_world_entity WHERE guid = {CHARACTER}"
    ))[0]["instance_id"]
        .clone();
    assert_ne!(instance, "0", "the caster must have entered a new Instance");
    assert_area_gone(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_cast_in_progress_ends_when_its_caster_teleports() {
    let (shard, _) = stage("cast-teleport");
    begin_timed_cast(&shard);

    teleport(&shard, None);

    assert_eq!(pending_casts(&shard), 0, "a teleport interrupts the cast");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_logout_ends_the_casters_ground_areas() {
    let (shard, wolf) = stage("channelled-area-logout");
    cast_area(&shard, PLAIN_AREA);
    cast_area(&shard, CHANNELLED_AREA);
    assert_eq!(areas(&shard).len(), 2, "the burn and the channel's area");

    shard.assert_call("debug_logout_character", &[&CHARACTER.to_string()]);

    assert_area_gone(&shard);
    shard.assert_call("debug_advance_roll_batch", &[THREE_PERIOD_TICKS]);
    assert_eq!(
        health(&shard, wolf),
        WOLF_HEALTH,
        "a logged out caster's areas deal no tick"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_logout_ends_the_casters_cast_in_progress() {
    let (shard, _) = stage("cast-logout");
    begin_timed_cast(&shard);

    shard.assert_call("debug_logout_character", &[&CHARACTER.to_string()]);

    assert_eq!(pending_casts(&shard), 0, "a logout ends the cast");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_unit_that_walks_into_a_ground_area_gets_its_aura() {
    let (shard, wolf) = stage("ground-area-walk-in-aura");
    let (x, y, z) = position(&shard, CHARACTER);
    let centre = (x + OUTSIDE_YD, y);
    cast_area_at(&shard, BLIZZARD_LIKE_AREA, (centre.0, centre.1, z));
    assert!(
        auras(&shard, wolf, BLIZZARD_LIKE_AREA).is_empty(),
        "a unit outside the area holds no Aura"
    );

    move_unit(&shard, wolf, centre);
    shard.assert_call("debug_advance_roll_batch", &[ONE_PASS_TICKS]);

    assert_eq!(auras(&shard, wolf, BLIZZARD_LIKE_AREA).len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_unit_that_walks_out_of_a_ground_area_loses_its_aura() {
    let (shard, wolf) = stage("ground-area-walk-out-aura");
    cast_area(&shard, PLAIN_AREA);
    assert_eq!(
        auras(&shard, wolf, PLAIN_AREA).len(),
        1,
        "a unit inside gets the Aura as the area lands"
    );

    let (x, y, _) = position(&shard, CHARACTER);
    move_unit(&shard, wolf, (x + OUTSIDE_YD, y));
    shard.assert_call("debug_advance_roll_batch", &[ONE_PASS_TICKS]);

    assert!(auras(&shard, wolf, PLAIN_AREA).is_empty());
    shard.assert_call("debug_advance_roll_batch", &[THREE_PERIOD_TICKS]);
    assert_eq!(
        health(&shard, wolf),
        WOLF_HEALTH,
        "a unit that left takes no tick"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_unit_behind_a_wall_gets_no_aura_from_a_characters_ground_area() {
    let (shard, sheltered) = stage("ground-area-wall");
    let exposed = spawn_wolf(&shard, 2.0);
    set_faction(&shard, exposed, WOLF_FACTION);
    let (x, y, _) = position(&shard, CHARACTER);
    move_unit(&shard, sheltered, (x + 6.0, y));
    move_unit(&shard, exposed, (x - 4.0, y));
    shard.assert_call("debug_raise_wall", &[&CHARACTER.to_string(), "3.0"]);

    cast_area(&shard, PLAIN_AREA);
    shard.assert_call("debug_advance_roll_batch", &[ONE_PERIOD_TICKS]);

    assert!(auras(&shard, sheltered, PLAIN_AREA).is_empty());
    assert_eq!(health(&shard, sheltered), WOLF_HEALTH);
    assert_eq!(auras(&shard, exposed, PLAIN_AREA).len(), 1);
    assert!(health(&shard, exposed) < WOLF_HEALTH);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_end_of_a_ground_area_removes_its_aura() {
    let (shard, wolf) = stage("ground-area-end-aura");
    cast_area(&shard, PLAIN_AREA);
    let amount = area_amount(&shard, PLAIN_AREA, 0);
    assert_eq!(auras(&shard, wolf, PLAIN_AREA).len(), 1);

    shard.assert_call("debug_advance_roll_batch", &[PAST_AREA_EXPIRY_TICKS]);

    assert_area_gone(&shard);
    assert!(auras(&shard, wolf, PLAIN_AREA).is_empty());
    let ticks = AREA_DURATION_MS / PERIOD_MS;
    assert_eq!(health(&shard, wolf), WOLF_HEALTH - ticks * amount);
}

/// One damaging Ground Area shape: its spell, duration, period and whether a strike lands first.
struct DamageArea {
    spell_id: u32,
    duration_ms: u32,
    period_ms: u32,
    channelled: bool,
    at_caster: bool,
    strikes_first: bool,
    attributes_ex_3: u32,
}

impl DamageArea {
    fn insert(&self, shard: &Standalone) {
        let channel = if self.channelled {
            CAST_FLAG_CHANNELED
        } else {
            0
        };
        let cast_flags = CAST_FLAG_IGNORE_RESISTANCES | CAST_FLAG_ALWAYS_HIT | channel;
        let target = if self.at_caster {
            T_GROUND_AREA_AT_CASTER
        } else {
            T_GROUND_AREA
        };
        let area: &[Field] = &[
            ("kind", &A_PERIODIC_DAMAGE),
            ("target", &target),
            ("base_points", &TICK_DAMAGE),
            ("period_ms", &self.period_ms),
            ("radius_yd", &AREA_RADIUS_YD),
        ];
        let strike: &[Field] = &[
            ("kind", &E_DAMAGE),
            ("target", &T_AREA_ENEMY),
            ("base_points", &50),
            ("radius_yd", &AREA_RADIUS_YD),
        ];
        let spell: &[Field] = &[
            ("duration_ms", &self.duration_ms),
            ("cast_flags", &cast_flags),
            ("attributes_ex_3", &self.attributes_ex_3),
        ];
        if self.strikes_first {
            insert_spell(shard, self.spell_id, spell, strike);
            insert_effect(shard, self.spell_id, 1, area);
        } else {
            insert_spell(shard, self.spell_id, spell, area);
        }
    }

    fn area_effect(&self) -> u8 {
        u8::from(self.strikes_first)
    }

    fn ticks(&self) -> u32 {
        self.duration_ms / self.period_ms
    }

    fn past_its_end(&self) -> String {
        (self.duration_ms / 50 + 5).to_string()
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_unit_inside_from_cast_to_end_takes_every_tick_of_each_damage_area() {
    let (shard, wolf) = stage("ground-area-damage-totals");
    let shapes = [
        // Blizzard: 8 s channel, 1 s period, at the ground point.
        DamageArea {
            spell_id: BLIZZARD_LIKE,
            duration_ms: 8_000,
            period_ms: 1_000,
            channelled: true,
            at_caster: false,
            strikes_first: false,
            attributes_ex_3: 0,
        },
        // Rain of Fire: 8 s channel, 2 s period.
        DamageArea {
            spell_id: RAIN_OF_FIRE_LIKE,
            duration_ms: 8_000,
            period_ms: 2_000,
            channelled: true,
            at_caster: false,
            strikes_first: false,
            attributes_ex_3: 0,
        },
        // Consecration: 8 s, 1 s period, at the caster.
        DamageArea {
            spell_id: CONSECRATION_LIKE,
            duration_ms: 8_000,
            period_ms: 1_000,
            channelled: false,
            at_caster: true,
            strikes_first: false,
            attributes_ex_3: 0,
        },
        // Flamestrike: a strike, then 8 s of burn with a 2 s period.
        DamageArea {
            spell_id: FLAMESTRIKE_LIKE,
            duration_ms: 8_000,
            period_ms: 2_000,
            channelled: false,
            at_caster: false,
            strikes_first: true,
            attributes_ex_3: 0,
        },
        // Explosive Trap Effect: a strike, then 20 s of burn that outlasts leaving.
        DamageArea {
            spell_id: EXPLOSIVE_TRAP_LIKE,
            duration_ms: 20_000,
            period_ms: 2_000,
            channelled: false,
            at_caster: false,
            strikes_first: true,
            attributes_ex_3: NO_AVOIDANCE,
        },
    ];
    for shape in &shapes {
        shape.insert(&shard);
    }

    for shape in &shapes {
        cast_area(&shard, shape.spell_id);
        let amount = area_amount(&shard, shape.spell_id, shape.area_effect());
        assert!(amount > 0, "spell {} must tick damage", shape.spell_id);
        let after_cast = health(&shard, wolf);

        shard.assert_call("debug_advance_roll_batch", &[&shape.past_its_end()]);

        assert_eq!(
            after_cast - health(&shard, wolf),
            shape.ticks() * amount,
            "spell {} must deal every tick of its duration",
            shape.spell_id
        );
        assert_area_gone(&shard);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_unit_inside_holds_an_areas_slow_from_cast_to_end() {
    let (shard, wolf) = stage("ground-area-slows");
    // Frost Trap Aura: a 30 s movement slow with no damage.
    insert_spell(
        &shard,
        FROST_TRAP_LIKE,
        &[("duration_ms", &30_000)],
        &[
            ("kind", &A_MOD_SPEED),
            ("target", &T_GROUND_AREA),
            ("base_points", &-60),
            ("p_0", &SPEED_MOVE),
            ("p_0_kind", &P_SPEED_KIND),
            ("radius_yd", &AREA_RADIUS_YD),
        ],
    );
    // Hurricane: a 10 s channel with a 1 s damage period and an attack speed slow.
    insert_spell(
        &shard,
        HURRICANE_LIKE,
        &[
            ("duration_ms", &10_000),
            (
                "cast_flags",
                &(CAST_FLAG_IGNORE_RESISTANCES | CAST_FLAG_CHANNELED),
            ),
        ],
        &[
            ("kind", &A_PERIODIC_DAMAGE),
            ("target", &T_GROUND_AREA),
            ("base_points", &TICK_DAMAGE),
            ("period_ms", &PERIOD_MS),
            ("radius_yd", &AREA_RADIUS_YD),
        ],
    );
    insert_effect(
        &shard,
        HURRICANE_LIKE,
        1,
        &[
            ("kind", &A_MOD_SPEED),
            ("target", &T_GROUND_AREA),
            ("base_points", &-25),
            ("p_0", &SPEED_SWING),
            ("p_0_kind", &P_SPEED_KIND),
            ("radius_yd", &AREA_RADIUS_YD),
        ],
    );

    cast_area(&shard, FROST_TRAP_LIKE);
    assert_eq!(dynamic_objects(&shard).len(), 1, "the slow draws its area");
    assert_eq!(slows(&shard, wolf, FROST_TRAP_LIKE), 1);
    shard.assert_call("debug_advance_roll_batch", &["590"]);
    assert_eq!(
        slows(&shard, wolf, FROST_TRAP_LIKE),
        1,
        "the slow holds until the area ends"
    );
    shard.assert_call("debug_advance_roll_batch", &["15"]);
    assert_eq!(slows(&shard, wolf, FROST_TRAP_LIKE), 0);
    assert_area_gone(&shard);

    cast_area(&shard, HURRICANE_LIKE);
    assert_eq!(areas(&shard).len(), 2, "one area for each effect");
    let amount = area_amount(&shard, HURRICANE_LIKE, 0);
    let after_cast = health(&shard, wolf);
    assert_eq!(slows(&shard, wolf, HURRICANE_LIKE), 1);
    shard.assert_call("debug_advance_roll_batch", &["190"]);
    assert_eq!(
        slows(&shard, wolf, HURRICANE_LIKE),
        1,
        "the slow holds until the channel ends"
    );
    shard.assert_call("debug_advance_roll_batch", &["15"]);
    assert_eq!(slows(&shard, wolf, HURRICANE_LIKE), 0);
    assert_eq!(after_cast - health(&shard, wolf), 10 * amount);
    assert_area_gone(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_aura_that_outlasts_leaving_stays_on_a_unit_that_walks_out() {
    let (shard, wolf) = stage("ground-area-outlasts-leaving");
    DamageArea {
        spell_id: EXPLOSIVE_TRAP_LIKE,
        duration_ms: 20_000,
        period_ms: 2_000,
        channelled: false,
        at_caster: false,
        strikes_first: false,
        attributes_ex_3: NO_AVOIDANCE,
    }
    .insert(&shard);
    cast_area(&shard, EXPLOSIVE_TRAP_LIKE);
    assert_eq!(auras(&shard, wolf, EXPLOSIVE_TRAP_LIKE).len(), 1);

    let (x, y, _) = position(&shard, CHARACTER);
    move_unit(&shard, wolf, (x + OUTSIDE_YD, y));
    let latecomer = spawn_wolf(&shard, 2.0);
    set_faction(&shard, latecomer, WOLF_FACTION);
    shard.assert_call("debug_advance_roll_batch", &["45"]);

    assert_eq!(auras(&shard, wolf, EXPLOSIVE_TRAP_LIKE).len(), 1);
    assert!(
        health(&shard, wolf) < WOLF_HEALTH,
        "the Aura ticks on a unit that left"
    );
    assert!(
        auras(&shard, latecomer, EXPLOSIVE_TRAP_LIKE).is_empty(),
        "the area gives its Aura only as it lands"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ground_area_tick_sends_a_periodic_aura_log_from_its_caster() {
    let (shard, wolf) = stage("ground-area-periodic-log");
    let events = subscribe_with_fence(&shard, &["SELECT * FROM game_spell_cast_event_live"]);
    cast_area(&shard, PLAIN_AREA);
    let amount = area_amount(&shard, PLAIN_AREA, 0);

    shard.assert_call("debug_advance_roll_batch", &[ONE_PERIOD_TICKS]);
    fence_subscription(&shard, &events);

    let ticks: Vec<Row> = event_rows(&events, "game_spell_cast_event_live")
        .into_iter()
        .filter(|row| row["spell_id"] == PLAIN_AREA.to_string() && row["kind"] == PERIODIC_LOG)
        .collect();
    // The scenario fixtures stand more creatures inside the area; each unit takes one tick.
    let units: std::collections::BTreeSet<u64> =
        ticks.iter().map(|row| number(row, "target_guid")).collect();
    assert_eq!(
        units.len(),
        ticks.len(),
        "one tick a unit in the first period: {ticks:?}"
    );
    let tick = ticks
        .iter()
        .find(|row| number::<u64>(row, "target_guid") == wolf)
        .expect("the wolf must take its tick");
    assert_eq!(number::<u64>(tick, "caster_guid"), CHARACTER);
    assert_eq!(number::<u32>(tick, "damage"), amount);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_game_master_character_gets_no_aura_from_a_ground_area() {
    let (shard, wolf) = stage("ground-area-game-master");
    // GM visibility is independent of the godmode damage override.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET player_flags = {} WHERE guid = {CHARACTER}",
        lyracore_shared::constants::player_flags::GM
    ));

    shard.assert_call(
        "debug_force_cast_at",
        &[
            &wolf.to_string(),
            &PLAIN_AREA.to_string(),
            &wolf.to_string(),
        ],
    );
    shard.assert_call("debug_advance_roll_batch", &[ONE_PERIOD_TICKS]);

    assert!(auras(&shard, CHARACTER, PLAIN_AREA).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_helpful_ground_area_gives_its_aura_to_its_caster_and_no_enemy() {
    let (shard, wolf) = stage("ground-area-helpful");
    insert_spell(
        &shard,
        HELPFUL_AREA,
        &[("duration_ms", &AREA_DURATION_MS), ("is_negative", &false)],
        &[
            ("kind", &A_MOD_STAT),
            ("target", &T_GROUND_AREA_AT_CASTER),
            ("base_points", &5),
            ("p_0", &STAT_STA),
            ("p_0_kind", &P_STAT_ID),
            ("radius_yd", &AREA_RADIUS_YD),
        ],
    );

    cast_area(&shard, HELPFUL_AREA);

    assert_eq!(auras(&shard, CHARACTER, HELPFUL_AREA).len(), 1);
    assert!(auras(&shard, wolf, HELPFUL_AREA).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn two_casters_areas_of_different_ranks_both_tick_a_unit() {
    let (shard, wolf) = stage("ground-area-two-ranks");
    insert_ranked_areas(&shard);
    let ally = spawn_wolf(&shard, 2.0);
    set_faction(&shard, ally, CHARACTER_FACTION);

    cast_area(&shard, RANK_ONE_AREA);
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &ally.to_string(),
            &RANK_TWO_AREA.to_string(),
            &ally.to_string(),
        ],
    );
    let amounts: u32 = shard
        .query_rows("SELECT amount FROM game_ground_area")
        .iter()
        .map(|row| number::<u32>(row, "amount"))
        .sum();
    assert_eq!(auras(&shard, wolf, RANK_ONE_AREA).len(), 1);
    assert_eq!(auras(&shard, wolf, RANK_TWO_AREA).len(), 1);

    shard.assert_call("debug_advance_roll_batch", &[ONE_PERIOD_TICKS]);

    assert_eq!(WOLF_HEALTH - health(&shard, wolf), amounts);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn one_casters_overlapping_areas_keep_the_higher_rank_on_a_unit() {
    let (shard, wolf) = stage("ground-area-own-ranks");
    insert_ranked_areas(&shard);

    cast_area(&shard, RANK_ONE_AREA);
    cast_area(&shard, RANK_TWO_AREA);
    shard.assert_call("debug_advance_roll_batch", &[ONE_PASS_TICKS]);

    assert!(
        auras(&shard, wolf, RANK_ONE_AREA).is_empty(),
        "the lower rank's area yields to the higher rank"
    );
    assert_eq!(auras(&shard, wolf, RANK_TWO_AREA).len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn one_casters_overlapping_areas_share_an_aura_that_takes_the_later_end() {
    let (shard, wolf) = stage("ground-area-shared-aura-end");
    cast_area(&shard, PLAIN_AREA);
    let first_end = aura_end(&shard, wolf, PLAIN_AREA);
    shard.assert_call("debug_advance_roll_batch", &[ONE_PERIOD_TICKS]);

    cast_area(&shard, PLAIN_AREA);

    assert_eq!(areas(&shard).len(), 2);
    assert!(
        aura_end(&shard, wolf, PLAIN_AREA) > first_end,
        "vmangos DynamicObjectUpdater::VisitHelper gives the shared Aura the later area's end"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_unit_inside_an_areas_periodic_trigger_casts_it_at_itself_each_period_until_it_leaves() {
    let (shard, wolf) = stage("ground-area-periodic-trigger");
    let outside = spawn_wolf(&shard, OUTSIDE_YD);
    set_faction(&shard, outside, WOLF_FACTION);
    insert_frost_trap_trigger_like(&shard, FROST_TRAP_TRIGGER_LIKE);

    let events = subscribe_with_fence(&shard, &["SELECT * FROM game_spell_cast_event_live"]);
    cast_area(&shard, FROST_TRAP_TRIGGER_LIKE);
    assert_eq!(slows(&shard, wolf, FROST_TRAP_TRIGGER_LIKE), 1);
    assert_eq!(
        self_triggers(&shard, wolf),
        1,
        "the unit inside holds the trigger"
    );
    assert_eq!(self_triggers(&shard, outside), 0);
    assert_eq!(slows(&shard, outside, FROST_TRAP_TRIGGER_LIKE), 0);
    assert_eq!(
        triggered_stacks(&shard, wolf),
        None,
        "no cast before a period"
    );

    shard.assert_call("debug_advance_roll_batch", &[ONE_TRIGGER_TICKS]);
    assert_eq!(
        triggered_stacks(&shard, wolf),
        Some(1),
        "vmangos Aura::TriggerSpell: the unit inside casts the trigger at itself"
    );
    shard.assert_call("debug_advance_roll_batch", &[NEXT_TRIGGER_TICKS]);
    assert_eq!(triggered_stacks(&shard, wolf), Some(2), "one cast a period");
    assert_eq!(triggered_stacks(&shard, outside), None);

    let (x, y, _) = position(&shard, CHARACTER);
    move_unit(&shard, wolf, (x + OUTSIDE_YD, y + OUTSIDE_YD));
    shard.assert_call("debug_advance_roll_batch", &[ONE_PASS_TICKS]);
    assert_eq!(self_triggers(&shard, wolf), 0, "leaving ends the trigger");
    assert_eq!(slows(&shard, wolf, FROST_TRAP_TRIGGER_LIKE), 0);
    shard.assert_call("debug_advance_roll_batch", &[ONE_TRIGGER_TICKS]);
    assert_eq!(triggered_stacks(&shard, wolf), Some(2));

    fence_subscription(&shard, &events);
    let rows = event_rows(&events, "game_spell_cast_event_live");
    assert_eq!(trigger_casters(&rows, wolf), [wolf, wolf]);
    assert!(trigger_casters(&rows, outside).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn frost_trap_auras_periodic_trigger_activates_its_casters_trap_proc_on_each_unit_inside() {
    let (shard, wolf) = stage("ground-area-frost-trap-activation");
    insert_frost_trap_trigger_like(&shard, FROST_TRAP_AURA);
    insert_trap_activation_proc(&shard);

    let events = subscribe_with_fence(&shard, &["SELECT * FROM game_spell_cast_event_live"]);
    cast_area(&shard, FROST_TRAP_AURA);
    assert_eq!(
        trap_activations(&shard),
        0,
        "placing the area activates no trap"
    );
    shard.assert_call("debug_advance_roll_batch", &[ONE_TRIGGER_TICKS]);

    fence_subscription(&shard, &events);
    let rows = event_rows(&events, "game_spell_cast_event_live");
    assert_eq!(trigger_casters(&rows, wolf), [wolf]);
    assert_eq!(triggered_stacks(&shard, wolf), Some(1));
    let inside = shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE spell_id = {FROST_TRAP_AURA} \
             AND eff_kind = {A_PERIODIC_SELF_TRIGGER}"
        ))
        .len() as u32;
    assert_eq!(
        trap_activations(&shard),
        inside,
        "vmangos HunterFrostTrapAuraScript: the caster's trap proc, once for each unit inside"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_fire_trap_effects_hit_activates_its_casters_trap_proc_and_another_hunter_spell_does_not() {
    let (shard, wolf) = stage("ground-area-fire-trap-activation");
    insert_trap_activation_proc(&shard);
    insert_spell(
        &shard,
        EXPLOSIVE_TRAP_EFFECT_LIKE,
        &[
            (
                "cast_flags",
                &(CAST_FLAG_IGNORE_RESISTANCES | CAST_FLAG_ALWAYS_HIT),
            ),
            ("family_name", &SPELL_FAMILY_HUNTER),
            ("family_flags", &FREEZING_TRAP_PLACEMENT),
        ],
        &[
            ("kind", &E_DAMAGE),
            ("target", &T_TARGET_ENEMY),
            ("base_points", &TICK_DAMAGE),
        ],
    );
    // A Proc fires only from a request after the one that applied it.
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    let strike = || {
        shard.assert_call(
            "debug_force_cast_at",
            &[
                &CHARACTER.to_string(),
                &EXPLOSIVE_TRAP_EFFECT_LIKE.to_string(),
                &wolf.to_string(),
            ],
        );
    };

    strike();
    assert!(health(&shard, wolf) < WOLF_HEALTH);
    assert_eq!(
        trap_activations(&shard),
        0,
        "a hunter Spell that is no trap effect"
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell SET family_flags = {FIRE_TRAP_EFFECTS} \
         WHERE spell_id = {EXPLOSIVE_TRAP_EFFECT_LIKE}"
    ));
    strike();

    assert_eq!(
        trap_activations(&shard),
        1,
        "vmangos prepareDataForTriggerSystem: a fire trap effect's hit activates a trap"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_banished_unit_inside_an_area_casts_no_periodic_trigger() {
    let (shard, wolf) = stage("ground-area-trigger-banished");
    insert_frost_trap_trigger_like(&shard, FROST_TRAP_TRIGGER_LIKE);
    // A banish's school immunity, here to Holy alone so the fire area still reaches the wolf.
    insert_spell(
        &shard,
        BANISH_LIKE,
        &[
            ("duration_ms", &600_000),
            ("mechanic", &MECHANIC_BANISH),
            (
                "cast_flags",
                &(CAST_FLAG_IGNORE_RESISTANCES | CAST_FLAG_ALWAYS_HIT),
            ),
        ],
        &[
            ("kind", &A_IMMUNITY),
            ("target", &T_TARGET_ENEMY),
            ("p_0", &HOLY),
            ("p_0_kind", &P_SCHOOL_MASK),
            ("p_1", &SOURCE_SCHOOL_IMMUNITY),
        ],
    );
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &CHARACTER.to_string(),
            &BANISH_LIKE.to_string(),
            &wolf.to_string(),
        ],
    );
    // Banish lands on the next 400 ms control batch.
    shard.assert_call("debug_advance_roll_batch", &["8"]);
    assert_eq!(auras(&shard, wolf, BANISH_LIKE).len(), 1);

    cast_area(&shard, FROST_TRAP_TRIGGER_LIKE);
    assert_eq!(
        self_triggers(&shard, wolf),
        1,
        "the banished unit holds the trigger"
    );
    shard.assert_call("debug_advance_roll_batch", &[ONE_TRIGGER_TICKS]);

    assert_eq!(
        triggered_stacks(&shard, wolf),
        None,
        "vmangos Aura::TriggerSpell skips a unit with UNIT_STATE_ISOLATED"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_unit_in_combat_inside_an_area_casts_no_trigger_that_is_only_cast_in_peace() {
    let (shard, wolf) = stage("ground-area-trigger-peaceful-only");
    insert_frost_trap_trigger_like(&shard, FROST_TRAP_TRIGGER_LIKE);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = {NOT_IN_COMBAT_ONLY_PEACEFUL} \
         WHERE spell_id = {AREA_TRIGGERED}"
    ));

    cast_area(&shard, FROST_TRAP_TRIGGER_LIKE);
    assert_eq!(self_triggers(&shard, wolf), 1);
    assert!(
        in_combat(&shard, wolf),
        "the harmful area puts the wolf in combat"
    );
    shard.assert_call("debug_advance_roll_batch", &[ONE_TRIGGER_TICKS]);

    assert_eq!(
        triggered_stacks(&shard, wolf),
        None,
        "vmangos Aura::TriggerSpell skips SPELL_ATTR_NOT_IN_COMBAT_ONLY_PEACEFUL in combat"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_area_at_its_target_position_lands_there_on_the_casters_map_only() {
    let (shard, _) = stage("ground-area-target-position");
    let (x, y, z) = position(&shard, CHARACTER);
    let map_id: u32 = number(
        &shard
            .query_rows(&format!(
                "SELECT map_id FROM game_world_entity WHERE guid = {CHARACTER}"
            ))
            .remove(0),
        "map_id",
    );
    insert_spell(
        &shard,
        HEATED_GROUND_LIKE,
        &[("duration_ms", &AREA_DURATION_MS)],
        &[
            ("kind", &A_PERIODIC_DAMAGE),
            ("target", &T_GROUND_AREA_AT_TARGET_POSITION),
            ("base_points", &TICK_DAMAGE),
            ("period_ms", &PERIOD_MS),
            ("radius_yd", &AREA_RADIUS_YD),
        ],
    );
    let place = |map_id: u32| {
        shard.assert_sql(&format!(
            "DELETE FROM game_spell_target_position WHERE spell_id = {HEATED_GROUND_LIKE}"
        ));
        shard.insert_row(
            "game_spell_target_position",
            &[
                ("spell_id", &HEATED_GROUND_LIKE),
                ("map_id", &map_id),
                ("x", &(x + 30.0)),
                ("y", &y),
                ("z", &z),
                ("orientation", &1.75f32),
            ],
        );
    };
    let area_x = |shard: &Standalone| -> f32 {
        let rows = shard.query_rows(&format!(
            "SELECT x FROM game_ground_area WHERE spell_id = {HEATED_GROUND_LIKE}"
        ));
        assert_eq!(rows.len(), 1, "one area: {rows:?}");
        number(&rows[0], "x")
    };

    place(map_id);
    cast_area(&shard, HEATED_GROUND_LIKE);
    assert!(
        (area_x(&shard) - (x + 30.0)).abs() < 0.01,
        "vmangos TARGET_LOCATION_DATABASE places the area at spell_target_position"
    );

    shard.assert_call("debug_advance_roll_batch", &[PAST_AREA_EXPIRY_TICKS]);
    place(map_id + 1);
    cast_area(&shard, HEATED_GROUND_LIKE);
    assert!(
        (area_x(&shard) - x).abs() < 0.01,
        "a position on another map is not used"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_teleport_spell_moves_its_target_to_the_stored_position_and_facing() {
    let (shard, _) = stage("teleport-units");
    let (x, y, z) = position(&shard, CHARACTER);
    let pose = |shard: &Standalone| {
        shard
            .query_rows(&format!(
                "SELECT map_id, x, orientation FROM game_world_entity WHERE guid = {CHARACTER}"
            ))
            .remove(0)
    };
    let before = pose(&shard);
    let map_id: u32 = number(&before, "map_id");
    insert_spell(
        &shard,
        TELEPORT_LIKE,
        &[("is_negative", &false)],
        &[("kind", &E_TELEPORT_UNITS), ("target", &T_SELF)],
    );
    let place = |map_id: u32| {
        shard.assert_sql(&format!(
            "DELETE FROM game_spell_target_position WHERE spell_id = {TELEPORT_LIKE}"
        ));
        shard.insert_row(
            "game_spell_target_position",
            &[
                ("spell_id", &TELEPORT_LIKE),
                ("map_id", &map_id),
                ("x", &(x + 30.0)),
                ("y", &y),
                ("z", &z),
                ("orientation", &1.75f32),
            ],
        );
    };

    place(map_id);
    cast_area(&shard, TELEPORT_LIKE);
    let after = pose(&shard);
    assert!(
        (number::<f32>(&after, "x") - (x + 30.0)).abs() < 0.01,
        "vmangos EffectTeleportUnits moves the unit to spell_target_position: {after:?}"
    );
    assert_eq!(number::<f32>(&after, "orientation"), 1.75);

    let other_map: u32 = OTHER_MAP.parse().unwrap();
    place(other_map);
    cast_area(&shard, TELEPORT_LIKE);
    assert_eq!(number::<u32>(&pose(&shard), "map_id"), other_map);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_flare_reveals_a_stealthed_unit_inside_and_keeps_it_from_stealthing_again() {
    let (shard, wolf) = stage("ground-area-flare");
    insert_spell(
        &shard,
        STEALTH_LIKE,
        &[
            ("is_negative", &false),
            ("dispel_type", &DISPEL_STEALTH),
            ("duration_ms", &0),
        ],
        &[("kind", &A_STEALTH), ("target", &T_SELF)],
    );
    insert_spell(
        &shard,
        FLARE_LIKE,
        &[
            ("duration_ms", &30_000),
            ("attributes_ex", &IMMUNITY_PURGES_EFFECT),
        ],
        &[
            ("kind", &A_FLAG),
            ("target", &T_GROUND_AREA),
            ("p_0", &i32::from(DISPEL_STEALTH)),
            ("p_0_kind", &P_FLAG),
            ("p_1", &AURA_DISPEL_IMMUNITY),
            ("radius_yd", &AREA_RADIUS_YD),
        ],
    );
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &CHARACTER.to_string(),
            &STEALTH_LIKE.to_string(),
            &CHARACTER.to_string(),
        ],
    );
    assert_eq!(auras(&shard, CHARACTER, STEALTH_LIKE).len(), 1);

    shard.assert_call(
        "debug_force_cast_at",
        &[
            &wolf.to_string(),
            &FLARE_LIKE.to_string(),
            &CHARACTER.to_string(),
        ],
    );

    assert_eq!(auras(&shard, CHARACTER, FLARE_LIKE).len(), 1);
    assert!(
        auras(&shard, CHARACTER, STEALTH_LIKE).is_empty(),
        "vmangos ApplySpellDispelImmunity removes the Stealth it makes the unit immune to"
    );
    refused(
        &shard,
        "debug_begin_cast",
        &[&CHARACTER.to_string(), &STEALTH_LIKE.to_string(), "0"],
        "dispel type",
    );
    assert!(auras(&shard, CHARACTER, STEALTH_LIKE).is_empty());
}

fn stage(name: &str) -> (Standalone, u64) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&CHARACTER.to_string(), &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .filter_map(|row| row["guid"].parse::<u64>().ok())
        .max()
        .expect("the spawned wolf must exist");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = false, level = 60, \
         health = {CHARACTER_HEALTH}, max_health = {CHARACTER_HEALTH} WHERE guid = {CHARACTER}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, level = 60, \
         health = {WOLF_HEALTH}, max_health = {WOLF_HEALTH} WHERE guid = {wolf}"
    ));
    hostile_factions(&shard, wolf);
    neutral_factions(&shard);
    insert_area_spell(
        &shard,
        CHANNELLED_AREA,
        AREA_DURATION_MS,
        CAST_FLAG_CHANNELED,
    );
    insert_area_spell(&shard, PLAIN_AREA, AREA_DURATION_MS, 0);
    insert_spell(
        &shard,
        TIMED_AREA,
        &[
            ("duration_ms", &AREA_DURATION_MS),
            ("cast_time_ms", &TIMED_CAST_MS),
            ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
        ],
        &[
            ("kind", &A_PERIODIC_DAMAGE),
            ("target", &T_GROUND_AREA_AT_CASTER),
            ("base_points", &TICK_DAMAGE),
            ("period_ms", &PERIOD_MS),
            ("radius_yd", &10.0),
        ],
    );
    insert_area_spell(
        &shard,
        SHORT_CHANNELLED_AREA,
        SHORT_DURATION_MS,
        CAST_FLAG_CHANNELED,
    );
    insert_spell(
        &shard,
        BLIZZARD_LIKE_AREA,
        &[
            ("duration_ms", &AREA_DURATION_MS),
            (
                "cast_flags",
                &(CAST_FLAG_IGNORE_RESISTANCES | CAST_FLAG_CHANNELED),
            ),
            ("range_yd", &BLIZZARD_RANGE_YD),
        ],
        &[
            ("kind", &A_PERIODIC_DAMAGE),
            ("target", &T_GROUND_AREA),
            ("base_points", &TICK_DAMAGE),
            ("period_ms", &PERIOD_MS),
            ("radius_yd", &AREA_RADIUS_YD),
        ],
    );
    insert_spell(
        &shard,
        LETHAL_STRIKE,
        &[],
        &[
            ("kind", &E_DAMAGE),
            ("target", &T_TARGET_ENEMY),
            ("base_points", &1_000_000),
        ],
    );
    (shard, wolf)
}

// The bare Standalone has no faction rows; these make the Character and the wolf enemies.
fn hostile_factions(shard: &Standalone, wolf: u64) {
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
    for (guid, faction) in [(CHARACTER, CHARACTER_FACTION), (wolf, WOLF_FACTION)] {
        set_faction(shard, guid, faction);
    }
}

fn neutral_factions(shard: &Standalone) {
    for id in [
        NEUTRAL_FACTION,
        NEUTRAL_REPUTATION_FACTION,
        HOSTILE_REPUTATION_FACTION,
    ] {
        shard.insert_row(
            "game_faction_template",
            &[
                ("id", &id),
                ("faction", &id),
                ("faction_group", &4),
                ("friend_group", &0),
                ("enemy_group", &0),
            ],
        );
    }
    for (faction_id, reputation_index, base_standing) in [
        (NEUTRAL_REPUTATION_FACTION, 40, 0),
        (HOSTILE_REPUTATION_FACTION, 41, HOSTILE_STANDING),
    ] {
        shard.insert_row(
            "game_faction",
            &[
                ("faction_id", &faction_id),
                ("reputation_index", &reputation_index),
                ("base_standing", &base_standing),
            ],
        );
    }
}

fn set_faction(shard: &Standalone, guid: u64, faction: u32) {
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {faction} WHERE guid = {guid}"
    ));
}

fn spawn_wolf(shard: &Standalone, offset: f32) -> u64 {
    let wolves = |shard: &Standalone| -> Vec<u64> {
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
            ))
            .iter()
            .map(|row| number(row, "guid"))
            .collect()
    };
    let before = wolves(shard);
    shard.assert_call(
        "debug_spawn_at_feet",
        &[
            &CHARACTER.to_string(),
            &TEST_WOLF_ENTRY.to_string(),
            &offset.to_string(),
        ],
    );
    let wolf = wolves(shard)
        .into_iter()
        .find(|guid| !before.contains(guid))
        .expect("the spawned wolf must exist");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, level = 60, \
         health = {WOLF_HEALTH}, max_health = {WOLF_HEALTH} WHERE guid = {wolf}"
    ));
    wolf
}

fn insert_area_spell(shard: &Standalone, spell_id: u32, duration_ms: u32, channel: u32) {
    let cast_flags = CAST_FLAG_IGNORE_RESISTANCES | channel;
    insert_spell(
        shard,
        spell_id,
        &[("duration_ms", &duration_ms), ("cast_flags", &cast_flags)],
        &[
            ("kind", &A_PERIODIC_DAMAGE),
            ("target", &T_GROUND_AREA_AT_CASTER),
            ("base_points", &TICK_DAMAGE),
            ("period_ms", &PERIOD_MS),
            ("radius_yd", &AREA_RADIUS_YD),
        ],
    );
}

// A zero range skips the range check, and without a speed a direct hit lands in its cast.
fn insert_spell(shard: &Standalone, spell_id: u32, spell: &[Field], effect: &[Field]) {
    let name = format!("Channelled ground area fixture {spell_id}");
    let mut spell_row: Vec<Field> = vec![
        ("spell_id", &spell_id),
        ("name", &name),
        ("school_mask", &FIRE),
        ("range_yd", &0),
        ("is_negative", &true),
        ("gcd_ms", &0),
        ("cooldown_ms", &0),
        ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
    ];
    spell_row.retain(|(column, _)| !spell.iter().any(|(given, _)| given == column));
    spell_row.extend_from_slice(spell);
    shard.insert_row("game_spell", &spell_row);
    let effect_id = packed_spell_effect_id(spell_id, 0);
    let mut effect_row: Vec<Field> = vec![("id", &effect_id), ("spell_id", &spell_id)];
    effect_row.extend_from_slice(effect);
    shard.insert_row("game_spell_effect", &effect_row);
}

// Two ranks of one chain, as two Blizzard ranks are: one name, 10 and 20 damage a tick.
fn insert_ranked_areas(shard: &Standalone) {
    let name = "Ground area rank fixture";
    for (spell_id, prev_spell, rank) in [(RANK_ONE_AREA, 0, 1), (RANK_TWO_AREA, RANK_ONE_AREA, 2)] {
        insert_spell(
            shard,
            spell_id,
            &[("duration_ms", &AREA_DURATION_MS), ("name", &name)],
            &[
                ("kind", &A_PERIODIC_DAMAGE),
                ("target", &T_GROUND_AREA_AT_CASTER),
                ("base_points", &(rank * TICK_DAMAGE)),
                ("period_ms", &PERIOD_MS),
                ("radius_yd", &AREA_RADIUS_YD),
            ],
        );
        shard.insert_row(
            "game_spell_chain",
            &[
                ("spell_id", &spell_id),
                ("prev_spell", &prev_spell),
                ("first_spell", &RANK_ONE_AREA),
                ("rank", &rank),
                ("req_spell", &0),
            ],
        );
    }
}

fn insert_effect(shard: &Standalone, spell_id: u32, effect_index: u8, effect: &[Field]) {
    let effect_id = packed_spell_effect_id(spell_id, effect_index);
    let mut effect_row: Vec<Field> = vec![
        ("id", &effect_id),
        ("spell_id", &spell_id),
        ("effect_index", &effect_index),
    ];
    effect_row.extend_from_slice(effect);
    shard.insert_row("game_spell_effect", &effect_row);
}

// Frost Trap Aura: a slow and a 2 s periodic trigger, here a stacking self buff.
fn insert_frost_trap_trigger_like(shard: &Standalone, spell_id: u32) {
    insert_spell(
        shard,
        spell_id,
        &[("duration_ms", &30_000)],
        &[
            ("kind", &A_MOD_SPEED),
            ("target", &T_GROUND_AREA),
            ("base_points", &-60),
            ("p_0", &SPEED_MOVE),
            ("p_0_kind", &P_SPEED_KIND),
            ("radius_yd", &AREA_RADIUS_YD),
        ],
    );
    insert_effect(
        shard,
        spell_id,
        1,
        &[
            ("kind", &A_PERIODIC_SELF_TRIGGER),
            ("target", &T_GROUND_AREA),
            ("period_ms", &TRIGGER_PERIOD_MS),
            ("trigger_spell", &AREA_TRIGGERED),
            ("radius_yd", &AREA_RADIUS_YD),
        ],
    );
    insert_spell(
        shard,
        AREA_TRIGGERED,
        &[
            ("is_negative", &false),
            ("max_stacks", &10u8),
            ("duration_ms", &600_000),
        ],
        &[
            ("kind", &A_MOD_STAT),
            ("target", &T_SELF),
            ("base_points", &1),
            ("p_0", &STAT_STA),
            ("p_0_kind", &P_STAT_ID),
        ],
    );
}

/// Gives the Character a Proc on trap activation that always adds a stack of TRAP_ACTIVATED.
fn insert_trap_activation_proc(shard: &Standalone) {
    insert_spell(
        shard,
        TRAP_ACTIVATION_PROC,
        &[
            ("is_negative", &false),
            ("duration_ms", &600_000),
            ("proc_flags", &ON_TRAP_ACTIVATION),
            ("proc_chance", &100u8),
        ],
        &[
            ("kind", &A_PROC_TRIGGER),
            ("target", &T_SELF),
            ("trigger_spell", &TRAP_ACTIVATED),
        ],
    );
    insert_spell(
        shard,
        TRAP_ACTIVATED,
        &[
            ("is_negative", &false),
            ("max_stacks", &10u8),
            ("duration_ms", &600_000),
        ],
        &[("kind", &A_INERT), ("target", &T_SELF)],
    );
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &CHARACTER.to_string(),
            &TRAP_ACTIVATION_PROC.to_string(),
            &CHARACTER.to_string(),
        ],
    );
    assert_eq!(auras(shard, CHARACTER, TRAP_ACTIVATION_PROC).len(), 1);
}

fn trap_activations(shard: &Standalone) -> u32 {
    shard
        .query_rows(&format!(
            "SELECT stacks FROM game_aura WHERE target_guid = {CHARACTER} \
             AND spell_id = {TRAP_ACTIVATED}"
        ))
        .first()
        .map_or(0, |row| number(row, "stacks"))
}

fn in_combat(shard: &Standalone, guid: u64) -> bool {
    let flags: u32 = number(
        &shard
            .query_rows(&format!(
                "SELECT unit_flags FROM game_world_entity WHERE guid = {guid}"
            ))
            .remove(0),
        "unit_flags",
    );
    flags & IN_COMBAT != 0
}

fn self_triggers(shard: &Standalone, unit: u64) -> usize {
    shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = {unit} \
             AND spell_id = {FROST_TRAP_TRIGGER_LIKE} AND eff_kind = {A_PERIODIC_SELF_TRIGGER}"
        ))
        .len()
}

fn trigger_casters(events: &[Row], unit: u64) -> Vec<u64> {
    events
        .iter()
        .filter(|row| {
            row["kind"] == SPELL_GO
                && number::<u32>(row, "spell_id") == AREA_TRIGGERED
                && number::<u64>(row, "target_guid") == unit
        })
        .map(|row| number(row, "caster_guid"))
        .collect()
}

#[test]
fn trigger_casts_distinguish_the_holder_from_the_area_caster() {
    let wolf = 42;
    let cast = |caster: u64, target: u64| {
        Row::from([
            ("kind".into(), SPELL_GO.into()),
            ("spell_id".into(), AREA_TRIGGERED.to_string()),
            ("target_guid".into(), target.to_string()),
            ("caster_guid".into(), caster.to_string()),
        ])
    };
    let events = [
        cast(wolf, wolf),
        cast(CHARACTER, wolf),
        cast(wolf, CHARACTER),
    ];
    assert_eq!(trigger_casters(&events, wolf), [wolf, CHARACTER]);
}

/// Aura::TriggerSpell keeps the area caster's credit without SPELL_ATTR_WEARER_CASTS_PROC_TRIGGER.
fn triggered_stacks(shard: &Standalone, unit: u64) -> Option<u32> {
    let rows = shard.query_rows(&format!(
        "SELECT stacks, caster_guid FROM game_aura WHERE target_guid = {unit} \
         AND spell_id = {AREA_TRIGGERED}"
    ));
    assert!(rows.len() <= 1, "one triggered Aura at most: {rows:?}");
    rows.first().map(|row| {
        assert_eq!(
            number::<u64>(row, "caster_guid"),
            CHARACTER,
            "the area caster gets credit"
        );
        number(row, "stacks")
    })
}

fn auras(shard: &Standalone, unit: u64, spell_id: u32) -> Vec<Row> {
    shard.query_rows(&format!(
        "SELECT id FROM game_aura WHERE target_guid = {unit} AND spell_id = {spell_id}"
    ))
}

/// The end of the unit's one Aura of the spell, in microseconds.
fn aura_end(shard: &Standalone, unit: u64, spell_id: u32) -> i64 {
    let rows = shard.query_rows(&format!(
        "SELECT expires_at FROM game_aura WHERE target_guid = {unit} AND spell_id = {spell_id}"
    ));
    assert_eq!(rows.len(), 1, "one Aura of {spell_id} on {unit}: {rows:?}");
    spacetimedb::Timestamp::parse_from_rfc3339(&rows[0]["expires_at"])
        .expect("an RFC 3339 expiry")
        .to_micros_since_unix_epoch()
}

fn slows(shard: &Standalone, unit: u64, spell_id: u32) -> usize {
    shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = {unit} AND spell_id = {spell_id} \
             AND eff_kind = {A_MOD_SPEED}"
        ))
        .len()
}

/// The amount of the Aura that the Character's area of one spell effect gives.
fn area_amount(shard: &Standalone, spell_id: u32, effect_index: u8) -> u32 {
    let effect_id = packed_spell_effect_id(spell_id, effect_index);
    let rows = shard.query_rows(&format!(
        "SELECT amount FROM game_ground_area WHERE effect_id = {effect_id}"
    ));
    assert_eq!(rows.len(), 1, "one area for effect {effect_id}: {rows:?}");
    number(&rows[0], "amount")
}

fn cast_area(shard: &Standalone, spell_id: u32) {
    cast_area_at(shard, spell_id, position(shard, CHARACTER));
}

fn cast_area_at(shard: &Standalone, spell_id: u32, (x, y, z): (f32, f32, f32)) {
    shard.assert_call(
        "debug_cast_spell_at",
        &[
            &CHARACTER.to_string(),
            &spell_id.to_string(),
            "0",
            &x.to_string(),
            &y.to_string(),
            &z.to_string(),
        ],
    );
}

// The tick finds units by their packed cell, so a move must update it with the position.
fn move_unit(shard: &Standalone, guid: u64, (x, y): (f32, f32)) {
    let (grid_x, grid_y) = grid_cell(x, y);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {x}, y = {y}, grid_x = {grid_x}, grid_y = {grid_y}, \
         cell = {} WHERE guid = {guid}",
        grid_cell_id(grid_x, grid_y)
    ));
}

// A same-map move by default; `map_id` sends the caster to that map instead.
fn teleport(shard: &Standalone, map_id: Option<&str>) {
    let row = shard
        .query_rows(&format!(
            "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {CHARACTER}"
        ))
        .remove(0);
    let (x, y, z) = (
        number::<f32>(&row, "x"),
        number::<f32>(&row, "y"),
        number::<f32>(&row, "z"),
    );
    shard.assert_call(
        "debug_teleport",
        &[
            &CHARACTER.to_string(),
            map_id.unwrap_or(&row["map_id"]),
            &(x + 3.0).to_string(),
            &y.to_string(),
            &z.to_string(),
            "0",
        ],
    );
}

fn begin_timed_cast(shard: &Standalone) {
    let (x, y, z) = position(shard, CHARACTER);
    shard.assert_call(
        "debug_cast_spell_at",
        &[
            &CHARACTER.to_string(),
            &TIMED_AREA.to_string(),
            "0",
            &x.to_string(),
            &y.to_string(),
            &z.to_string(),
        ],
    );
    assert_eq!(
        pending_casts(shard),
        1,
        "the timed cast must be in progress"
    );
}

fn pending_casts(shard: &Standalone) -> usize {
    shard
        .query_rows(&format!(
            "SELECT scheduled_id FROM game_pending_cast WHERE caster_guid = {CHARACTER}"
        ))
        .len()
}

fn step_forward(shard: &Standalone) {
    let (x, y, z) = position(shard, CHARACTER);
    let args = [
        actor(CHARACTER),
        START_FORWARD.to_string(),
        FORWARD.to_string(),
        (x + 3.0).to_string(),
        y.to_string(),
        z.to_string(),
        "0".to_string(),
        "10".to_string(),
    ];
    shard.assert_call(
        "gw_movement_update",
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    assert_eq!(position(shard, CHARACTER).0, x + 3.0, "the move must land");
}

/// Returns the id of the caster's one ground area, after checking its DynamicObject exists.
fn assert_area_placed(shard: &Standalone) -> u64 {
    let rows = areas(shard);
    assert_eq!(
        rows.len(),
        1,
        "the caster must hold one ground area: {rows:?}"
    );
    assert_eq!(
        dynamic_objects(shard).len(),
        1,
        "the ground area must show its DynamicObject"
    );
    number(&rows[0], "id")
}

fn assert_area_gone(shard: &Standalone) {
    assert!(areas(shard).is_empty(), "the ground area must end");
    assert!(
        dynamic_objects(shard).is_empty(),
        "the ground area's DynamicObject must go with it"
    );
}

fn areas(shard: &Standalone) -> Vec<Row> {
    shard.query_rows(&format!(
        "SELECT id, amount FROM game_ground_area WHERE caster_guid = {CHARACTER}"
    ))
}

fn dynamic_objects(shard: &Standalone) -> Vec<Row> {
    shard.query_rows(&format!(
        "SELECT guid FROM game_dynamic_object WHERE caster_guid = {CHARACTER}"
    ))
}

fn position(shard: &Standalone, guid: u64) -> (f32, f32, f32) {
    let row = shard
        .query_rows(&format!(
            "SELECT x, y, z FROM game_world_entity WHERE guid = {guid}"
        ))
        .remove(0);
    (number(&row, "x"), number(&row, "y"), number(&row, "z"))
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

fn is_dead(shard: &Standalone, guid: u64) -> bool {
    shard.query_rows(&format!(
        "SELECT dead FROM game_world_entity WHERE guid = {guid}"
    ))[0]["dead"]
        == "true"
}
