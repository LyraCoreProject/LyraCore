mod support;

use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, TEST_WOLF_ENTRY};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::item::weapon_subclass::{BOW, THROWN, WAND};
use lyracore_shared::spell::taxonomy::{
    A_ABSORB, A_INERT, CAST_FLAG_ALWAYS_HIT, CAST_FLAG_CANNOT_CRIT, CAST_FLAG_RANGED_AUTO_REPEAT,
    E_WEAPON_STRIKE, P_NONE, P_SCHOOL_MASK, T_SELF, T_TARGET_ENEMY,
};
use support::{actor, event_rows, fence_subscription, subscribe_with_fence, Row, Standalone};

const PLAYER: u64 = 1;
const PLAYER_HEALTH: u32 = 10_000;
const WOLF_HEALTH: u32 = 100_000;
const WOLF_LEVEL: u32 = 63;
const AUTO_SHOT: u32 = 75;
// Spell.dbc AttributesEx2 of Auto Shot: SPELL_ATTR_EX2_AUTO_REPEAT.
const AUTO_SHOT_ATTRIBUTES_EX_2: u32 = 0x20;
const SHOOT: u32 = 5019;
const RANGED_SLOT: u8 = 17;
const ARCANE: u32 = 0x40;
const ARCANE_SCHOOL: u8 = 6;
const PHYSICAL: u32 = 0x01;
// vmangos SpellDamageClass: Shoot is magic, Auto Shot is ranged.
const DAMAGE_CLASS_MAGIC: u8 = 1;
const DAMAGE_CLASS_RANGED: u8 = 3;
const DAMAGE_LOG_EVENTS: &str =
    "SELECT * FROM game_spell_cast_event_live WHERE caster_guid = 1 AND is_proc_log = true";
// The attack table's Normal outcome: past every band of a level 1 shooter against a level 63 wolf.
const NORMAL_TABLE_ROLL: u32 = 9_999;
// Below the wolf's partial block chance, and above it.
const BLOCKING_ROLL: u32 = 0;
const NOT_BLOCKING_ROLL: u32 = 9_999;
// First Target stream draw of state 6: an integer resist roll of 0, which resists three quarters.
const RESIST_SEED_STATE: u32 = 6;
const SHOT_TICKS: &str = "4";
const START_FORWARD: u32 = lyracore_shared::opcodes::movement::MSG_MOVE_START_FORWARD;
const IN_COMBAT: u32 = lyracore_shared::constants::unit_flags::IN_COMBAT;
// 20 ticks of 50 ms pass the longest flight in these tests.
const FLIGHT_TICKS: &str = "20";
// Throw's Spell.dbc Speed carries it the 15 yards in 750 ms.
const THROW_SPEED_YPS: f32 = 20.0;
const BEFORE_THROW_LANDS_TICKS: &str = "14";
const PAST_THROW_LANDING_TICKS: &str = "2";
// Speeds unlike Auto Shot's 40 and Shoot's 20, so only the Spell row can give these 15 yd flights.
const AUTO_SHOT_ROW_SPEED: (u32, &str) = (30, "500");
const SHOOT_ROW_SPEED: (u32, &str) = (25, "600");
const SHOT_EVENTS: &str = "SELECT * FROM game_combat_event_live WHERE attacker_guid = 1";
const STRIKE: u32 = 5_121_201;
const LIGHT_ARROWS: u32 = 5_121_204;
const HEAVY_ARROWS: u32 = 5_121_205;
const BULLETS: u32 = 5_121_206;
const PROC_WATCH: u32 = 5_121_202;
const ABSORB_SHIELD: u32 = 5_121_203;
const SHIELD_POINTS: i32 = 100_000;
// Spell.dbc Attributes of Throw; 0x02 marks the ranged slot.
const STRIKE_ATTRIBUTES: u32 = 0x0041_0012;
const INVTYPE_THROWN: u8 = 25;
const THROWN_STACK: u32 = 20;
const WATCH_CHARGES: u8 = 3;
// Sixteen 50 ms ticks cover the attacker's next 800 ms victim proc update.
const VICTIM_PROC_TICKS: &str = "16";
const DURATION_MS: u32 = 600_000;
// vmangos SpellDefines.h ProcFlags and ProcFlagsEx. Spell::prepareDataForTriggerSystem gives an
// auto-repeat ranged spell the ranged hit, and any other ranged spell, such as Throw, the ability.
const TAKEN_RANGED_HIT: u32 = 0x80;
const TAKEN_RANGED_ABILITY: u32 = 0x200;
const PROC_EX_MISS: u32 = 0x4;
const PROC_EX_BLOCK: u32 = 0x40;
const PROC_EX_ABSORB: u32 = 0x400;
// First Target draws of state 32: a resist roll of 1, which resists three quarters, then a dither
// that rounds the resisted amount of a one-damage shot up to the whole shot.
const FULL_RESIST_SEED_STATE: u32 = 32;
// A cast ranged strike draws the Caster stream: its hit roll, the effect points, then the block.
// Splitmix states whose draws 2 to 5 each fall under 200 basis points, below the wolf's 500 block
// chance, and whose draws 1 to 5 each fall over 1000, above it.
const BLOCKING_CASTER_STATE: u64 = 12_934_727;
const CLEAR_CASTER_STATE: u64 = 4;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_landed_auto_shot_is_partly_blocked_by_a_facing_creature_and_reports_it() {
    let mut standalone = Standalone::start("ranged-impact-auto-shot-block");
    let wolf = stage(&mut standalone);
    insert_shot_spell(&standalone, AUTO_SHOT, PHYSICAL, DAMAGE_CLASS_RANGED);
    equip_ranged(&standalone, THROWN, 0);
    aim(&standalone, wolf, AUTO_SHOT);
    let events = subscribe_with_fence(&standalone, &[DAMAGE_LOG_EVENTS]);

    shoot(&standalone, &[NORMAL_TABLE_ROLL, 0, BLOCKING_ROLL]);
    shoot(&standalone, &[NORMAL_TABLE_ROLL, 0, NOT_BLOCKING_ROLL]);
    fence_subscription(&standalone, &events);

    let logs = event_rows(&events, "game_spell_cast_event_live");
    assert_eq!(logs.len(), 2, "each landed shot logs its damage: {logs:?}");
    let (blocked, unblocked) = (&logs[0], &logs[1]);
    assert_eq!(unblocked["blocked_amount"], "0");
    assert!(number(blocked, "blocked_amount") > 0, "{blocked:?}");
    assert_eq!(
        number(blocked, "damage") + number(blocked, "blocked_amount"),
        number(unblocked, "damage"),
        "the same shot loses exactly the blocked amount"
    );
    assert_eq!(
        health(&standalone, wolf),
        WOLF_HEALTH - number(blocked, "damage") - number(unblocked, "damage")
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_wand_shot_is_never_partly_blocked() {
    let mut standalone = Standalone::start("ranged-impact-wand-no-block");
    let wolf = stage(&mut standalone);
    insert_shot_spell(&standalone, SHOOT, ARCANE, DAMAGE_CLASS_MAGIC);
    equip_ranged(&standalone, WAND, 0);
    aim(&standalone, wolf, SHOOT);
    let events = subscribe_with_fence(&standalone, &[DAMAGE_LOG_EVENTS]);

    shoot(&standalone, &[NORMAL_TABLE_ROLL, 0, BLOCKING_ROLL]);
    fence_subscription(&standalone, &events);

    let logs = event_rows(&events, "game_spell_cast_event_live");
    assert_eq!(logs.len(), 1, "{logs:?}");
    assert!(number(&logs[0], "damage") > 0);
    assert_eq!(logs[0]["blocked_amount"], "0");
    assert_eq!(
        standalone
            .query_rows(
                "SELECT * FROM game_conformance_scripted_swing_draw WHERE character_guid = 1"
            )
            .len(),
        1,
        "the wand draws its table and weapon rolls and leaves the block draw alone"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_partly_resisted_wand_shot_reports_the_resisted_amount() {
    let mut standalone = Standalone::start("ranged-impact-wand-resist");
    let wolf = stage(&mut standalone);
    insert_shot_spell(&standalone, SHOOT, ARCANE, DAMAGE_CLASS_MAGIC);
    equip_ranged(&standalone, WAND, ARCANE_SCHOOL);
    aim(&standalone, wolf, SHOOT);
    standalone.insert_row(
        "game_conformance_spell_random",
        &[
            ("character_guid", &PLAYER),
            ("target_guid", &wolf),
            ("state", &RESIST_SEED_STATE),
        ],
    );
    let events = subscribe_with_fence(&standalone, &[DAMAGE_LOG_EVENTS]);

    shoot(&standalone, &[NORMAL_TABLE_ROLL, 0]);
    fence_subscription(&standalone, &events);

    let logs = event_rows(&events, "game_spell_cast_event_live");
    assert_eq!(logs.len(), 1, "{logs:?}");
    let (damage, resisted) = (number(&logs[0], "damage"), number(&logs[0], "resisted"));
    assert!(
        resisted > damage,
        "a roll of 0 resists three quarters of the shot: {logs:?}"
    );
    assert_eq!(logs[0]["blocked_amount"], "0");
    assert_eq!(health(&standalone, wolf), WOLF_HEALTH - damage);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_fully_resisted_wand_shot_keeps_the_victims_default_proc_charge() {
    let mut standalone = Standalone::start("ranged-impact-wand-full-resist");
    let wolf = stage(&mut standalone);
    insert_shot_spell(&standalone, SHOOT, ARCANE, DAMAGE_CLASS_MAGIC);
    equip_ranged(&standalone, WAND, ARCANE_SCHOOL);
    standalone.assert_sql(&format!(
        "UPDATE game_item_template SET damage_min = 1.0, damage_max = 1.0 \
         WHERE entry = {FIXTURE_BLADE}"
    ));
    aim(&standalone, wolf, SHOOT);
    stage_proc_watch(&standalone, wolf, TAKEN_RANGED_HIT, None);
    standalone.insert_row(
        "game_conformance_spell_random",
        &[
            ("character_guid", &PLAYER),
            ("target_guid", &wolf),
            ("state", &FULL_RESIST_SEED_STATE),
        ],
    );
    let events = subscribe_with_fence(&standalone, &[DAMAGE_LOG_EVENTS]);

    shoot(&standalone, &[NORMAL_TABLE_ROLL, 0]);
    fence_subscription(&standalone, &events);

    let logs = event_rows(&events, "game_spell_cast_event_live");
    assert_eq!(logs.len(), 1, "{logs:?}");
    assert_eq!(logs[0]["damage"], "0", "the resist takes the whole shot");
    assert!(number(&logs[0], "resisted") > 0, "{logs:?}");
    assert_eq!(health(&standalone, wolf), WOLF_HEALTH);
    assert_eq!(
        watch_charges(&standalone, wolf),
        Some(WATCH_CHARGES),
        "a fully resisted spell is inactive despite its normal hit result"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_cast_ranged_strike_is_partly_blocked_by_a_facing_creature_and_reports_it() {
    let mut standalone = Standalone::start("ranged-impact-strike-block");
    let wolf = stage(&mut standalone);
    stage_strike(&standalone, 40);
    face_each_other(&standalone, wolf);
    seed_caster(&standalone, wolf, BLOCKING_CASTER_STATE);
    let events = subscribe_with_fence(&standalone, &[DAMAGE_LOG_EVENTS]);

    throw(&standalone, wolf);
    standalone.assert_sql(&format!(
        "UPDATE game_conformance_spell_random SET state = {CLEAR_CASTER_STATE} \
         WHERE character_guid = {PLAYER}"
    ));
    throw(&standalone, wolf);
    fence_subscription(&standalone, &events);

    let logs = event_rows(&events, "game_spell_cast_event_live");
    assert_eq!(
        logs.len(),
        2,
        "each landed strike logs its damage: {logs:?}"
    );
    let (blocked, unblocked) = (&logs[0], &logs[1]);
    assert_eq!(unblocked["blocked_amount"], "0");
    assert!(number(blocked, "blocked_amount") > 0, "{blocked:?}");
    assert!(number(blocked, "damage") > 0, "{blocked:?}");
    assert_eq!(
        number(blocked, "damage") + number(blocked, "blocked_amount"),
        number(unblocked, "damage"),
        "the same strike loses exactly the blocked amount"
    );
    assert_eq!(
        health(&standalone, wolf),
        WOLF_HEALTH - number(blocked, "damage") - number(unblocked, "damage")
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_cast_ranged_strike_lands_when_its_own_speed_carries_it_to_the_target() {
    let mut standalone = Standalone::start("ranged-impact-strike-travel");
    let wolf = stage(&mut standalone);
    stage_strike(&standalone, 40);
    face_each_other(&standalone, wolf);
    seed_caster(&standalone, wolf, CLEAR_CASTER_STATE);

    standalone.assert_call(
        "debug_cast_at",
        &[&PLAYER.to_string(), &STRIKE.to_string(), &wolf.to_string()],
    );
    let retaliation = || {
        standalone.query_rows(&format!(
            "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {wolf}"
        ))
    };
    assert!(
        retaliation().is_empty(),
        "the thrown strike has not arrived"
    );
    standalone.assert_call("debug_advance_roll_batch", &[BEFORE_THROW_LANDS_TICKS]);
    assert_eq!(
        health(&standalone, wolf),
        WOLF_HEALTH,
        "the strike is still in flight after 700 ms"
    );
    standalone.assert_call("debug_advance_roll_batch", &[PAST_THROW_LANDING_TICKS]);
    assert!(health(&standalone, wolf) < WOLF_HEALTH, "the strike lands");
    assert_eq!(retaliation()[0]["target_guid"], PLAYER.to_string());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_auto_shot_flies_at_the_speed_of_its_spell_row() {
    let mut standalone = Standalone::start("ranged-impact-auto-shot-speed");
    let wolf = stage(&mut standalone);
    insert_shot_spell(&standalone, AUTO_SHOT, PHYSICAL, DAMAGE_CLASS_RANGED);
    equip_ranged(&standalone, THROWN, 0);
    assert_shot_flight(&standalone, wolf, AUTO_SHOT, AUTO_SHOT_ROW_SPEED);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_wand_shot_flies_at_the_speed_of_its_spell_row() {
    let mut standalone = Standalone::start("ranged-impact-wand-speed");
    let wolf = stage(&mut standalone);
    insert_shot_spell(&standalone, SHOOT, ARCANE, DAMAGE_CLASS_MAGIC);
    equip_ranged(&standalone, WAND, 0);
    assert_shot_flight(&standalone, wolf, SHOOT, SHOOT_ROW_SPEED);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_wand_auto_shot_ends_on_the_tick_after_the_shooter_starts_moving_between_shots() {
    let mut standalone = Standalone::start("ranged-impact-wand-moving");
    let wolf = stage(&mut standalone);
    insert_shot_spell(&standalone, SHOOT, ARCANE, DAMAGE_CLASS_MAGIC);
    equip_ranged(&standalone, WAND, 0);
    aim(&standalone, wolf, SHOOT);
    shoot(&standalone, &[NORMAL_TABLE_ROLL, 0, NOT_BLOCKING_ROLL]);
    assert!(
        auto_repeating(&standalone),
        "the 100 s wand waits for its next shot"
    );

    let rows = standalone.query_rows("SELECT x, y, z FROM game_world_entity WHERE guid = 1");
    let [x, y, z] = ["x", "y", "z"].map(|axis| rows[0][axis].parse::<f32>().unwrap());
    standalone.assert_call(
        "gw_movement_update",
        &[
            &actor("1"),
            &START_FORWARD.to_string(),
            "[1,0,0,0]",
            &(x - 0.5).to_string(),
            &y.to_string(),
            &z.to_string(),
            &std::f32::consts::PI.to_string(),
            "10",
        ],
    );
    standalone.assert_call("debug_advance_roll_batch", &["2"]);
    assert!(
        !auto_repeating(&standalone),
        "vmangos interrupts a wand as soon as its shooter moves"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn unequipping_the_ranged_weapon_between_shots_ends_auto_shot_on_the_next_tick() {
    let mut standalone = Standalone::start("ranged-impact-unequip");
    let wolf = stage(&mut standalone);
    insert_shot_spell(&standalone, AUTO_SHOT, PHYSICAL, DAMAGE_CLASS_RANGED);
    equip_ranged(&standalone, THROWN, 0);
    aim(&standalone, wolf, AUTO_SHOT);
    shoot(&standalone, &[NORMAL_TABLE_ROLL, 0, NOT_BLOCKING_ROLL]);
    assert!(
        auto_repeating(&standalone),
        "the 100 s thrown weapon waits for its next shot"
    );
    let unit_flags: u32 = standalone
        .query_rows("SELECT unit_flags FROM game_world_entity WHERE guid = 1")[0]["unit_flags"]
        .parse()
        .unwrap();
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {} WHERE guid = {PLAYER}",
        unit_flags & !IN_COMBAT
    ));

    // Out of combat the unequip restarts no swing clock, so only the weapon change wakes the shot.
    standalone.assert_call("debug_unequip_item", &["1", &RANGED_SLOT.to_string()]);
    standalone.assert_call("debug_advance_roll_batch", &["2"]);
    assert!(
        !auto_repeating(&standalone),
        "Auto Shot ends once no ranged weapon is equipped"
    );
}

fn auto_repeating(standalone: &Standalone) -> bool {
    !standalone
        .query_rows("SELECT attacker_guid FROM game_melee_attack WHERE attacker_guid = 1")
        .is_empty()
}

fn assert_shot_flight(
    standalone: &Standalone,
    wolf: u64,
    spell_id: u32,
    (speed_yps, flight_ms): (u32, &str),
) {
    standalone.assert_sql(&format!(
        "UPDATE game_spell SET speed_yps = {speed_yps} WHERE spell_id = {spell_id}"
    ));
    aim(standalone, wolf, spell_id);
    let events = subscribe_with_fence(standalone, &[SHOT_EVENTS]);

    shoot(standalone, &[NORMAL_TABLE_ROLL, 0, NOT_BLOCKING_ROLL]);
    fence_subscription(standalone, &events);

    let shots: Vec<_> = event_rows(&events, "game_combat_event_live")
        .into_iter()
        .filter(|row| row["ranged_spell_id"] == spell_id.to_string())
        .collect();
    assert_eq!(shots.len(), 1, "{shots:?}");
    assert_eq!(shots[0]["impact_delay_ms"], flight_ms, "{shots:?}");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_fully_blocked_cast_ranged_strike_fires_the_victims_block_proc() {
    assert_full_block_charges("ranged-impact-strike-full-block", Some(PROC_EX_BLOCK));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_fully_blocked_cast_ranged_strike_keeps_the_default_proc_charge() {
    assert_full_block_charges("ranged-impact-strike-default-proc", None);
}

fn assert_full_block_charges(name: &str, proc_ex: Option<u32>) {
    let mut standalone = Standalone::start(name);
    let wolf = stage(&mut standalone);
    stage_strike(&standalone, 5);
    face_each_other(&standalone, wolf);
    stage_proc_watch(&standalone, wolf, TAKEN_RANGED_ABILITY, proc_ex);
    seed_caster(&standalone, wolf, BLOCKING_CASTER_STATE);
    let events = subscribe_with_fence(&standalone, &[DAMAGE_LOG_EVENTS]);
    assert_eq!(watch_charges(&standalone, wolf), Some(WATCH_CHARGES));

    throw(&standalone, wolf);
    fence_subscription(&standalone, &events);

    let logs = event_rows(&events, "game_spell_cast_event_live");
    assert_eq!(logs.len(), 1, "{logs:?}");
    assert_eq!(logs[0]["damage"], "0", "the wolf blocks the whole strike");
    assert!(number(&logs[0], "blocked_amount") > 0, "{logs:?}");
    assert_eq!(health(&standalone, wolf), WOLF_HEALTH);
    standalone.assert_call("debug_advance_roll_batch", &[VICTIM_PROC_TICKS]);
    assert_eq!(
        watch_charges(&standalone, wolf),
        Some(WATCH_CHARGES - u8::from(proc_ex == Some(PROC_EX_BLOCK))),
        "only the explicit block proc spends a charge without damage"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_cast_ranged_strike_that_an_absorb_takes_whole_fires_the_victims_absorb_proc() {
    let mut standalone = Standalone::start("ranged-impact-strike-absorb");
    let wolf = stage(&mut standalone);
    stage_strike(&standalone, 40);
    face_each_other(&standalone, wolf);
    stage_absorb_shield(&standalone, wolf);
    stage_proc_watch(
        &standalone,
        wolf,
        TAKEN_RANGED_ABILITY,
        Some(PROC_EX_ABSORB),
    );
    seed_caster(&standalone, wolf, CLEAR_CASTER_STATE);

    throw(&standalone, wolf);

    assert_eq!(
        health(&standalone, wolf),
        WOLF_HEALTH,
        "the shield takes it all"
    );
    standalone.assert_call("debug_advance_roll_batch", &[VICTIM_PROC_TICKS]);
    assert_eq!(
        watch_charges(&standalone, wolf),
        Some(WATCH_CHARGES - 1),
        "vmangos raises PROC_EX_ABSORB for a ranged hit an absorb takes"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_auto_shot_spares_a_creature_that_becomes_immune_while_it_flies() {
    let mut standalone = Standalone::start("ranged-impact-immune-in-flight");
    let wolf = stage(&mut standalone);
    insert_shot_spell(&standalone, AUTO_SHOT, PHYSICAL, DAMAGE_CLASS_RANGED);
    // 15 yards at 30 yards a second: the shot is still in flight after the launch ticks.
    standalone.assert_sql(&format!(
        "UPDATE game_spell SET speed_yps = {} WHERE spell_id = {AUTO_SHOT}",
        AUTO_SHOT_ROW_SPEED.0
    ));
    equip_ranged(&standalone, THROWN, 0);
    aim(&standalone, wolf, AUTO_SHOT);

    launch(&standalone, &[NORMAL_TABLE_ROLL, 0, NOT_BLOCKING_ROLL]);
    assert_eq!(
        standalone
            .query_rows("SELECT scheduled_id FROM game_ranged_impact_schedule")
            .len(),
        1,
        "the shot is in flight"
    );
    standalone.assert_sql(&format!(
        "UPDATE game_creature_template SET school_immune_mask = {PHYSICAL} \
         WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    standalone.assert_call("debug_advance_roll_batch", &[FLIGHT_TICKS]);

    assert!(standalone
        .query_rows("SELECT scheduled_id FROM game_ranged_impact_schedule")
        .is_empty());
    assert_eq!(
        health(&standalone, wolf),
        WOLF_HEALTH,
        "vmangos DoAllEffectOnTarget rechecks a travelling spell's immunity when it lands"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_missed_auto_shot_fires_the_victims_miss_proc() {
    let mut standalone = Standalone::start("ranged-impact-auto-shot-miss");
    let wolf = stage(&mut standalone);
    insert_shot_spell(&standalone, AUTO_SHOT, PHYSICAL, DAMAGE_CLASS_RANGED);
    equip_ranged(&standalone, THROWN, 0);
    aim(&standalone, wolf, AUTO_SHOT);
    stage_proc_watch(&standalone, wolf, TAKEN_RANGED_HIT, Some(PROC_EX_MISS));

    shoot(&standalone, &[0, 0]);

    assert_eq!(
        watch_charges(&standalone, wolf),
        Some(WATCH_CHARGES - 1),
        "vmangos raises PROC_EX_MISS on the victim for a missed ranged hit"
    );
    assert_eq!(health(&standalone, wolf), WOLF_HEALTH);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_chosen_arrows_damage_per_second_joins_the_sheet_an_auto_shot_and_a_ranged_strike() {
    let mut standalone = Standalone::start("ranged-impact-ammunition-damage");
    let wolf = stage(&mut standalone);
    insert_shot_spell(&standalone, AUTO_SHOT, PHYSICAL, DAMAGE_CLASS_RANGED);
    insert_strike_spell(&standalone);
    equip_ranged(&standalone, BOW, 0);
    // Over a 10 s delay, projectiles of 1 to 2 and 17 to 18 damage add 15 and 175.
    standalone.assert_sql(&format!(
        "UPDATE game_item_template SET delay_ms = 10000 WHERE entry = {FIXTURE_BLADE}"
    ));
    insert_projectile(&standalone, LIGHT_ARROWS, 2, (1.0, 2.0));
    insert_projectile(&standalone, HEAVY_ARROWS, 2, (17.0, 18.0));
    insert_projectile(&standalone, BULLETS, 3, (17.0, 18.0));
    for arrows in [LIGHT_ARROWS, HEAVY_ARROWS] {
        standalone.assert_call("debug_grant_item", &["1", &arrows.to_string(), "20"]);
    }
    let choose = |ammo: u32| {
        standalone.assert_call("debug_set_ammo", &["1", &ammo.to_string()]);
        sheet_ranged_damage(&standalone)
    };
    let unloaded = choose(0);
    let bullets = choose(BULLETS);
    assert_eq!(bullets, unloaded, "a bow does not fire bullets");

    aim(&standalone, wolf, AUTO_SHOT);
    let mut fired = Vec::new();
    for (arrows, added) in [(LIGHT_ARROWS, 15.0), (HEAVY_ARROWS, 175.0)] {
        let sheet = choose(arrows);
        for (loaded, empty) in [(sheet.0, unloaded.0), (sheet.1, unloaded.1)] {
            assert!(
                (loaded - empty - added).abs() < 0.001,
                "the owner's ranged damage includes the arrows: {unloaded:?} {sheet:?}"
            );
        }
        let shot = health_lost(&standalone, wolf, || {
            shoot(&standalone, &[NORMAL_TABLE_ROLL, 0, NOT_BLOCKING_ROLL])
        });
        // The bow's damage has no spread, so a hit deals the whole of the shown minimum.
        assert_eq!(shot, sheet.0 as u32);
        fired.push((arrows, shot));
    }
    assert_eq!(fired[1].1 - fired[0].1, 160);

    seed_caster(&standalone, wolf, CLEAR_CASTER_STATE);
    for (arrows, shot) in fired {
        choose(arrows);
        standalone.assert_sql(&format!(
            "UPDATE game_conformance_spell_random SET state = {CLEAR_CASTER_STATE} \
             WHERE character_guid = {PLAYER}"
        ));
        let strike = health_lost(&standalone, wolf, || throw(&standalone, wolf));
        assert_eq!(strike, shot, "a ranged weapon strike takes the same arrows");
    }
}

fn health_lost(standalone: &Standalone, wolf: u64, hit: impl FnOnce()) -> u32 {
    let before = health(standalone, wolf);
    hit();
    before - health(standalone, wolf)
}

fn insert_projectile(standalone: &Standalone, entry: u32, subclass: u8, damage: (f32, f32)) {
    standalone.insert_row(
        "game_item_template",
        &[
            ("entry", &entry),
            ("name", &"Fixture projectile"),
            ("class", &6u8),
            ("subclass", &subclass),
            ("inventory_type", &24u8),
            ("max_stack", &200u32),
            ("damage_min", &damage.0),
            ("damage_max", &damage.1),
        ],
    );
}

// UNIT_FIELD_MINRANGEDDAMAGE and MAXRANGEDDAMAGE as the owner receives them.
fn sheet_ranged_damage(standalone: &Standalone) -> (f32, f32) {
    let rows = standalone.query_rows(&format!(
        "SELECT sheet_ranged_dmg_min, sheet_ranged_dmg_min_fraction, sheet_ranged_dmg_max, \
         sheet_ranged_dmg_max_fraction FROM game_world_entity WHERE guid = {PLAYER}"
    ));
    let column = |name: &str| rows[0][name].parse::<f32>().unwrap();
    (
        column("sheet_ranged_dmg_min") + column("sheet_ranged_dmg_min_fraction"),
        column("sheet_ranged_dmg_max") + column("sheet_ranged_dmg_max_fraction"),
    )
}

fn number(row: &Row, column: &str) -> u32 {
    row[column].parse().unwrap()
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
        "UPDATE game_world_entity SET simulation_indexed = false, armor = 0, level = {WOLF_LEVEL}, \
         health = {WOLF_HEALTH}, max_health = {WOLF_HEALTH} WHERE guid = {wolf}"
    ));
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET health = {PLAYER_HEALTH}, max_health = {PLAYER_HEALTH} \
         WHERE guid = {PLAYER}"
    ));
    standalone.insert_row(
        "game_conformance_swing_random",
        &[("character_guid", &PLAYER), ("state", &1)],
    );
    standalone.assert_call("debug_equip_weapon", &["1", &FIXTURE_BLADE.to_string()]);
    wolf
}

fn insert_shot_spell(standalone: &Standalone, spell_id: u32, school_mask: u32, damage_class: u8) {
    standalone.assert_sql(&format!(
        "DELETE FROM game_spell WHERE spell_id = {spell_id}"
    ));
    standalone.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &format!("Ranged impact fixture {spell_id}")),
            ("school_mask", &school_mask),
            ("damage_class", &damage_class),
            ("cast_flags", &CAST_FLAG_RANGED_AUTO_REPEAT),
            (
                "attributes_ex_2",
                &if spell_id == AUTO_SHOT {
                    AUTO_SHOT_ATTRIBUTES_EX_2
                } else {
                    0
                },
            ),
        ],
    );
}

fn equip_ranged(standalone: &Standalone, subclass: u8, damage_school: u8) {
    standalone.assert_sql(&format!(
        "UPDATE game_item_template SET subclass = {subclass}, damage_school = {damage_school}, \
         damage_min = 40.0, damage_max = 40.0, delay_ms = 100000 WHERE entry = {FIXTURE_BLADE}"
    ));
    standalone.assert_sql(&format!(
        "UPDATE game_item_instance SET slot = {RANGED_SLOT} \
         WHERE owner_guid = {PLAYER} AND entry = {FIXTURE_BLADE}"
    ));
}

fn aim(standalone: &Standalone, wolf: u64, spell_id: u32) {
    standalone.assert_call("debug_engage", &["1", &wolf.to_string()]);
    standalone.assert_sql(&format!(
        "UPDATE game_melee_attack SET ranged_spell_id = {spell_id}, swing_check_ms = 0 WHERE attacker_guid = {PLAYER}"
    ));
    face_each_other(standalone, wolf);
}

// The shooter stands 15 yards east of the wolf, and both face each other.
fn face_each_other(standalone: &Standalone, wolf: u64) {
    let wolf_row = standalone.query_rows(&format!(
        "SELECT x, y FROM game_world_entity WHERE guid = {wolf}"
    ));
    let wolf_x: f32 = wolf_row[0]["x"].parse().unwrap();
    let wolf_y: f32 = wolf_row[0]["y"].parse().unwrap();
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET orientation = 0 WHERE guid = {wolf}"
    ));
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {}, y = {wolf_y}, orientation = {} WHERE guid = {PLAYER}",
        wolf_x + 15.0,
        std::f32::consts::PI
    ));
}

// Fires one shot from scripted swing draws (table, weapon, partial block) and lets it land.
fn shoot(standalone: &Standalone, draws: &[u32]) {
    launch(standalone, draws);
    standalone.assert_call("debug_advance_roll_batch", &[FLIGHT_TICKS]);
}

// Fires one shot from scripted swing draws and stops while it is in flight.
fn launch(standalone: &Standalone, draws: &[u32]) {
    let draws = format!(
        "[{}]",
        draws
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    );
    standalone.assert_call("debug_script_swing_draws", &[&PLAYER.to_string(), &draws]);
    standalone.force_melee_swing(1);
    standalone.assert_call("debug_advance_roll_batch", &[SHOT_TICKS]);
}

fn stage_strike(standalone: &Standalone, weapon_damage: u32) {
    insert_strike_spell(standalone);
    standalone.assert_sql(&format!(
        "UPDATE game_item_template SET subclass = {THROWN}, inventory_type = {INVTYPE_THROWN}, \
         max_stack = 200, damage_min = {weapon_damage}.0, damage_max = {weapon_damage}.0 \
         WHERE entry = {FIXTURE_BLADE}"
    ));
    standalone.assert_sql(&format!(
        "UPDATE game_item_instance SET slot = {RANGED_SLOT}, stack_count = {THROWN_STACK} \
         WHERE owner_guid = {PLAYER} AND entry = {FIXTURE_BLADE}"
    ));
}

fn insert_strike_spell(standalone: &Standalone) {
    standalone.insert_row(
        "game_spell",
        &[
            ("spell_id", &STRIKE),
            ("name", &"Ranged strike fixture"),
            ("range_yd", &30),
            ("speed_yps", &THROW_SPEED_YPS),
            ("school_mask", &PHYSICAL),
            ("attributes", &STRIKE_ATTRIBUTES),
            ("damage_class", &DAMAGE_CLASS_RANGED),
            (
                "cast_flags",
                &(CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CANNOT_CRIT),
            ),
            ("is_negative", &true),
        ],
    );
    standalone.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(STRIKE, 0)),
            ("spell_id", &STRIKE),
            ("kind", &E_WEAPON_STRIKE),
            ("base_points", &0),
            ("target", &T_TARGET_ENEMY),
            ("p_0", &100),
            ("p_0_kind", &255),
        ],
    );
}

// A Charged Aura on the wolf that spends a charge on a ranged hit of `proc_flags` it takes;
// without a proc_ex the default applies.
fn stage_proc_watch(standalone: &Standalone, wolf: u64, proc_flags: u32, proc_ex: Option<u32>) {
    standalone.insert_row(
        "game_spell",
        &[
            ("spell_id", &PROC_WATCH),
            ("name", &"Proc watch fixture"),
            ("school_mask", &PHYSICAL),
            ("range_yd", &30),
            ("duration_ms", &DURATION_MS),
            ("spell_level", &1),
            ("proc_flags", &proc_flags),
            ("proc_chance", &100),
            ("proc_charges", &WATCH_CHARGES),
        ],
    );
    standalone.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(PROC_WATCH, 0)),
            ("spell_id", &PROC_WATCH),
            ("effect_index", &0),
            ("kind", &A_INERT),
            ("base_points", &0),
            ("target", &T_SELF),
            ("p_0", &0),
            ("p_0_kind", &P_NONE),
        ],
    );
    if let Some(proc_ex) = proc_ex {
        standalone.insert_row(
            "game_spell_proc_event",
            &[("spell_id", &PROC_WATCH), ("proc_ex", &proc_ex)],
        );
    }
    standalone.assert_call(
        "debug_force_cast_at",
        &[
            &wolf.to_string(),
            &PROC_WATCH.to_string(),
            &wolf.to_string(),
        ],
    );
}

fn stage_absorb_shield(standalone: &Standalone, wolf: u64) {
    standalone.insert_row(
        "game_spell",
        &[
            ("spell_id", &ABSORB_SHIELD),
            ("name", &"Absorb shield fixture"),
            ("school_mask", &PHYSICAL),
            ("range_yd", &30),
            ("duration_ms", &DURATION_MS),
            ("spell_level", &1),
        ],
    );
    standalone.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(ABSORB_SHIELD, 0)),
            ("spell_id", &ABSORB_SHIELD),
            ("effect_index", &0),
            ("kind", &A_ABSORB),
            ("base_points", &SHIELD_POINTS),
            ("target", &T_SELF),
            ("p_0", &(PHYSICAL as i32)),
            ("p_0_kind", &P_SCHOOL_MASK),
        ],
    );
    standalone.assert_call(
        "debug_force_cast_at",
        &[
            &wolf.to_string(),
            &ABSORB_SHIELD.to_string(),
            &wolf.to_string(),
        ],
    );
}

fn watch_charges(standalone: &Standalone, wolf: u64) -> Option<u8> {
    standalone
        .query_rows(&format!(
            "SELECT proc_charges FROM game_aura WHERE target_guid = {wolf} \
             AND spell_id = {PROC_WATCH}"
        ))
        .first()
        .map(|row| row["proc_charges"].parse().unwrap())
}

fn seed_caster(standalone: &Standalone, wolf: u64, state: u64) {
    standalone.insert_row(
        "game_conformance_spell_random",
        &[
            ("character_guid", &PLAYER),
            ("target_guid", &wolf),
            ("state", &state),
        ],
    );
}

// Casts the strike and lets it land. vmangos Player::AddCooldown gives a ranged slot spell such as
// Throw a recovery of the ranged attack time, so each throw here first clears it.
fn throw(standalone: &Standalone, wolf: u64) {
    standalone.assert_sql(&format!(
        "DELETE FROM game_spell_cd WHERE caster_guid = {PLAYER} AND spell_id = {STRIKE}"
    ));
    standalone.assert_call(
        "debug_cast_at",
        &[&PLAYER.to_string(), &STRIKE.to_string(), &wolf.to_string()],
    );
    standalone.assert_call("debug_advance_roll_batch", &[FLIGHT_TICKS]);
}

fn health(standalone: &Standalone, guid: u64) -> u32 {
    standalone.query_rows(&format!(
        "SELECT health FROM game_world_entity WHERE guid = {guid}"
    ))[0]["health"]
        .parse()
        .unwrap()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn changing_to_ordinary_arrows_stops_an_exotic_repeat_before_spending() {
    let mut shard = Standalone::start("ranged-impact-exotic-repeat");
    let wolf = stage(&mut shard);
    insert_shot_spell(&shard, AUTO_SHOT, PHYSICAL, DAMAGE_CLASS_RANGED);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = 8 WHERE spell_id = {AUTO_SHOT}"
    ));
    equip_ranged(&shard, BOW, 0);
    for entry in [LIGHT_ARROWS, HEAVY_ARROWS] {
        insert_projectile(&shard, entry, 2, (1.0, 2.0));
        shard.assert_call("debug_grant_item", &["1", &entry.to_string(), "20"]);
    }
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET item_flags = 8 WHERE entry = {HEAVY_ARROWS}"
    ));
    shard.assert_call("debug_set_ammo", &["1", &HEAVY_ARROWS.to_string()]);
    aim(&shard, wolf, AUTO_SHOT);
    shoot(&shard, &[NORMAL_TABLE_ROLL, 0, NOT_BLOCKING_ROLL]);
    assert!(auto_repeating(&shard));
    shard.assert_call("debug_set_ammo", &["1", &LIGHT_ARROWS.to_string()]);
    launch(&shard, &[NORMAL_TABLE_ROLL, 0, NOT_BLOCKING_ROLL]);
    assert!(!auto_repeating(&shard));
    for (entry, expected) in [(HEAVY_ARROWS, 19), (LIGHT_ARROWS, 20)] {
        let rows = shard.query_rows(&format!(
            "SELECT stack_count FROM game_item_instance WHERE owner_guid = {PLAYER} AND entry = {entry}"
        ));
        assert_eq!(number(&rows[0], "stack_count"), expected);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_thrown_strike_requires_an_available_copy_of_the_weapon() {
    let mut standalone = Standalone::start("ranged-empty-thrown-stack");
    let wolf = stage(&mut standalone);
    stage_strike(&standalone, 40);
    face_each_other(&standalone, wolf);
    standalone.assert_sql(&format!("UPDATE game_item_instance SET stack_count = 0 WHERE owner_guid = {PLAYER} AND entry = {FIXTURE_BLADE}"));
    let result = standalone.call(
        "debug_begin_cast",
        &[&PLAYER.to_string(), &STRIKE.to_string(), &wolf.to_string()],
    );
    let message = String::from_utf8_lossy(&result.stderr);
    assert!(
        !result.status.success() && message.contains("no thrown weapon remaining"),
        "{message}"
    );
}
