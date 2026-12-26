mod support;

use lyracore_package_delta::{fixture_ids::TEST_WOLF_ENTRY, packed_spell_effect_id};
use lyracore_shared::spell::taxonomy::{E_SUMMON_TOTEM, P_ENTRY, TOTEM_TYPE, T_SELF};
use support::{poll_until, Standalone, POLL_TIMEOUT};

fn cast(shard: &Standalone, owner: u64, spell: u32) {
    shard.assert_call(
        "debug_force_cast_at",
        &[&owner.to_string(), &spell.to_string(), &owner.to_string()],
    );
}

fn occupants(shard: &Standalone, owner: u64) -> Vec<(u32, u64)> {
    let mut rows: Vec<_> = shard
        .query_rows(&format!(
            "SELECT guid, health, max_health, level, faction_template FROM game_world_entity \
             WHERE owner_guid = {owner} AND entry = {TEST_WOLF_ENTRY}"
        ))
        .into_iter()
        .map(|row| {
            assert_eq!(row["health"], row["max_health"]);
            assert_eq!(row["level"], "37");
            assert_eq!(row["faction_template"], "1");
            (row["health"].parse().unwrap(), row["guid"].parse().unwrap())
        })
        .collect();
    rows.sort_unstable();
    rows
}

fn assert_removed(shard: &Standalone, guid: u64) {
    for table in [
        "game_creature_ai_summon_expiry",
        "game_creature_ai_summon_origin",
    ] {
        assert!(shard
            .query_rows(&format!(
                "SELECT creature_guid FROM {table} WHERE creature_guid = {guid}"
            ))
            .is_empty());
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_totem_replaces_only_its_owners_element_and_expires_independently() {
    let mut shard = Standalone::start("totem-summon");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET creature_type = {TOTEM_TYPE} WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    shard.assert_call(
        "debug_create_package_character",
        &[r#""totem-test""#, r#""Totemist""#, "1", "1"],
    );
    let other: u64 = shard.query_rows("SELECT guid FROM game_character WHERE name = 'Totemist'")[0]
        ["guid"]
        .parse()
        .unwrap();
    for owner in [1, other] {
        shard.assert_call("debug_spawn_player_entity", &[&owner.to_string()]);
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET level = 37, faction_template = 1 WHERE guid = {owner}"
        ));
    }
    // Identical entries in different slots distinguish slot replacement from entry replacement.
    const FIRE: u32 = 5_153_401;
    const EARTH: u32 = FIRE + 1;
    const REPLACEMENT: u32 = FIRE + 2;
    for (spell, slot, health, duration) in [
        (FIRE, 0, 5, 600_000),
        (EARTH, 1, 50, 600_000),
        (REPLACEMENT, 0, 10, 5_000),
    ] {
        summon_spell(&shard, spell, slot, health, duration);
    }
    cast(&shard, 1, FIRE);
    cast(&shard, 1, EARTH);
    cast(&shard, other, FIRE);
    let first = occupants(&shard, 1);
    let second = occupants(&shard, other);
    assert_eq!(first.len(), 2);
    assert_eq!((first[0].0, first[1].0), (5, 50));
    assert_eq!(second.len(), 1);

    cast(&shard, 1, REPLACEMENT);
    let replaced = occupants(&shard, 1);
    assert_eq!(replaced.len(), 2);
    assert_eq!(replaced[0].0, 10);
    assert_ne!(replaced[0].1, first[0].1);
    assert_eq!(replaced[1], first[1]);
    assert_removed(&shard, first[0].1);
    assert!(poll_until(POLL_TIMEOUT, || occupants(&shard, 1) == [first[1]]));
    assert_removed(&shard, replaced[0].1);
    assert_eq!(occupants(&shard, other), second);

    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET dead = true, health = 0 WHERE guid = {other}"
    ));
    assert!(poll_until(POLL_TIMEOUT, || occupants(&shard, other).is_empty()));
    assert_removed(&shard, second[0].1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_summoned_totem_has_no_base_avoidance_whatever_its_template_type() {
    const SUMMON: u32 = 5_153_421;
    let mut shard = Standalone::start("totem-avoidance");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "2"],
    );
    summon_spell(&shard, SUMMON, 0, 5, 600_000);
    cast(&shard, 1, SUMMON);
    shard.assert_sql(
        "UPDATE game_world_entity SET level = 60, x = 0, y = 0, orientation = 0 WHERE guid = 1",
    );
    // Skill equal to the target's keeps the base chances; a deficit adds dodge on top of any base.
    shard.assert_call("debug_set_skill", &["1", "162", "300"]);
    shard.assert_call("debug_set_skill", &["1", "95", "300"]);
    let avoidance = |owner: u64| {
        let guid = &shard.query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND owner_guid = {owner}"
        ))[0]["guid"];
        // Parry and block need the defender to face the attacker.
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET simulation_indexed = false, level = 60, x = 2, y = 0, orientation = 3.1415927 WHERE guid = {guid}"
        ));
        shard.assert_call("debug_compute_swing", &["1", guid]);
        let row = &shard.query_rows("SELECT * FROM game_debug_readout WHERE key = 'swing'")[0];
        ["dodge_bp", "parry_bp", "block_bp"].map(|field| row[field].parse::<u32>().unwrap())
    };
    assert_eq!(avoidance(0), [500, 500, 500]);
    assert_eq!(avoidance(1), [0, 0, 0]);
}

fn summon_spell(shard: &Standalone, spell: u32, slot: i32, health: i32, duration: u32) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &"Elemental totem fixture"),
            ("duration_ms", &duration),
            ("max_duration_ms", &duration),
            ("school_mask", &1),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell, 0)),
            ("spell_id", &spell),
            ("kind", &E_SUMMON_TOTEM),
            ("base_points", &health),
            ("die_sides", &1),
            ("target", &T_SELF),
            ("p_0", &TEST_WOLF_ENTRY),
            ("p_0_kind", &P_ENTRY),
            ("p_1", &slot),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_passive_totem_pulses_and_replacement_starts_a_timed_attack() {
    use lyracore_shared::spell::taxonomy::{
        A_MOD_STAT, A_PERIODIC_SELF_TRIGGER, CAST_FLAG_ALWAYS_HIT, CAST_FLAG_AREA_AURA, E_DAMAGE,
        E_TRIGGER, T_TARGET_ENEMY,
    };
    const SUMMON: u32 = 5_153_411;
    const PULSE: u32 = SUMMON + 1;
    const CHILD: u32 = SUMMON + 2;
    const BOLT: u32 = SUMMON + 3;
    const PARTY: u32 = SUMMON + 4;
    let mut shard = Standalone::start("totem-spells");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "12"],
    );
    let enemy = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND owner_guid = 0"
    ))[0]["guid"]
        .clone();
    for (id, group, enemy_group) in [(50901, 1, 2), (50902, 2, 1)] {
        shard.insert_row(
            "game_faction_template",
            &[
                ("id", &id),
                ("faction", &id),
                ("faction_group", &group),
                ("friend_group", &group),
                ("enemy_group", &enemy_group),
            ],
        );
    }
    shard.assert_sql(
        "UPDATE game_world_entity SET level = 37, faction_template = 50901 WHERE guid = 1",
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = 50902, health = 5000, max_health = 5000 WHERE guid = {enemy}"
    ));
    summon_spell(&shard, SUMMON, 0, 5, 600_000);
    for (spell, name, kind, period, child, cast_ms, target) in [
        (PARTY, "Party strength", A_MOD_STAT, 0, 0, 0, T_SELF),
        (PULSE, "Totem pulse", E_TRIGGER, 500, CHILD, 0, T_SELF),
        (CHILD, "Pulse marker", A_MOD_STAT, 0, 0, 0, T_SELF),
        (BOLT, "Totem bolt", E_DAMAGE, 0, 0, 1500, T_TARGET_ENEMY),
    ] {
        let flags = if spell == PARTY {
            CAST_FLAG_AREA_AURA
        } else {
            CAST_FLAG_ALWAYS_HIT
        };
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &name),
                ("duration_ms", &600_000),
                ("school_mask", &4),
                ("gcd_ms", &0),
                ("cast_time_ms", &cast_ms),
                ("range_yd", &25),
                ("is_negative", &(spell == BOLT)),
                ("cast_flags", &flags),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, 0)),
                ("spell_id", &spell),
                ("kind", &kind),
                ("base_points", &10),
                ("die_sides", &1),
                ("target", &target),
                ("radius_yd", &20.0),
                ("period_ms", &period),
                ("trigger_spell", &child),
            ],
        );
    }
    let summon = |spell| {
        shard.assert_sql(&format!(
            "UPDATE game_creature_template SET totem_spell_id = {spell} WHERE entry = {TEST_WOLF_ENTRY}"
        ));
        cast(&shard, 1, SUMMON);
        shard.query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND owner_guid = 1"
        ))[0]["guid"]
            .clone()
    };
    let party = summon(PARTY);
    let copy = format!("SELECT id FROM game_aura WHERE caster_guid = {party} AND target_guid = 1 AND spell_id = {PARTY}");
    assert!(poll_until(POLL_TIMEOUT, || !shard
        .query_rows(&copy)
        .is_empty()));
    let passive = summon(PULSE);
    assert!(shard.query_rows(&copy).is_empty());
    let held = format!("SELECT spell_id FROM game_aura WHERE caster_guid = {passive}");
    assert_eq!(
        shard
            .query_rows(&format!(
                "{held} AND spell_id = {PULSE} AND eff_kind = {A_PERIODIC_SELF_TRIGGER}"
            ))
            .len(),
        1
    );
    assert!(poll_until(POLL_TIMEOUT, || !shard
        .query_rows(&format!(
            "{held} AND spell_id = {CHILD} AND target_guid = {passive}"
        ))
        .is_empty()));
    let active = summon(BOLT);
    assert!(shard.query_rows(&held).is_empty());
    let pending = format!(
        "SELECT spell_id FROM game_pending_cast WHERE caster_guid = {active} \
         AND target_guid = {enemy} AND spell_id = {BOLT}"
    );
    assert!(poll_until(POLL_TIMEOUT, || !shard
        .query_rows(&pending)
        .is_empty()));
    assert!(poll_until(POLL_TIMEOUT, || !shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE guid = {enemy} AND health < 5000"
        ))
        .is_empty()));
    assert!(shard
        .query_rows(&format!(
            "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {active}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn world_wards_do_not_replace_one_another() {
    let mut shard = Standalone::start("world-wards");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.insert_row(
        "game_creature_template",
        &[
            ("entry", &6386),
            ("name", &"Ward"),
            ("level", &20),
            ("max_level", &20),
            ("health", &100),
            ("max_level_health", &100),
            ("scale", &1),
            ("faction_template", &14),
            ("base_attack_time_ms", &2000),
            ("creature_type", &TOTEM_TYPE),
        ],
    );
    summon_spell(&shard, 8832, 4, 5, 20000);
    shard.assert_sql("UPDATE game_spell_effect SET p_0 = 6386 WHERE spell_id = 8832");
    cast(&shard, 1, 8832);
    cast(&shard, 1, 8832);
    assert_eq!(
        shard
            .query_rows("SELECT guid FROM game_world_entity WHERE owner_guid = 1 AND entry = 6386")
            .len(),
        2
    );
}
