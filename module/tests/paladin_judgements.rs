mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{
    A_CONTROL, A_FLAG, A_PROC_TRIGGER, CAST_FLAG_ALWAYS_HIT, CAST_FLAG_CANNOT_CRIT, E_ENERGIZE,
    E_HEAL, E_SCRIPTED, M_FEAR, M_ROOT, P_FLAG, P_MECHANIC, P_NONE, P_POWER_TYPE, T_SELF,
    T_TARGET_ENEMY,
};
use support::{distance, drawn_at_virtual_now, number, position, Field, Standalone};

const PLAYER: u64 = 1;
const HEALTH: u32 = 100_000;
const WOUNDED: u32 = 1_000;
const MANA: u32 = 1_000;
const DURATION_MS: u32 = 600_000;
const HOLY: u8 = 0x02;
// vmangos SpellDefines.h ProcFlags, as spell_template build 5302 gives each Judgement.
const LIGHT_PROC_FLAGS: u32 = 0x28;
const WISDOM_PROC_FLAGS: u32 = 0x2_22A8;
// The World Source's 50 percent chance is raised so that one hit decides.
const CERTAIN: u32 = 100;
const JUDGEMENT_OF_LIGHT: u32 = 20185;
const LIGHT_INTERMEDIATE: u32 = 5373;
const LIGHT_HEAL: u32 = 20267;
const JUDGEMENT_OF_WISDOM: u32 = 20186;
const WISDOM_INTERMEDIATE: u32 = 1826;
const WISDOM_MANA: u32 = 20268;
const JUDGEMENT_OF_JUSTICE: u32 = 20184;
const FEAR: u32 = 5_141_001;
const SELF_HEAL: u32 = 5_141_002;
// Judgement of Light (28775), Redemption Armor's two-piece bonus, and the 20 health it adds.
const REDEMPTION_JUDGEMENT_OF_LIGHT: u32 = 28775;
const REDEMPTION_HEAL_BONUS: u32 = 20;
// Source aura id SPELL_AURA_DUMMY.
const AURA_DUMMY: i32 = 4;
// spell_template at 464179081673cfd240f7ffe7f0daf96bca0b5a70: base points 24 and 32, plus one.
const LIGHT_HEALS: u32 = 25;
const WISDOM_RESTORES: u32 = 33;
// Source aura ids in an effect's p1: SPELL_AURA_MOD_FEAR and SPELL_AURA_PREVENTS_FLEEING.
const AURA_MOD_FEAR: i32 = 7;
const AURA_PREVENTS_FLEEING: i32 = 92;
const MECHANIC_FEAR: u8 = 5;
const HUMANOID: u8 = 7;
const WINDOWS_PER_SECOND: u32 = 20;
const MELEE_YD: f32 = 5.0;

type Effect = (u8, u8, i32, u8, i32);

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn judgement_of_light_heals_the_attacker_who_strikes_the_judged_unit_and_not_its_caster() {
    let mut shard = Standalone::start("judgement-of-light");
    stage_light(&mut shard);
    let judge = spawn_wolf(&shard);
    let attacker = spawn_wolf(&shard);
    for wolf in [judge, attacker] {
        set_health(&shard, wolf, WOUNDED);
    }
    judgement(
        &shard,
        JUDGEMENT_OF_LIGHT,
        LIGHT_PROC_FLAGS,
        LIGHT_INTERMEDIATE,
    );
    spell(
        &shard,
        LIGHT_HEAL,
        &[("cast_flags", &CAST_FLAG_CANNOT_CRIT)],
        &[(E_HEAL, T_SELF, 0, P_NONE, 0)],
        LIGHT_HEALS as i32,
    );
    cast(&shard, judge, JUDGEMENT_OF_LIGHT, PLAYER);

    strike_for_reward(&shard, PLAYER, attacker);

    assert_eq!(
        health(&shard, attacker),
        WOUNDED + LIGHT_HEALS,
        "vmangos has the attacker cast the rank's heal on itself"
    );
    assert_eq!(health(&shard, judge), WOUNDED, "the Paladin gains nothing");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn judgement_of_light_heals_more_when_its_paladin_held_the_redemption_bonus() {
    let mut shard = Standalone::start("judgement-of-light-redemption");
    stage_light(&mut shard);
    let judge = spawn_wolf(&shard);
    let attacker = spawn_wolf(&shard);
    set_health(&shard, attacker, WOUNDED);
    judgement(
        &shard,
        JUDGEMENT_OF_LIGHT,
        LIGHT_PROC_FLAGS,
        LIGHT_INTERMEDIATE,
    );
    spell(
        &shard,
        LIGHT_HEAL,
        &[("cast_flags", &CAST_FLAG_CANNOT_CRIT)],
        &[(E_HEAL, T_SELF, 0, P_NONE, 0)],
        LIGHT_HEALS as i32,
    );
    spell(
        &shard,
        REDEMPTION_JUDGEMENT_OF_LIGHT,
        &[],
        &[(A_FLAG, T_SELF, 0, P_FLAG, AURA_DUMMY)],
        0,
    );
    cast(&shard, judge, REDEMPTION_JUDGEMENT_OF_LIGHT, judge);
    cast(&shard, judge, JUDGEMENT_OF_LIGHT, PLAYER);
    shard.assert_call(
        "debug_shed_spell_auras",
        &[
            &judge.to_string(),
            &REDEMPTION_JUDGEMENT_OF_LIGHT.to_string(),
        ],
    );

    strike_for_reward(&shard, PLAYER, attacker);

    assert_eq!(
        health(&shard, attacker),
        WOUNDED + LIGHT_HEALS + REDEMPTION_HEAL_BONUS,
        "vmangos fixes the bonus on the Judgement Aura when it lands"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn judgement_of_wisdom_restores_mana_to_the_attacker_who_strikes_the_judged_unit() {
    let mut shard = Standalone::start("judgement-of-wisdom");
    stage(&mut shard);
    shard.clear_schedule("game_melee_schedule");
    let wolf = spawn_wolf(&shard);
    use_mana(&shard);
    judgement(
        &shard,
        JUDGEMENT_OF_WISDOM,
        WISDOM_PROC_FLAGS,
        WISDOM_INTERMEDIATE,
    );
    spell(
        &shard,
        WISDOM_MANA,
        &[],
        &[(E_ENERGIZE, T_SELF, 0, P_POWER_TYPE, 0)],
        WISDOM_RESTORES as i32,
    );
    cast(&shard, PLAYER, JUDGEMENT_OF_WISDOM, wolf);

    strike_for_reward(&shard, wolf, PLAYER);

    assert_eq!(
        number::<u32>(&entity(&shard, PLAYER, "power"), "power"),
        WISDOM_RESTORES
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_feared_character_under_judgement_of_justice_still_casts() {
    let mut shard = Standalone::start("judgement-of-justice-cast");
    stage(&mut shard);
    let wolf = spawn_wolf(&shard);
    justice_and_fear(&shard);
    spell(&shard, SELF_HEAL, &[], &[(E_HEAL, T_SELF, 0, P_NONE, 0)], 1);
    cast(&shard, wolf, JUDGEMENT_OF_JUSTICE, PLAYER);
    cast(&shard, wolf, FEAR, PLAYER);

    let output = shard.call("debug_begin_cast", &["1", &SELF_HEAL.to_string(), "1"]);

    assert!(
        output.status.success(),
        "vmangos Unit::SetFeared leaves a unit that prevents fleeing free to act"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_feared_creature_under_judgement_of_justice_stands_until_the_judgement_ends() {
    let mut shard = Standalone::start("judgement-of-justice-fear");
    stage(&mut shard);
    let wolf = spawn_wolf(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = true WHERE guid = {wolf}"
    ));
    justice_and_fear(&shard);
    cast(&shard, PLAYER, JUDGEMENT_OF_JUSTICE, wolf);
    cast(&shard, PLAYER, FEAR, wolf);

    advance_seconds(&shard, 5);
    assert!(
        wolf_distance(&shard, wolf) < MELEE_YD,
        "vmangos Unit::SetFeared does not move a unit that prevents fleeing"
    );

    shard.assert_call(
        "debug_shed_spell_auras",
        &[&wolf.to_string(), &JUDGEMENT_OF_JUSTICE.to_string()],
    );
    advance_seconds(&shard, 2);
    assert!(
        wolf_distance(&shard, wolf) > MELEE_YD,
        "the first flight starts as soon as Judgement releases the held fear"
    );
    advance_seconds(&shard, 3);
    assert!(
        wolf_distance(&shard, wolf) > MELEE_YD,
        "Aura::HandlePreventFleeing gives the fear back when the Judgement ends"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_wounded_humanoid_without_a_flee_action_stays_in_melee() {
    let mut shard = Standalone::start("humanoid-no-flee");
    stage(&mut shard);
    let wolf = spawn_wounded_humanoid(&shard);
    strike(&shard, wolf, PLAYER);
    shard.assert_call("debug_engage", &[&wolf.to_string(), "1"]);

    advance_seconds(&shard, 3);
    assert_eq!(rout_ends_ms(&shard, wolf), 0);
    assert!(wolf_distance(&shard, wolf) < MELEE_YD);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_critter_flees_without_attacking_then_evades_after_the_last_hit() {
    let mut shard = Standalone::start("critter-escape");
    stage(&mut shard);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET creature_type = {} WHERE entry = {TEST_WOLF_ENTRY}",
        lyracore_shared::spell::taxonomy::CRITTER_TYPE
    ));
    let critter = spawn_wolf(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = true WHERE guid = {critter}"
    ));
    judgement(
        &shard,
        JUDGEMENT_OF_LIGHT,
        LIGHT_PROC_FLAGS,
        LIGHT_INTERMEDIATE,
    );
    cast(&shard, PLAYER, JUDGEMENT_OF_LIGHT, critter);
    advance_seconds(&shard, 1);
    let flight = || {
        shard.query_rows(&format!(
            "SELECT start_micros, dur_ms FROM game_creature_spline WHERE guid = {critter}"
        ))
    };
    let leg = &flight()[0];
    let landing = number::<u64>(leg, "start_micros") / 1000 + number::<u64>(leg, "dur_ms");
    let state = shard.query_rows(&format!(
        "SELECT rout_resume_ms FROM game_critter_escape WHERE creature_guid = {critter}"
    ));
    let resume: u64 = number(&state[0], "rout_resume_ms");
    assert!((800..=1500).contains(&(resume - landing)));
    advance_seconds(&shard, 2);
    assert_eq!(health(&shard, critter), HEALTH);
    assert!(wolf_distance(&shard, critter) > MELEE_YD);
    assert!(shard
        .query_rows(&format!(
            "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {critter}"
        ))
        .is_empty());
    let escape = || {
        shard.query_rows(&format!(
            "SELECT flee_until_ms, evade_at_ms FROM game_critter_escape \
             WHERE creature_guid = {critter}"
        ))
    };
    let first = escape();
    strike(&shard, critter, PLAYER);
    let refreshed = escape();
    assert_eq!(first[0]["flee_until_ms"], refreshed[0]["flee_until_ms"]);
    assert_ne!(first[0]["evade_at_ms"], refreshed[0]["evade_at_ms"]);
    // Sample the next spline even when the preceding leg landed between ticks.
    let mut ticks = 0;
    let second = loop {
        assert!(
            ticks < 10 * WINDOWS_PER_SECOND,
            "critter never resumed flight"
        );
        shard.assert_call("debug_advance_roll_batch", &["5"]);
        ticks += 5;
        if let Some(row) = flight().first() {
            let start = number::<u64>(row, "start_micros") / 1000;
            if start >= landing {
                break start;
            }
        }
    };
    assert!(
        second >= resume,
        "second leg started at {second} before {resume}"
    );
    shard.assert_call(
        "debug_advance_roll_batch",
        &[&(28 * WINDOWS_PER_SECOND - ticks).to_string()],
    );
    assert_eq!(escape().len(), 1);
    assert!(health(&shard, critter) < HEALTH);
    advance_seconds(&shard, 3);
    assert_eq!(escape()[0]["evade_at_ms"], "0");
    assert_eq!(health(&shard, critter), HEALTH);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_wounded_humanoid_under_judgement_of_justice_fights_on_until_the_judgement_ends() {
    let mut shard = Standalone::start("judgement-of-justice-rout");
    stage(&mut shard);
    author_flee(&shard, "repeat:500:500");
    let wolf = spawn_wounded_humanoid(&shard);
    justice_and_fear(&shard);
    cast(&shard, PLAYER, JUDGEMENT_OF_JUSTICE, wolf);
    strike(&shard, wolf, PLAYER);
    shard.assert_call("debug_engage", &[&wolf.to_string(), "1"]);

    advance_seconds(&shard, 3);
    assert_eq!(
        rout_ends_ms(&shard, wolf),
        0,
        "vmangos Creature::DoFlee refuses a creature that prevents fleeing"
    );

    shard.assert_call(
        "debug_shed_spell_auras",
        &[&wolf.to_string(), &JUDGEMENT_OF_JUSTICE.to_string()],
    );
    advance_seconds(&shard, 1);
    assert_ne!(rout_ends_ms(&shard, wolf), 0, "the wounded humanoid flees");
    // A root outlasting the original seven-second flee pauses it. The
    // repeating rule must not replace it with another full-duration flee.
    const ROOT: u32 = 5_141_003;
    spell(
        &shard,
        ROOT,
        &[("mechanic", &7u8)],
        &[(A_CONTROL, T_TARGET_ENEMY, M_ROOT, P_MECHANIC, 26)],
        0,
    );
    let original = rout_ends_ms(&shard, wolf);
    cast(&shard, PLAYER, ROOT, wolf);
    // A player control spell can land on the next 400 ms batch boundary.
    // cast() advanced the first 50 ms. Measure the hold from impact.
    let rooted = || {
        !shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {wolf} AND spell_id = {ROOT}"
            ))
            .is_empty()
    };
    for _ in 1..8 {
        if rooted() {
            break;
        }
        shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    }
    assert!(rooted(), "the root must land within one spell batch");
    let held = wolf_distance(&shard, wolf);
    advance_seconds(&shard, 8);
    assert_eq!(rout_ends_ms(&shard, wolf), original);
    assert_eq!(wolf_distance(&shard, wolf), held);
    shard.assert_call(
        "debug_shed_spell_auras",
        &[&wolf.to_string(), &ROOT.to_string()],
    );
    advance_seconds(&shard, 2);
    let shift = rout_ends_ms(&shard, wolf).wrapping_sub(original);
    assert!((8000..=8200).contains(&shift), "paused for {shift} ms");
    assert!(wolf_distance(&shard, wolf) > MELEE_YD);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn judgement_of_justice_ends_the_flee_of_a_fleeing_creature_for_good() {
    let mut shard = Standalone::start("judgement-of-justice-ends-rout");
    stage(&mut shard);
    author_flee(&shard, "once");
    let wolf = spawn_wounded_humanoid(&shard);
    justice_and_fear(&shard);
    strike(&shard, wolf, PLAYER);
    shard.assert_call("debug_engage", &[&wolf.to_string(), "1"]);
    advance_seconds(&shard, 3);
    assert!(wolf_distance(&shard, wolf) > MELEE_YD, "the wolf flees");
    let deadline = rout_ends_ms(&shard, wolf);

    // Even the final position check precedes the original seven-second deadline.
    cast(&shard, PLAYER, JUDGEMENT_OF_JUSTICE, wolf);
    assert_ne!(
        rout_ends_ms(&shard, wolf),
        deadline,
        "the flee ends on landing"
    );
    assert_eq!(
        rout_ends_ms(&shard, wolf),
        1,
        "restart keeps the spent flee marker"
    );
    advance_seconds(&shard, 1);
    shard.assert_call(
        "debug_shed_spell_auras",
        &[&wolf.to_string(), &JUDGEMENT_OF_JUSTICE.to_string()],
    );
    advance_seconds(&shard, 2);

    assert!(
        wolf_distance(&shard, wolf) < MELEE_YD,
        "vmangos Aura::HandlePreventFleeing ends the flee for good"
    );
}

fn stage_light(shard: &mut Standalone) {
    stage(shard);
    shard.clear_schedule("game_melee_schedule");
    // The virtual clock inherits the creature tick cursor. A sense pass during the
    // proc window would also heal the wounded level-one wolves for two health.
    shard.clear_schedule("game_creature_move_schedule");
}

fn stage(shard: &mut Standalone) {
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = {HEALTH}, \
         max_health = {HEALTH} WHERE guid = {PLAYER}"
    ));
}

fn spawn_wolf(shard: &Standalone) -> u64 {
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .filter_map(|row| row["guid"].parse::<u64>().ok())
        .max()
        .expect("the spawned wolf must exist");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, armor = 0, level = 1, \
         health = {HEALTH}, max_health = {HEALTH} WHERE guid = {wolf}"
    ));
    wolf
}

fn author_flee(shard: &Standalone, recurrence: &str) {
    let rules =
        format!("900001,health:0:15,100,4294967295,{recurrence},all,ordinary,any-posture,flee");
    let definition =
        lyracore_shared::eventai::encode_definition(&format!("entry:{TEST_WOLF_ENTRY}"), &rules);
    shard.assert_call("import_creature_ai_definitions", &[&definition]);
}

/// A simulated humanoid at ten percent health.
fn spawn_wounded_humanoid(shard: &Standalone) -> u64 {
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET creature_type = {HUMANOID} \
         WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    let wolf = spawn_wolf(shard);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = true, health = 100, \
         max_health = 1000 WHERE guid = {wolf}"
    ));
    wolf
}

/// A Judgement Aura as the World Source has it: a Proc whose trigger is the rank-less dummy.
fn judgement(shard: &Standalone, spell_id: u32, proc_flags: u32, intermediate: u32) {
    spell(
        shard,
        spell_id,
        &[("proc_flags", &proc_flags), ("proc_chance", &CERTAIN)],
        &[(A_PROC_TRIGGER, T_TARGET_ENEMY, 0, P_NONE, 0)],
        0,
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET trigger_spell = {intermediate} WHERE spell_id = {spell_id}"
    ));
    spell(
        shard,
        intermediate,
        &[],
        &[(E_SCRIPTED, T_TARGET_ENEMY, 0, P_NONE, 0)],
        0,
    );
}

fn justice_and_fear(shard: &Standalone) {
    spell(
        shard,
        JUDGEMENT_OF_JUSTICE,
        &[],
        &[(A_FLAG, T_TARGET_ENEMY, 0, P_FLAG, AURA_PREVENTS_FLEEING)],
        0,
    );
    spell(
        shard,
        FEAR,
        &[("mechanic", &MECHANIC_FEAR)],
        &[(A_CONTROL, T_TARGET_ENEMY, M_FEAR, P_MECHANIC, AURA_MOD_FEAR)],
        0,
    );
}

fn spell(shard: &Standalone, spell_id: u32, header: &[Field], effects: &[Effect], points: i32) {
    let name = format!("Paladin Judgement fixture {spell_id}");
    let is_negative = effects.iter().any(|effect| effect.1 == T_TARGET_ENEMY);
    let mut row: Vec<Field> = header.to_vec();
    let defaults: [Field; 7] = [
        ("spell_id", &spell_id),
        ("name", &name),
        ("school_mask", &HOLY),
        ("range_yd", &30),
        ("duration_ms", &DURATION_MS),
        ("is_negative", &is_negative),
        ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
    ];
    row.extend(
        defaults
            .into_iter()
            .filter(|(column, _)| !header.iter().any(|(set, _)| set == column)),
    );
    shard.insert_row("game_spell", &row);
    for (index, &(kind, target, p0, p0_kind, p1)) in effects.iter().enumerate() {
        let index = index as u8;
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell_id, index)),
                ("spell_id", &spell_id),
                ("effect_index", &index),
                ("kind", &kind),
                ("base_points", &points),
                ("target", &target),
                ("p_0", &p0),
                ("p_0_kind", &p0_kind),
                ("p_1", &p1),
            ],
        );
    }
}

// A Proc never fires off an Aura applied in the same virtual instant.
fn cast(shard: &Standalone, caster: u64, spell_id: u32, target: u64) {
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &caster.to_string(),
            &spell_id.to_string(),
            &target.to_string(),
        ],
    );
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
}

fn strike_for_reward(shard: &Standalone, target: u64, attacker: u64) {
    strike(shard, target, attacker);
    // The attacker's 800 ms update processes the judged victim's procs.
    shard.assert_call("debug_advance_roll_batch", &["16"]);
}

/// A landed main-hand hit of one point.
fn strike(shard: &Standalone, target: u64, attacker: u64) {
    shard.assert_call(
        "debug_apply_damage",
        &[&target.to_string(), "1", &attacker.to_string()],
    );
}

fn advance_seconds(shard: &Standalone, seconds: u32) {
    shard.assert_call(
        "debug_advance_roll_batch",
        &[&(seconds * WINDOWS_PER_SECOND).to_string()],
    );
}

fn use_mana(shard: &Standalone) {
    let bytes: u32 = number(&entity(shard, PLAYER, "unit_bytes_0"), "unit_bytes_0");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_0 = {}, power = 0, max_power = {MANA} \
         WHERE guid = {PLAYER}",
        bytes & 0x00FF_FFFF
    ));
}

fn set_health(shard: &Standalone, guid: u64, health: u32) {
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = {health} WHERE guid = {guid}"
    ));
}

fn health(shard: &Standalone, guid: u64) -> u32 {
    number(&entity(shard, guid, "health"), "health")
}

fn entity(shard: &Standalone, guid: u64, columns: &str) -> support::Row {
    shard
        .query_rows(&format!(
            "SELECT {columns} FROM game_world_entity WHERE guid = {guid}"
        ))
        .remove(0)
}

fn wolf_distance(shard: &Standalone, wolf: u64) -> f32 {
    distance(
        drawn_at_virtual_now(shard, &wolf.to_string()),
        position(&entity(shard, PLAYER, "x, y, z")),
    )
}

fn rout_ends_ms(shard: &Standalone, wolf: u64) -> u32 {
    number(
        &shard.query_rows(&format!(
            "SELECT rout_ends_ms FROM game_melee_attack WHERE attacker_guid = {wolf}"
        ))[0],
        "rout_ends_ms",
    )
}
