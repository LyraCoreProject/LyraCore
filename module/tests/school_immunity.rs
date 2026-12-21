mod support;

use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, TEST_WOLF_ENTRY};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::creature_traits::SESSILE;
use lyracore_shared::constants::unit_flags::IN_COMBAT;
use lyracore_shared::spell::taxonomy::{
    A_CONTROL, A_FLAG, A_IMMUNITY, A_MOD_DAMAGE_TAKEN, A_MOD_STAT, A_PERIODIC_DAMAGE,
    CAST_FLAG_IGNORE_RESISTANCES, E_DAMAGE, E_HEAL, E_NEXT_SWING, E_THREAT, M_ROOT, P_RAW,
    P_SCHOOL_MASK, T_AREA_ENEMY, T_SELF, T_TARGET_ENEMY,
};
use lyracore_test_support::NativePacket;
use serde_json::json;
use std::time::{Duration, Instant};
use support::{event_rows, fence_subscription, subscribe_with_fence, Field, Standalone};

const PLAYER: u64 = 1;
const PLAYER_HEALTH: u32 = 10_000;
const WOLF_HEALTH: u32 = 100_000;
const PHYSICAL: u32 = 0x01;
const HOLY: u32 = 0x02;
const FROST: u32 = 0x10;
const SHADOW: u32 = 0x20;
const ALL_SCHOOLS: u32 = 0x7f;
// vmangos SpellSchools index of SHADOW, as game_item_template.damage_school stores it.
const SHADOW_SCHOOL: u8 = 5;
// AttackOutcome::wire codes in game_combat_event_live.hit_info.
const HIT_INFO_IMMUNE: &str = "8";
// vmangos SpellMissInfo in game_spell_cast_event_live.miss_info.
const MISS_NONE: &str = "0";
const MISS_IMMUNE: &str = "7";
const MISS_IMMUNE2: &str = "8";
// Source aura id and both-polarities bit in an immunity Aura's p1: docs/schema.md#damage-shields.
const SOURCE_SCHOOL_IMMUNITY: i32 = 39;
const IMMUNE_TO_HOSTILE_AND_FRIENDLY: i32 = 0x100;
const SWING_EVENTS: &str = "SELECT * FROM game_combat_event_live";
const FROSTBOLT_FIXTURE: u32 = 5_117_201;
const QUEUED_STRIKE_FIXTURE: u32 = 5_117_202;
const IMMUNITY_FIXTURE: u32 = 5_117_203;
const HEAL_FIXTURE: u32 = 5_117_204;
const FROST_AREA_FIXTURE: u32 = 5_117_205;
const DEBUFF_FIXTURE: u32 = 5_117_206;
const FROST_DOT_FIXTURE: u32 = 5_117_207;
const POISON_FIXTURE: u32 = 5_117_208;
const TAUNT_FIXTURE: u32 = 5_117_209;
const NATURE: u32 = 0x08;
const ROOT_FIXTURE: u32 = 5_117_210;
const STAT_FIXTURE: u32 = 5_117_211;
const THREAT_FIXTURE: u32 = 5_117_212;
const EFFECT_IMMUNITY_FIXTURE: u32 = 5_117_213;
const FEINT_FIXTURE: u32 = 5_117_214;
const AREA_THREAT_FIXTURE: u32 = 5_117_215;
// Stoneclaw Totem Effect (Rank 1) 5729: Spell.dbc effect 63 at implicit targets (22, 15), with base
// points 21, imported plus one.
const STONECLAW_TOTEM_THREAT: i32 = 22;
// Feint (Rank 1) 1966: Spell.dbc effect 63 with base points -151, imported plus one.
const FEINT_THREAT: i32 = -150;
// vmangos SpellDefines.h SPELL_ATTR_EX_NO_THREAT, kept in `attributes_ex`.
const SPELL_ATTR_EX_NO_THREAT: u32 = 0x400;
// vmangos CreatureType.
const BEAST: u8 = 1;
const ELEMENTAL: u8 = 4;
const MECHANICAL: u8 = 9;
// Distracting Shot (Rank 1) 20736: Spell.dbc effect 63 with base points 109, imported plus one.
const DISTRACTING_SHOT_THREAT: i32 = 110;
// Spell.dbc EffectApplyAuraName 37 and the Effect values it names.
const SOURCE_EFFECT_IMMUNITY: i32 = 37;
const EFFECT_THREAT: i32 = 63;
const EFFECT_HEAL_MAX_HEALTH: i32 = 67;
const FIRE: u32 = 0x04;
// vmangos SpellSchools index of FIRE, as game_world_entity.melee_school stores it.
const FIRE_SCHOOL: u8 = 2;
// vmangos CreatureImmunityFlags CREATURE_IMMUNITY_MOD_STAT.
const IMMUNITY_MOD_STAT: u32 = 0x04;
// Spell.dbc DispelType DISPEL_POISON.
const DISPEL_POISON: u8 = 4;
// Spell.dbc EffectApplyAuraName 11 SPELL_AURA_MOD_TAUNT, kept in an A_FLAG effect's p1.
const AURA_MOD_TAUNT: i32 = 11;
// vmangos CreatureImmunityFlags CREATURE_IMMUNITY_TAUNT and CREATURE_IMMUNITY_POISON.
const IMMUNITY_TAUNT: u32 = 0x02;
const IMMUNITY_POISON: u32 = 0x20;
const DOT_PERIOD_MS: u32 = 3_000;
// 50 ms scheduler ticks that pass one DoT period.
const ONE_PERIOD_TICKS: &str = "61";
const SMSG_SPELLORDAMAGE_IMMUNE: u16 = 0x263;
const PLAYER_FACTION: u32 = 9_101;
const WOLF_FACTION: u32 = 9_102;
const PACKET_WAIT: Duration = Duration::from_secs(10);
const HEAL_COST: u32 = 100;
const MANA: u32 = 1_000;
const SHOOT: u32 = 5019;
const WAND: u8 = 19;
const RANGED_SLOT: u8 = 17;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_seal_checks_holy_absorbs_and_immunity_separately_from_the_swing() {
    use lyracore_shared::spell::taxonomy::{A_ABSORB, A_SEAL, CAST_FLAG_RIGHTEOUSNESS};

    const SEAL: u32 = 21084;
    const PROC: u32 = 25742;
    const WARD: u32 = 5_117_216;
    let mut standalone = Standalone::start("school-immunity-seal");
    let wolf = stage(&mut standalone);
    insert_spell(
        &standalone,
        SEAL,
        &[
            ("school_mask", &HOLY),
            ("duration_ms", &600_000),
            ("cast_flags", &CAST_FLAG_RIGHTEOUSNESS),
        ],
        &[
            ("kind", &A_SEAL),
            ("base_points", &1000),
            ("target", &T_SELF),
        ],
    );
    insert_spell(
        &standalone,
        PROC,
        &[("school_mask", &HOLY), ("is_negative", &true)],
        &[("kind", &E_DAMAGE), ("target", &T_TARGET_ENEMY)],
    );
    insert_spell(
        &standalone,
        WARD,
        &[("school_mask", &HOLY), ("duration_ms", &600_000)],
        &[
            ("kind", &A_ABSORB),
            ("base_points", &100_000),
            ("target", &T_SELF),
            ("p_0", &PHYSICAL),
            ("p_0_kind", &P_SCHOOL_MASK),
        ],
    );
    standalone.assert_call("debug_force_cast", &["1", &SEAL.to_string()]);
    standalone.assert_call(
        "debug_force_cast_at",
        &[&wolf.to_string(), &WARD.to_string(), &wolf.to_string()],
    );
    let events = subscribe_with_fence(
        &standalone,
        &[
            SWING_EVENTS,
            &format!("SELECT * FROM game_spell_cast_event_live WHERE spell_id = {PROC}"),
        ],
    );
    standalone.assert_call("debug_engage", &["1", &wolf.to_string()]);
    swing(&standalone);
    fence_subscription(&standalone, &events);
    let logs = event_rows(&events, "game_spell_cast_event_live");
    assert_eq!(player_swings(&events)[0]["damage"], "0");
    let holy = logs[0]["damage"].parse::<u32>().unwrap();
    assert!(holy > 0);
    assert_eq!(logs[0]["absorbed"], "0");
    assert_eq!(health(&standalone, wolf), WOLF_HEALTH - holy);

    standalone.assert_sql(&format!(
        "UPDATE game_aura SET eff_p0 = {HOLY} WHERE spell_id = {WARD}"
    ));
    swing(&standalone);
    fence_subscription(&standalone, &events);
    let logs = event_rows(&events, "game_spell_cast_event_live");
    assert!(player_swings(&events)[1]["damage"].parse::<u32>().unwrap() > 0);
    assert_eq!(logs[1]["damage"], "0");
    assert!(logs[1]["absorbed"].parse::<u32>().unwrap() > 0);

    set_template_school_immunity(&standalone, HOLY);
    swing(&standalone);
    fence_subscription(&standalone, &events);
    assert!(player_swings(&events)[2]["damage"].parse::<u32>().unwrap() > 0);
    assert_eq!(event_rows(&events, "game_spell_cast_event_live").len(), 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_whose_template_is_immune_to_physical_takes_no_white_swing_damage() {
    let mut standalone = Standalone::start("school-immunity-white-swing");
    let wolf = stage(&mut standalone);
    set_template_school_immunity(&standalone, PHYSICAL);
    let events = subscribe_with_fence(&standalone, &[SWING_EVENTS]);
    standalone.assert_call("debug_engage", &["1", &wolf.to_string()]);

    swing(&standalone);
    fence_subscription(&standalone, &events);
    let swings = player_swings(&events);
    assert_eq!(swings.len(), 1);
    assert_eq!(swings[0]["hit_info"], HIT_INFO_IMMUNE);
    assert_eq!(swings[0]["damage"], "0");
    assert_eq!(
        health(&standalone, wolf),
        WOLF_HEALTH,
        "an immune creature loses no health"
    );

    set_template_school_immunity(&standalone, 0);
    swing(&standalone);
    fence_subscription(&standalone, &events);
    let swings = player_swings(&events);
    assert_eq!(swings.len(), 2);
    assert!(swings[1]["damage"].parse::<u32>().unwrap() > 0);
    assert!(
        health(&standalone, wolf) < WOLF_HEALTH,
        "without the immunity the same swing lands"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_immune_miss_breaks_hostile_action_auras_at_projectile_launch() {
    let mut shard = Standalone::start("hostile-action-immune-launch");
    let wolf = stage(&mut shard);
    hostile_factions(&shard, &[wolf]);
    insert_frostbolt(&shard);
    give_immunity_aura(&shard, wolf, FROST, SOURCE_SCHOOL_IMMUNITY);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET aura_interrupt = 512 WHERE spell_id = {IMMUNITY_FIXTURE}"
    ));

    shard.assert_sql(&format!(
        "UPDATE game_spell SET speed_yps = 20.0 WHERE spell_id = {FROSTBOLT_FIXTURE}"
    ));
    assert_eq!(
        cast_go(&shard, FROSTBOLT_FIXTURE, wolf)["miss_info"],
        MISS_IMMUNE
    );
    assert!(auras(&shard, wolf, IMMUNITY_FIXTURE).is_empty());
    assert_eq!(health(&shard, wolf), WOLF_HEALTH);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_frost_spell_on_a_frost_immune_creature_reports_immune_and_deals_nothing() {
    let mut standalone = Standalone::start("school-immunity-frost-spell");
    let wolf = stage(&mut standalone);
    insert_frostbolt(&standalone);
    set_template_school_immunity(&standalone, FROST);

    let go = cast_go(&standalone, FROSTBOLT_FIXTURE, wolf);
    assert_eq!(
        go["miss_info"], MISS_IMMUNE,
        "the template refuses the bolt before its hit roll"
    );
    assert_eq!(go["damage"], "0");
    assert_eq!(health(&standalone, wolf), WOLF_HEALTH);

    set_template_school_immunity(&standalone, 0);
    let go = cast_go(&standalone, FROSTBOLT_FIXTURE, wolf);
    assert_eq!(go["miss_info"], MISS_NONE);
    assert!(
        health(&standalone, wolf) < WOLF_HEALTH,
        "without the immunity the same bolt lands"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refused_harmful_spell_draws_the_creature_into_combat() {
    let mut standalone = Standalone::start("school-immunity-refusal-engages");
    let wolf = stage(&mut standalone);
    insert_frostbolt(&standalone);
    set_template_school_immunity(&standalone, FROST);

    let go = cast_go(&standalone, FROSTBOLT_FIXTURE, wolf);
    assert_eq!(go["miss_info"], MISS_IMMUNE);
    let threat = standalone.query_rows(&format!(
        "SELECT threat FROM game_threat WHERE creature_guid = {wolf} AND source_guid = {PLAYER}"
    ));
    assert_eq!(
        threat.len(),
        1,
        "vmangos Spell::DoAllEffectOnTarget engages on an immune miss"
    );
    assert_eq!(threat[0]["threat"], "0");
    for unit in [PLAYER, wolf] {
        let flags: u32 = standalone.query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE guid = {unit}"
        ))[0]["unit_flags"]
            .parse()
            .unwrap();
        assert_ne!(flags & IN_COMBAT, 0, "unit {unit} is in combat");
    }
}

fn assert_no_engagement(standalone: &Standalone, wolf: u64) {
    assert_eq!(threat(standalone, wolf), None);
    assert!(standalone
        .query_rows(&format!(
            "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {wolf}"
        ))
        .is_empty());
    for unit in [PLAYER, wolf] {
        let flags: u32 = standalone.query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE guid = {unit}"
        ))[0]["unit_flags"]
            .parse()
            .unwrap();
        assert_eq!(flags & IN_COMBAT, 0, "unit {unit} stayed out of combat");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_no_threat_debuff_neither_engages_on_immunity_nor_on_landing() {
    let mut standalone = Standalone::start("school-immunity-no-threat");
    let wolf = stage(&mut standalone);
    // Hunter's Mark 1130 has NO_THREAT. Use a frost debuff to exercise both paths.
    insert_spell(
        &standalone,
        DEBUFF_FIXTURE,
        &[
            ("school_mask", &FROST),
            ("range_yd", &30),
            ("is_negative", &true),
            ("attributes_ex", &SPELL_ATTR_EX_NO_THREAT),
            ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
            ("duration_ms", &600_000),
        ],
        &[
            ("kind", &A_MOD_DAMAGE_TAKEN),
            ("base_points", &20),
            ("target", &T_TARGET_ENEMY),
            ("p_0", &(FROST as i32)),
            ("p_0_kind", &P_SCHOOL_MASK),
        ],
    );
    set_template_school_immunity(&standalone, FROST);
    assert_eq!(
        cast_go(&standalone, DEBUFF_FIXTURE, wolf)["miss_info"],
        MISS_IMMUNE
    );
    assert_no_engagement(&standalone, wolf);

    set_template_school_immunity(&standalone, 0);
    assert_eq!(
        cast_go(&standalone, DEBUFF_FIXTURE, wolf)["miss_info"],
        MISS_NONE
    );
    assert_eq!(auras(&standalone, wolf, DEBUFF_FIXTURE).len(), 1);
    assert_no_engagement(&standalone, wolf);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn failure_breaks_stealth_overrides_no_threat_on_immunity() {
    use lyracore_shared::spell::taxonomy::A_STEALTH;
    const STEALTH: u32 = 5_117_298;
    const FAILURE_BREAKS_STEALTH: u32 = 0x1000;
    const ALLOW_WHILE_STEALTHED: u32 = 0x20;
    let mut standalone = Standalone::start("school-immunity-break-stealth");
    let wolf = stage(&mut standalone);
    insert_spell(
        &standalone,
        STEALTH,
        &[("duration_ms", &600_000)],
        &[("kind", &A_STEALTH), ("target", &T_SELF)],
    );
    standalone.assert_call("debug_force_cast", &["1", &STEALTH.to_string()]);
    assert_eq!(auras(&standalone, PLAYER, STEALTH).len(), 1);

    insert_frostbolt(&standalone);
    let flags = SPELL_ATTR_EX_NO_THREAT | FAILURE_BREAKS_STEALTH | ALLOW_WHILE_STEALTHED;
    standalone.assert_sql(&format!(
        "UPDATE game_spell SET attributes_ex = {flags} WHERE spell_id = {FROSTBOLT_FIXTURE}"
    ));
    set_template_school_immunity(&standalone, FROST);
    assert_eq!(
        cast_go(&standalone, FROSTBOLT_FIXTURE, wolf)["miss_info"],
        MISS_IMMUNE
    );
    assert!(auras(&standalone, PLAYER, STEALTH).is_empty());
    assert_eq!(threat(&standalone, wolf), Some(0));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_periodic_damage_tick_on_a_creature_that_became_immune_deals_nothing() {
    let mut standalone = Standalone::start("school-immunity-periodic-tick");
    let wolf = stage(&mut standalone);
    // During the opening cinematic the wolf loses its target and evades before the tick.
    standalone.assert_sql(&format!(
        "UPDATE game_character SET played_total_secs = 1 WHERE guid = {PLAYER}"
    ));
    let mut wire = standalone.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([PLAYER]))
        .unwrap();
    insert_spell(
        &standalone,
        FROST_DOT_FIXTURE,
        &[
            ("school_mask", &FROST),
            ("range_yd", &30),
            ("is_negative", &true),
            ("duration_ms", &30_000),
            ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
        ],
        &[
            ("kind", &A_PERIODIC_DAMAGE),
            ("base_points", &9),
            ("period_ms", &DOT_PERIOD_MS),
            ("target", &T_TARGET_ENEMY),
        ],
    );
    let go = cast_go(&standalone, FROST_DOT_FIXTURE, wolf);
    assert_eq!(
        go["miss_info"], MISS_NONE,
        "the DoT lands before the immunity"
    );
    let first_tick = next_tick(&standalone, wolf);
    give_immunity_aura(&standalone, wolf, FROST, SOURCE_SCHOOL_IMMUNITY);
    assert_eq!(next_tick(&standalone, wolf), first_tick);
    let health_before = health(&standalone, wolf);
    wire.drain_packets();

    standalone.assert_call("debug_advance_roll_batch", &[ONE_PERIOD_TICKS]);
    assert_eq!(health(&standalone, wolf), health_before);
    assert!(
        next_tick(&standalone, wolf) > first_tick,
        "the refused tick still moves the Aura to its next period"
    );
    let immune = [PLAYER.to_le_bytes(), wolf.to_le_bytes()].concat();
    let reports_immunity = |packet: &NativePacket| {
        packet.opcode == Some(SMSG_SPELLORDAMAGE_IMMUNE) && packet.body.starts_with(&immune)
    };
    let deadline = Instant::now() + PACKET_WAIT;
    let mut packets = wire.wait_for_packets(Duration::from_secs(1)).unwrap();
    while !packets.iter().any(reports_immunity) && Instant::now() < deadline {
        packets.extend(wire.wait_for_packets(Duration::from_secs(1)).unwrap());
    }
    assert!(
        packets.iter().any(reports_immunity),
        "vmangos Aura::PeriodicTick reports the tick with SMSG_SPELLORDAMAGE_IMMUNE"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_harmful_spell_without_damage_is_refused_by_a_creature_immune_to_its_school() {
    let mut standalone = Standalone::start("school-immunity-harmful-aura");
    let wolf = stage(&mut standalone);
    insert_spell(
        &standalone,
        DEBUFF_FIXTURE,
        &[
            ("school_mask", &PHYSICAL),
            ("range_yd", &30),
            ("is_negative", &false),
            ("duration_ms", &600_000),
            ("spell_level", &1),
        ],
        &[
            ("kind", &A_MOD_DAMAGE_TAKEN),
            ("base_points", &20),
            ("target", &T_TARGET_ENEMY),
            ("p_0", &(PHYSICAL as i32)),
            ("p_0_kind", &P_SCHOOL_MASK),
        ],
    );
    set_template_school_immunity(&standalone, PHYSICAL);

    let go = cast_go(&standalone, DEBUFF_FIXTURE, wolf);
    assert_eq!(
        go["miss_info"], MISS_IMMUNE,
        "a spell aimed at an enemy is harmful whatever its imported polarity"
    );
    assert!(auras(&standalone, wolf, DEBUFF_FIXTURE).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_area_spell_hits_the_creature_beside_one_immune_to_its_school() {
    let mut standalone = Standalone::start("school-immunity-area");
    let immune = stage(&mut standalone);
    let exposed = spawn_wolf(&standalone);
    hostile_factions(&standalone, &[immune, exposed]);
    give_immunity_aura(&standalone, immune, FROST, SOURCE_SCHOOL_IMMUNITY);
    insert_spell(
        &standalone,
        FROST_AREA_FIXTURE,
        &[
            ("school_mask", &FROST),
            ("range_yd", &30),
            ("is_negative", &true),
            ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
        ],
        &[
            ("kind", &E_DAMAGE),
            ("base_points", &50),
            ("target", &T_AREA_ENEMY),
            ("radius_yd", &10.0),
        ],
    );

    cast_go(&standalone, FROST_AREA_FIXTURE, immune);
    assert_eq!(health(&standalone, immune), WOLF_HEALTH);
    assert!(health(&standalone, exposed) < WOLF_HEALTH);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_heal_lands_through_a_school_immunity_from_a_helpful_source() {
    let mut standalone = Standalone::start("school-immunity-heal-through-shield");
    stage(&mut standalone);
    give_immunity_aura(&standalone, PLAYER, ALL_SCHOOLS, SOURCE_SCHOOL_IMMUNITY);
    insert_heal(&standalone, 0);
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET health = {} WHERE guid = {PLAYER}",
        PLAYER_HEALTH / 2
    ));

    let go = cast_go(&standalone, HEAL_FIXTURE, PLAYER);
    assert_eq!(go["miss_info"], MISS_NONE);
    assert!(
        health(&standalone, PLAYER) > PLAYER_HEALTH / 2,
        "vmangos IsImmuneToSchool lets a helpful spell past a helpful source's immunity"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_helpful_spell_on_a_unit_immune_to_its_school_is_refused_before_its_cost() {
    let mut standalone = Standalone::start("school-immunity-helpful-refused");
    stage(&mut standalone);
    give_immunity_aura(
        &standalone,
        PLAYER,
        HOLY,
        SOURCE_SCHOOL_IMMUNITY | IMMUNE_TO_HOSTILE_AND_FRIENDLY,
    );
    insert_heal(&standalone, HEAL_COST);
    let bytes: u32 = standalone.query_rows(&format!(
        "SELECT unit_bytes_0 FROM game_world_entity WHERE guid = {PLAYER}"
    ))[0]["unit_bytes_0"]
        .parse()
        .unwrap();
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_0 = {}, max_power = {MANA} WHERE guid = {PLAYER}",
        bytes & 0x00FF_FFFF
    ));
    standalone.assert_call("debug_set_power", &["1", &MANA.to_string()]);

    let output = standalone.call(
        "debug_begin_cast",
        &["1", &HEAL_FIXTURE.to_string(), &PLAYER.to_string()],
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !output.status.success() && text.contains("is immune to its school"),
        "vmangos Spell::CheckCast refuses it with TARGET_AURASTATE: {text}"
    );
    assert_eq!(
        standalone.query_rows(&format!(
            "SELECT power FROM game_world_entity WHERE guid = {PLAYER}"
        ))[0]["power"],
        MANA.to_string(),
        "the refusal spends no mana"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_queued_strike_on_a_creature_under_a_physical_immunity_aura_deals_nothing() {
    let mut standalone = Standalone::start("school-immunity-queued-strike");
    let wolf = stage(&mut standalone);
    give_immunity_aura(&standalone, wolf, PHYSICAL, SOURCE_SCHOOL_IMMUNITY);
    insert_spell(
        &standalone,
        QUEUED_STRIKE_FIXTURE,
        &[
            ("school_mask", &PHYSICAL),
            ("range_yd", &5),
            ("is_negative", &true),
        ],
        &[
            ("kind", &E_NEXT_SWING),
            ("base_points", &11),
            ("target", &T_TARGET_ENEMY),
        ],
    );
    standalone.assert_call("debug_engage", &["1", &wolf.to_string()]);
    standalone.assert_call(
        "debug_cast_at",
        &["1", &QUEUED_STRIKE_FIXTURE.to_string(), &wolf.to_string()],
    );
    assert_eq!(
        standalone.query_rows(&format!(
            "SELECT next_swing_spell FROM game_world_entity WHERE guid = {PLAYER}"
        ))[0]["next_swing_spell"],
        QUEUED_STRIKE_FIXTURE.to_string(),
        "the immunity is checked when the swing fires, not when the strike is queued"
    );

    let events = subscribe_with_fence(
        &standalone,
        &[
            SWING_EVENTS,
            &format!(
                "SELECT * FROM game_spell_cast_event_live \
                 WHERE spell_id = {QUEUED_STRIKE_FIXTURE} AND kind = 2"
            ),
        ],
    );
    swing(&standalone);
    fence_subscription(&standalone, &events);
    let swings = player_swings(&events);
    assert_eq!(swings.len(), 1);
    assert_eq!(swings[0]["spell_swing"], "true");
    assert_eq!(swings[0]["hit_info"], HIT_INFO_IMMUNE);
    let go = event_rows(&events, "game_spell_cast_event_live")
        .pop()
        .expect("the queued strike fires");
    assert_eq!(go["swing_hit_info"], HIT_INFO_IMMUNE);
    assert_eq!(go["damage"], "0");
    assert_eq!(health(&standalone, wolf), WOLF_HEALTH);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_wand_shot_on_a_creature_whose_template_is_immune_to_the_wands_school_deals_nothing() {
    let mut standalone = Standalone::start("school-immunity-wand");
    let wolf = stage(&mut standalone);
    standalone.assert_sql(&format!(
        "UPDATE game_item_template SET subclass = {WAND}, damage_school = {SHADOW_SCHOOL} \
         WHERE entry = {FIXTURE_BLADE}"
    ));
    standalone.assert_sql(&format!(
        "UPDATE game_item_instance SET slot = {RANGED_SLOT} \
         WHERE owner_guid = {PLAYER} AND entry = {FIXTURE_BLADE}"
    ));
    set_template_school_immunity(&standalone, SHADOW);
    standalone.assert_call("debug_engage", &["1", &wolf.to_string()]);
    standalone.assert_sql(&format!(
        "UPDATE game_melee_attack SET ranged_spell_id = {SHOOT}, swing_check_ms = 0 WHERE attacker_guid = {PLAYER}"
    ));
    let wolf_row = standalone.query_rows(&format!(
        "SELECT x, y FROM game_world_entity WHERE guid = {wolf}"
    ));
    let wolf_x: f32 = wolf_row[0]["x"].parse().unwrap();
    let wolf_y: f32 = wolf_row[0]["y"].parse().unwrap();
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {}, y = {wolf_y}, orientation = {} WHERE guid = {PLAYER}",
        wolf_x + 15.0,
        std::f32::consts::PI
    ));

    let events = subscribe_with_fence(&standalone, &[SWING_EVENTS]);
    swing(&standalone);
    fence_subscription(&standalone, &events);
    let shots = player_swings(&events);
    assert_eq!(shots.len(), 1, "the wand fires once");
    assert_eq!(shots[0]["ranged_spell_id"], SHOOT.to_string());
    assert_eq!(shots[0]["hit_info"], HIT_INFO_IMMUNE);
    assert_eq!(shots[0]["damage"], "0");
    assert_eq!(health(&standalone, wolf), WOLF_HEALTH);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_poison_on_a_creature_whose_template_is_immune_to_poison_reports_immune() {
    let mut standalone = Standalone::start("template-immunity-poison");
    let wolf = stage(&mut standalone);
    insert_poison(&standalone);
    set_template_immunity_flags(&standalone, IMMUNITY_POISON);

    let go = cast_go(&standalone, POISON_FIXTURE, wolf);
    assert_eq!(
        go["miss_info"], MISS_IMMUNE,
        "vmangos Creature::InitEntry makes the template immune to the poison dispel type"
    );
    assert_eq!(health(&standalone, wolf), WOLF_HEALTH);

    set_template_immunity_flags(&standalone, 0);
    let go = cast_go(&standalone, POISON_FIXTURE, wolf);
    assert_eq!(go["miss_info"], MISS_NONE);
    assert!(
        health(&standalone, wolf) < WOLF_HEALTH,
        "without the flag the same poison lands"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_poison_on_an_elemental_creature_reports_immune() {
    let mut standalone = Standalone::start("template-type-immunity-poison");
    let wolf = stage(&mut standalone);
    insert_poison(&standalone);
    set_template_creature_type(&standalone, ELEMENTAL);

    let go = cast_go(&standalone, POISON_FIXTURE, wolf);
    assert_eq!(
        go["miss_info"], MISS_IMMUNE,
        "vmangos Creature::InitEntry makes an elemental immune to the poison dispel type"
    );
    assert_eq!(health(&standalone, wolf), WOLF_HEALTH);

    set_template_creature_type(&standalone, BEAST);
    let go = cast_go(&standalone, POISON_FIXTURE, wolf);
    assert_eq!(go["miss_info"], MISS_NONE);
    assert!(
        health(&standalone, wolf) < WOLF_HEALTH,
        "the same poison lands on a beast"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_heal_on_a_mechanical_creature_reports_immune_and_heals_nothing() {
    let mut standalone = Standalone::start("template-type-immunity-heal");
    let wolf = stage(&mut standalone);
    insert_heal(&standalone, 0);
    let wounded = WOLF_HEALTH / 2;
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET health = {wounded} WHERE guid = {wolf}"
    ));
    set_template_creature_type(&standalone, MECHANICAL);

    let go = cast_go_by(&standalone, wolf, HEAL_FIXTURE, wolf);
    assert_eq!(
        go["miss_info"], MISS_IMMUNE2,
        "vmangos Creature::InitEntry makes a mechanical creature immune to SPELL_EFFECT_HEAL, \
         even from its own cast"
    );
    assert_eq!(health(&standalone, wolf), wounded);

    set_template_creature_type(&standalone, BEAST);
    let go = cast_go_by(&standalone, wolf, HEAL_FIXTURE, wolf);
    assert_eq!(go["miss_info"], MISS_NONE);
    assert!(
        health(&standalone, wolf) > wounded,
        "the same heal lands on a beast"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_effect_immunity_aura_refuses_the_effect_it_names() {
    let mut standalone = Standalone::start("effect-immunity-aura");
    let wolf = stage(&mut standalone);
    insert_threat_shot(&standalone);
    // Immune Effect: Taunt 20027 is a helpful aura 37 that names Spell.dbc effect 63.
    insert_spell(
        &standalone,
        EFFECT_IMMUNITY_FIXTURE,
        &[("duration_ms", &600_000), ("spell_level", &1)],
        &[
            ("kind", &A_IMMUNITY),
            ("target", &T_SELF),
            ("p_0", &EFFECT_THREAT),
            ("p_0_kind", &P_RAW),
            ("p_1", &SOURCE_EFFECT_IMMUNITY),
        ],
    );
    standalone.assert_call(
        "debug_force_cast_at",
        &[
            &wolf.to_string(),
            &EFFECT_IMMUNITY_FIXTURE.to_string(),
            &wolf.to_string(),
        ],
    );
    assert_eq!(auras(&standalone, wolf, EFFECT_IMMUNITY_FIXTURE).len(), 1);

    let go = cast_go(&standalone, THREAT_FIXTURE, wolf);
    assert_eq!(go["miss_info"], MISS_IMMUNE2);
    assert_no_engagement(&standalone, wolf);

    standalone.assert_sql(&format!(
        "UPDATE game_aura SET eff_p_0 = {EFFECT_HEAL_MAX_HEALTH} \
         WHERE target_guid = {wolf} AND spell_id = {EFFECT_IMMUNITY_FIXTURE}"
    ));
    let go = cast_go(&standalone, THREAT_FIXTURE, wolf);
    assert_eq!(go["miss_info"], MISS_NONE);
    assert_eq!(
        threat(&standalone, wolf),
        Some(i64::from(DISTRACTING_SHOT_THREAT)),
        "an immunity to another effect lets the threat land"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_threat_effect_on_a_creature_immune_to_taunt_adds_its_threat() {
    let mut standalone = Standalone::start("template-immunity-taunt-threat");
    let wolf = stage(&mut standalone);
    insert_threat_shot(&standalone);
    set_template_immunity_flags(&standalone, IMMUNITY_TAUNT);

    let go = cast_go(&standalone, THREAT_FIXTURE, wolf);
    assert_eq!(go["miss_info"], MISS_NONE);
    assert_eq!(
        threat(&standalone, wolf),
        Some(i64::from(DISTRACTING_SHOT_THREAT)),
        "vmangos Spell::EffectThreat adds the effect's points as threat"
    );
    assert!(
        standalone
            .query_rows(&format!(
                "SELECT forced_target_guid FROM game_taunt_lock WHERE creature_guid = {wolf}"
            ))
            .is_empty(),
        "a threat effect forces no victim"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_negative_threat_effect_lowers_threat_on_its_target_only() {
    let mut standalone = Standalone::start("threat-effect-negative");
    let target = stage(&mut standalone);
    let other = spawn_wolf(&standalone);
    for wolf in [target, other] {
        standalone.assert_call("debug_add_threat", &[&wolf.to_string(), "1", "400"]);
    }
    insert_feint(&standalone, 0);

    let go = cast_go(&standalone, FEINT_FIXTURE, target);
    assert_eq!(go["miss_info"], MISS_NONE);
    assert_eq!(
        threat(&standalone, target),
        Some(400 + i64::from(FEINT_THREAT)),
        "vmangos Spell::EffectThreat adds the negative points at the target"
    );
    assert_eq!(
        threat(&standalone, other),
        Some(400),
        "another creature keeps its threat"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_area_threat_effect_adds_its_threat_at_every_enemy_it_reaches() {
    let mut standalone = Standalone::start("threat-effect-area");
    let first = stage(&mut standalone);
    let second = spawn_wolf(&standalone);
    hostile_factions(&standalone, &[first, second]);
    insert_spell(
        &standalone,
        AREA_THREAT_FIXTURE,
        &[
            ("range_yd", &30),
            ("is_negative", &true),
            ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
        ],
        &[
            ("kind", &E_THREAT),
            ("base_points", &STONECLAW_TOTEM_THREAT),
            ("target", &T_AREA_ENEMY),
            ("radius_yd", &10.0),
        ],
    );

    let go = cast_go(&standalone, AREA_THREAT_FIXTURE, first);
    assert_eq!(go["miss_info"], MISS_NONE);
    for wolf in [first, second] {
        assert_eq!(
            threat(&standalone, wolf),
            Some(i64::from(STONECLAW_TOTEM_THREAT)),
            "vmangos Spell::EffectThreat runs at every unit the area selects"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_threat_effect_of_a_no_threat_spell_puts_no_new_source_on_the_threat_list() {
    let mut standalone = Standalone::start("threat-effect-no-threat");
    let wolf = stage(&mut standalone);
    insert_feint(&standalone, SPELL_ATTR_EX_NO_THREAT);

    cast_go(&standalone, FEINT_FIXTURE, wolf);
    assert_eq!(
        threat(&standalone, wolf),
        None,
        "vmangos ThreatManager::addThreatDirectly creates no entry for SPELL_ATTR_EX_NO_THREAT"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_taunt_on_a_creature_whose_template_is_immune_to_taunt_forces_no_victim() {
    let mut standalone = Standalone::start("template-immunity-taunt");
    let wolf = stage(&mut standalone);
    insert_spell(
        &standalone,
        TAUNT_FIXTURE,
        &[
            ("range_yd", &30),
            ("duration_ms", &3_000),
            ("is_negative", &true),
            ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
        ],
        &[
            ("kind", &A_FLAG),
            ("p_1", &AURA_MOD_TAUNT),
            ("target", &T_TARGET_ENEMY),
        ],
    );
    let forced_victims = || {
        standalone.query_rows(&format!(
            "SELECT forced_target_guid FROM game_taunt_lock WHERE creature_guid = {wolf}"
        ))
    };
    set_template_immunity_flags(&standalone, IMMUNITY_TAUNT);

    cast_go(&standalone, TAUNT_FIXTURE, wolf);
    assert!(
        forced_victims().is_empty(),
        "a template immune to taunt is not forced onto its taunter"
    );

    set_template_immunity_flags(&standalone, 0);
    cast_go(&standalone, TAUNT_FIXTURE, wolf);
    assert_eq!(
        forced_victims()
            .first()
            .map(|lock| lock["forced_target_guid"].as_str()),
        Some("1"),
        "without the flag the same taunt forces the creature onto its caster"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_sessile_creature_cannot_be_rooted() {
    let mut standalone = Standalone::start("template-immunity-sessile");
    let wolf = stage(&mut standalone);
    insert_debuff(&standalone, ROOT_FIXTURE, A_CONTROL, M_ROOT);
    let sessile = |traits: u32| {
        standalone.assert_sql(&format!(
            "UPDATE game_world_entity SET traits = {traits} WHERE guid = {wolf}"
        ));
    };

    sessile(SESSILE);
    cast_go(&standalone, ROOT_FIXTURE, wolf);
    assert!(auras(&standalone, wolf, ROOT_FIXTURE).is_empty());

    sessile(0);
    cast_go(&standalone, ROOT_FIXTURE, wolf);
    assert_eq!(
        auras(&standalone, wolf, ROOT_FIXTURE).len(),
        1,
        "without the trait the same root holds the creature"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_template_immune_to_stat_changes_takes_no_stat_aura() {
    let mut standalone = Standalone::start("template-immunity-mod-stat");
    let wolf = stage(&mut standalone);
    insert_debuff(&standalone, STAT_FIXTURE, A_MOD_STAT, 0);
    set_template_immunity_flags(&standalone, IMMUNITY_MOD_STAT);

    cast_go(&standalone, STAT_FIXTURE, wolf);
    assert!(auras(&standalone, wolf, STAT_FIXTURE).is_empty());

    set_template_immunity_flags(&standalone, 0);
    cast_go(&standalone, STAT_FIXTURE, wolf);
    assert_eq!(
        auras(&standalone, wolf, STAT_FIXTURE).len(),
        1,
        "without the flag the same debuff lands"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creatures_fire_melee_is_fire_damage_to_its_victim() {
    let mut standalone = Standalone::start("creature-melee-school");
    let wolf = stage(&mut standalone);
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET melee_school = {FIRE_SCHOOL} WHERE guid = {wolf}"
    ));
    let events = subscribe_with_fence(&standalone, &[SWING_EVENTS]);
    // Draws at the top of the Attack Table: a normal hit.
    standalone.assert_call(
        "debug_script_swing_draws",
        &[&wolf.to_string(), "[9999,9999,9999,9999]"],
    );
    standalone.assert_call("debug_engage", &[&wolf.to_string(), &PLAYER.to_string()]);
    let next_swing = |seen: usize| {
        standalone.force_melee_swing(wolf);
        standalone.assert_call("debug_advance_roll_batch", &["4"]);
        fence_subscription(&standalone, &events);
        let swings: Vec<_> = event_rows(&events, "game_combat_event_live")
            .into_iter()
            .filter(|row| row["attacker_guid"] == wolf.to_string())
            .collect();
        assert_eq!(swings.len(), seen + 1);
        swings[seen].clone()
    };

    let landed = next_swing(0);
    assert_ne!(landed["damage"], "0", "{landed:?}");
    assert_eq!(landed["resisted"], "0", "the Character has no resistance");
    assert_eq!(landed["school"], FIRE_SCHOOL.to_string());

    give_immunity_aura(&standalone, PLAYER, FIRE, SOURCE_SCHOOL_IMMUNITY);
    let before = health(&standalone, PLAYER);
    let immune = next_swing(1);
    assert_eq!(immune["hit_info"], HIT_INFO_IMMUNE);
    assert_eq!(health(&standalone, PLAYER), before);
}

fn insert_debuff(standalone: &Standalone, spell_id: u32, kind: u8, p0: i32) {
    insert_spell(
        standalone,
        spell_id,
        &[
            ("range_yd", &30),
            ("duration_ms", &30_000),
            ("is_negative", &true),
            ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
        ],
        &[
            ("kind", &kind),
            ("p_0", &p0),
            ("base_points", &-5),
            ("target", &T_TARGET_ENEMY),
        ],
    );
}

fn insert_poison(standalone: &Standalone) {
    insert_spell(
        standalone,
        POISON_FIXTURE,
        &[
            ("school_mask", &NATURE),
            ("dispel_type", &DISPEL_POISON),
            ("range_yd", &30),
            ("is_negative", &true),
            ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
        ],
        &[
            ("kind", &E_DAMAGE),
            ("base_points", &50),
            ("target", &T_TARGET_ENEMY),
        ],
    );
}

fn insert_threat_shot(standalone: &Standalone) {
    insert_spell(
        standalone,
        THREAT_FIXTURE,
        &[
            ("range_yd", &30),
            ("is_negative", &true),
            ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
        ],
        &[
            ("kind", &E_THREAT),
            ("base_points", &DISTRACTING_SHOT_THREAT),
            ("target", &T_TARGET_ENEMY),
        ],
    );
}

fn insert_feint(standalone: &Standalone, attributes_ex: u32) {
    insert_spell(
        standalone,
        FEINT_FIXTURE,
        &[
            ("range_yd", &30),
            ("is_negative", &true),
            ("attributes_ex", &attributes_ex),
            ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
        ],
        &[
            ("kind", &E_THREAT),
            ("base_points", &FEINT_THREAT),
            ("target", &T_TARGET_ENEMY),
        ],
    );
}

fn threat(standalone: &Standalone, wolf: u64) -> Option<i64> {
    standalone
        .query_rows(&format!(
            "SELECT threat FROM game_threat WHERE creature_guid = {wolf} AND source_guid = {PLAYER}"
        ))
        .first()
        .map(|row| row["threat"].parse().unwrap())
}

fn insert_spell(standalone: &Standalone, spell_id: u32, spell: &[Field], effect: &[Field]) {
    let name = format!("School immunity fixture {spell_id}");
    let mut spell_row: Vec<Field> = vec![("spell_id", &spell_id), ("name", &name)];
    spell_row.extend_from_slice(spell);
    standalone.insert_row("game_spell", &spell_row);
    let effect_id = packed_spell_effect_id(spell_id, 0);
    let mut effect_row: Vec<Field> = vec![("id", &effect_id), ("spell_id", &spell_id)];
    effect_row.extend_from_slice(effect);
    standalone.insert_row("game_spell_effect", &effect_row);
}

fn insert_frostbolt(standalone: &Standalone) {
    insert_spell(
        standalone,
        FROSTBOLT_FIXTURE,
        &[
            ("school_mask", &FROST),
            ("range_yd", &30),
            ("is_negative", &true),
            ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
        ],
        &[
            ("kind", &E_DAMAGE),
            ("base_points", &50),
            ("target", &T_TARGET_ENEMY),
        ],
    );
}

#[track_caller]
fn next_tick(standalone: &Standalone, wolf: u64) -> i64 {
    standalone
        .query_rows(&format!(
            "SELECT next_tick_micros FROM game_aura \
         WHERE target_guid = {wolf} AND spell_id = {FROST_DOT_FIXTURE}"
        ))
        .pop()
        .expect("the periodic damage aura remains active")["next_tick_micros"]
        .parse()
        .unwrap()
}

fn insert_heal(standalone: &Standalone, cost: u32) {
    insert_spell(
        standalone,
        HEAL_FIXTURE,
        &[
            ("school_mask", &HOLY),
            ("range_yd", &30),
            ("is_negative", &false),
            ("cost", &cost),
        ],
        &[
            ("kind", &E_HEAL),
            ("base_points", &500),
            ("target", &T_SELF),
        ],
    );
}

// A helpful Spell carries the immunity, as Divine Shield and Blessing of Protection do.
fn give_immunity_aura(standalone: &Standalone, unit: u64, school_mask: u32, source: i32) {
    insert_spell(
        standalone,
        IMMUNITY_FIXTURE,
        &[
            ("school_mask", &HOLY),
            ("duration_ms", &600_000),
            ("spell_level", &1),
        ],
        &[
            ("kind", &A_IMMUNITY),
            ("target", &T_SELF),
            ("p_0", &(school_mask as i32)),
            ("p_0_kind", &P_SCHOOL_MASK),
            ("p_1", &source),
        ],
    );
    standalone.assert_call(
        "debug_force_cast_at",
        &[
            &unit.to_string(),
            &IMMUNITY_FIXTURE.to_string(),
            &unit.to_string(),
        ],
    );
    assert_eq!(
        auras(standalone, unit, IMMUNITY_FIXTURE).len(),
        1,
        "the unit carries the immunity Aura"
    );
}

// An enemy area effect picks only hostile units, and the bare Standalone has no faction rows.
fn hostile_factions(standalone: &Standalone, wolves: &[u64]) {
    standalone.insert_rows(
        "game_faction_template",
        &[
            &[
                ("id", &PLAYER_FACTION),
                ("faction", &PLAYER_FACTION),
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
    let units = std::iter::once((PLAYER, PLAYER_FACTION))
        .chain(wolves.iter().map(|&wolf| (wolf, WOLF_FACTION)));
    for (guid, faction) in units {
        standalone.assert_sql(&format!(
            "UPDATE game_world_entity SET faction_template = {faction} WHERE guid = {guid}"
        ));
    }
}

fn cast_go(standalone: &Standalone, spell_id: u32, target: u64) -> support::Row {
    cast_go_by(standalone, PLAYER, spell_id, target)
}

fn cast_go_by(standalone: &Standalone, caster: u64, spell_id: u32, target: u64) -> support::Row {
    let events = subscribe_with_fence(
        standalone,
        &[&format!(
            "SELECT * FROM game_spell_cast_event_live WHERE spell_id = {spell_id} AND kind = 2"
        )],
    );
    standalone.assert_call(
        "debug_cast_at",
        &[
            &caster.to_string(),
            &spell_id.to_string(),
            &target.to_string(),
        ],
    );
    standalone.assert_call("debug_advance_virtual_clock", &["50000"]);
    fence_subscription(standalone, &events);
    event_rows(&events, "game_spell_cast_event_live")
        .pop()
        .expect("the cast completes")
}

fn auras(standalone: &Standalone, unit: u64, spell_id: u32) -> Vec<support::Row> {
    standalone.query_rows(&format!(
        "SELECT spell_id FROM game_aura WHERE target_guid = {unit} AND spell_id = {spell_id}"
    ))
}

fn stage(standalone: &mut Standalone) -> u64 {
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("install_guid_range", &["0"]);
    standalone.assert_call("debug_spawn_player_entity", &["1"]);
    standalone.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let wolf = spawn_wolf(standalone);
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET health = {PLAYER_HEALTH}, max_health = {PLAYER_HEALTH} \
         WHERE guid = {PLAYER}"
    ));
    standalone.insert_row(
        "game_conformance_swing_random",
        &[("character_guid", &1), ("state", &1)],
    );
    standalone.assert_call("debug_equip_weapon", &["1", &FIXTURE_BLADE.to_string()]);
    wolf
}

fn spawn_wolf(standalone: &Standalone) -> u64 {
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
    wolf
}

fn set_template_immunity_flags(standalone: &Standalone, flags: u32) {
    standalone.assert_sql(&format!(
        "UPDATE game_creature_template SET immunity_flags = {flags} \
         WHERE entry = {TEST_WOLF_ENTRY}"
    ));
}

fn set_template_creature_type(standalone: &Standalone, creature_type: u8) {
    standalone.assert_sql(&format!(
        "UPDATE game_creature_template SET creature_type = {creature_type} \
         WHERE entry = {TEST_WOLF_ENTRY}"
    ));
}

fn set_template_school_immunity(standalone: &Standalone, mask: u32) {
    standalone.assert_sql(&format!(
        "UPDATE game_creature_template SET school_immune_mask = {mask} \
         WHERE entry = {TEST_WOLF_ENTRY}"
    ));
}

// A fixed swing roll stream connects against a level 1 wolf, as in the damage shield test.
fn swing(standalone: &Standalone) {
    standalone
        .assert_sql("UPDATE game_conformance_swing_random SET state = 1 WHERE character_guid = 1");
    standalone.force_melee_swing(1);
    standalone.assert_call("debug_advance_roll_batch", &["4"]);
}

fn player_swings(
    events: &support::TableSubscription,
) -> Vec<std::collections::BTreeMap<String, String>> {
    event_rows(events, "game_combat_event_live")
        .into_iter()
        .filter(|row| row["attacker_guid"] == PLAYER.to_string())
        .collect()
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
fn a_hidden_trigger_against_an_immune_wolf_reports_the_miss_to_its_caster() {
    use lyracore_shared::spell::taxonomy::{CAST_FLAG_ALWAYS_HIT, E_TRIGGER};
    let mut shard = Standalone::start("school-immunity-invisible-trigger");
    let wolf = stage(&mut shard);
    hostile_factions(&shard, &[wolf]);
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([PLAYER]))
        .unwrap();
    insert_frostbolt(&shard);
    set_template_school_immunity(&shard, FROST);
    insert_spell(
        &shard,
        DEBUFF_FIXTURE,
        &[
            ("school_mask", &SHADOW),
            ("range_yd", &30),
            ("is_negative", &true),
            ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
        ],
        &[
            ("kind", &E_TRIGGER),
            ("target", &T_TARGET_ENEMY),
            ("trigger_spell", &FROSTBOLT_FIXTURE),
        ],
    );
    wire.drain_packets();
    let parent = cast_go(&shard, DEBUFF_FIXTURE, wolf);
    assert_eq!(parent["miss_info"], MISS_NONE);
    let expected =
        lyracore_protocol::codec::build_spell_log_miss(PLAYER, FROSTBOLT_FIXTURE, wolf, 7);
    let found = |p: &NativePacket| p.opcode == Some(0x24b) && p.body == expected;
    let deadline = Instant::now() + PACKET_WAIT;
    let mut packets = wire.wait_for_packets(Duration::from_secs(1)).unwrap();
    while !packets.iter().any(found) && Instant::now() < deadline {
        packets.extend(wire.wait_for_packets(Duration::from_secs(1)).unwrap());
    }
    assert_eq!(packets.iter().filter(|p| found(p)).count(), 1);
    assert_eq!(health(&shard, wolf), WOLF_HEALTH);
}
