mod support;

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use lyracore_package_delta::fixture_ids::RECRUITS_TUNIC;
use lyracore_package_delta::{packed_form_spell_id, packed_spell_form_id};
use lyracore_protocol::codec::update_mask::{idx, UpdateMaskValues};
use lyracore_shared::spell::taxonomy::*;
use serde_json::json;
use support::{actor, number, ReducerConnection, Row, Standalone};

const WARRIOR: &str = "1";
const BATTLE_STANCE: u32 = 2457;
const DEFENSIVE_STANCE: u32 = 71;
const BERSERKER_STANCE: u32 = 2458;
const BATTLE_PASSIVE: u32 = 21156;
const DEFENSIVE_PASSIVE: u32 = 7376;
const BERSERKER_PASSIVE: u32 = 7381;
const TACTICAL_MASTERY: u32 = 12295;
const PERMANENT_MS: u64 = 4294967295;
const RAGE: u8 = 1;

fn insert_spell(
    shard: &Standalone,
    spell: u32,
    name: &str,
    (attributes, attributes_ex_3, cast_flags): (u32, u32, u32),
    effects: &[(u8, i32, i32, u8)],
) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &name),
            ("duration_ms", &PERMANENT_MS),
            ("school_mask", &1),
            ("gcd_ms", &0),
            ("attributes", &attributes),
            ("attributes_ex_3", &attributes_ex_3),
            ("cast_flags", &cast_flags),
        ],
    );
    for (index, (kind, amount, parameter, parameter_kind)) in effects.iter().copied().enumerate() {
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &((spell as u64) << 2 | index as u64)),
                ("spell_id", &spell),
                ("effect_index", &index),
                ("kind", &kind),
                ("base_points", &amount),
                ("target", &T_SELF),
                ("p_0", &parameter),
                ("p_0_kind", &parameter_kind),
            ],
        );
    }
}

/// Writes a spell's Form Set, keeping its verbatim DBC masks in step.
fn require_forms(shard: &Standalone, spell: u32, required: &[u32], excluded: &[u32]) {
    let mask = |forms: &[u32]| forms.iter().fold(0u32, |mask, form| mask | 1 << (form - 1));
    shard.assert_sql(&format!(
        "UPDATE game_spell SET form_mask = {}, form_exclude = {} WHERE spell_id = {spell}",
        mask(required),
        mask(excluded)
    ));
    for (forms, excluded) in [(required, false), (excluded, true)] {
        for &form in forms {
            shard.insert_row(
                "game_spell_form",
                &[
                    ("id", &packed_spell_form_id(spell, form)),
                    ("spell_id", &spell),
                    ("form_id", &form),
                    ("excluded", &excluded),
                ],
            );
        }
    }
}

fn shard_without_forms(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    // Changing class leaves the original Northshire home valid on the world map.
    shard.insert_row(
        "game_map",
        &[("id", &0), ("map_type", &0), ("name", &"Eastern Kingdoms")],
    );
    shard
}

fn fixture(name: &str) -> Standalone {
    let shard = shard_without_forms(name);
    shard.assert_call("debug_seed_warrior_forms", &[]);
    shard
}

/// A level 20 warrior body that left the Battle Stance every loaded warrior holds.
fn spawned(name: &str) -> Standalone {
    let shard = fixture(name);
    shard.assert_call("debug_spawn_player_entity", &[WARRIOR]);
    shard.assert_call("debug_set_level", &[WARRIOR, "20"]);
    shard.assert_call(
        "debug_shed_spell_auras",
        &[WARRIOR, &BATTLE_STANCE.to_string()],
    );
    shard
}

/// Enters the world through a native World Session, as a client login does.
fn log_in(shard: &Standalone, server_seed: u32) -> ReducerConnection {
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([server_seed]))
        .unwrap();
    wire.call("debug_native_enter_world", json!([1])).unwrap();
    wire
}

fn ready(shard: &Standalone) {
    shard.assert_sql("DELETE FROM game_global_cooldown WHERE caster_guid = 1");
    shard.assert_sql("DELETE FROM game_spell_cd WHERE caster_guid = 1");
}

fn cast(shard: &Standalone, spell: u32) {
    ready(shard);
    shard.assert_call("debug_force_cast", &[WARRIOR, &spell.to_string()]);
}

fn warrior(shard: &Standalone) -> Row {
    shard
        .query_rows("SELECT * FROM game_world_entity WHERE guid = 1")
        .remove(0)
}

fn client_form(shard: &Standalone) -> u32 {
    number::<u32>(&warrior(shard), "unit_bytes_1") >> 16 & 0xFF
}

fn aura_spells(shard: &Standalone) -> BTreeSet<u32> {
    shard
        .query_rows("SELECT spell_id FROM game_aura WHERE target_guid = 1")
        .iter()
        .map(|row| number(row, "spell_id"))
        .collect()
}

fn shapeshift_spells(shard: &Standalone) -> Vec<u32> {
    shard
        .query_rows(&format!(
            "SELECT spell_id FROM game_aura WHERE target_guid = 1 AND eff_kind = {A_SHAPESHIFT}"
        ))
        .iter()
        .map(|row| number(row, "spell_id"))
        .collect()
}

fn sheet(shard: &Standalone) -> Row {
    warrior(shard)
        .into_iter()
        .filter(|(column, _)| {
            column.starts_with("sheet_")
                || ["armor", "max_health", "max_power", "run_speed_mult_bp"]
                    .contains(&column.as_str())
        })
        .collect()
}

fn set_rage(shard: &Standalone, rage: u32) {
    shard.assert_call("debug_set_power", &[WARRIOR, &rage.to_string()]);
}

fn rage(shard: &Standalone) -> u32 {
    number(&warrior(shard), "power")
}

fn enter(shard: &Standalone, stance: u32) {
    cast(shard, stance);
    assert_eq!(shapeshift_spells(shard), vec![stance]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn every_form_projects_its_rules_and_leaving_it_restores_the_unit() {
    let shard = spawned("forms-shared-contract");
    let forms = shard.query_rows("SELECT * FROM game_form");
    assert!(!forms.is_empty());
    let passives_of = |form: &str| -> BTreeSet<u32> {
        shard
            .query_rows(&format!(
                "SELECT spell_id FROM game_form_spell WHERE form_id = {form}"
            ))
            .iter()
            .map(|row| number(row, "spell_id"))
            .collect()
    };
    let all_passives: BTreeSet<u32> = forms
        .iter()
        .flat_map(|form| passives_of(&form["form_id"]))
        .collect();
    let unit_power_type = number::<u32>(&warrior(&shard), "unit_bytes_0") >> 24;
    for form in &forms {
        let spell: u32 = number(form, "spell_id");
        let baseline = sheet(&shard);
        assert!(shapeshift_spells(&shard).is_empty());

        set_rage(&shard, 600);
        enter(&shard, spell);
        assert_eq!(client_form(&shard), number::<u32>(form, "client_form"));
        let passives = passives_of(&form["form_id"]);
        let held = aura_spells(&shard);
        assert!(passives.is_subset(&held), "{form:?} holds {held:?}");
        assert!(held
            .intersection(&all_passives)
            .all(|p| passives.contains(p)));
        let expected_rage = if number::<u32>(form, "power_type") != unit_power_type {
            600
        } else {
            match number::<u8>(form, "power_on_entry") {
                0 => 600,
                // Zero, and keeping up to a retained amount the unit does not have.
                1 | 2 => 0,
                rule => panic!("Form {form:?} has unknown power rule {rule}"),
            }
        };
        assert_eq!(rage(&shard), expected_rage, "{form:?}");
        set_rage(&shard, 600);
        enter(&shard, spell);
        assert_eq!(rage(&shard), expected_rage, "recasting {form:?}");

        for other in forms
            .iter()
            .filter(|other| other["form_id"] != form["form_id"])
        {
            enter(&shard, number(other, "spell_id"));
            let held = aura_spells(&shard);
            assert!(held.is_disjoint(&passives), "{other:?} holds {held:?}");
            assert!(
                passives_of(&other["form_id"]).is_subset(&held),
                "{other:?} after {form:?} holds {held:?}"
            );
        }
        enter(&shard, spell);
        assert!(passives.is_subset(&aura_spells(&shard)), "back to {form:?}");

        shard.assert_call("debug_shed_spell_auras", &[WARRIOR, &spell.to_string()]);
        assert!(shapeshift_spells(&shard).is_empty());
        assert_eq!(client_form(&shard), 0);
        assert!(aura_spells(&shard).is_disjoint(&all_passives));
        assert_eq!(sheet(&shard), baseline, "leaving {form:?}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_warrior_without_a_stance_enters_the_world_in_battle_stance() {
    let shard = fixture("forms-default-stance");
    let _wire = log_in(&shard, 42);
    let timers = shard.query_rows("SELECT category, category_ready_micros FROM game_spell_cd WHERE caster_guid = 1 AND spell_id = 2457");
    assert_eq!(timers.len(), 1);
    assert_eq!(timers[0]["category"], "47");
    assert!(timers[0]["category_ready_micros"].parse::<i64>().unwrap() > 0);
    assert_eq!(shapeshift_spells(&shard), vec![BATTLE_STANCE]);
    assert!(aura_spells(&shard).contains(&BATTLE_PASSIVE));
    assert_eq!(client_form(&shard), 17);
    let slot = |spell: u32| -> u32 {
        number(
            &shard.query_rows(&format!(
                "SELECT slot FROM game_aura WHERE target_guid = 1 AND spell_id = {spell}"
            ))[0],
            "slot",
        )
    };
    assert_ne!(slot(BATTLE_STANCE), 255, "peers see the stance Aura");
    assert_eq!(slot(BATTLE_PASSIVE), 255, "the passive stays hidden");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_stance_survives_logout() {
    let shard = fixture("forms-logout");
    let _first = log_in(&shard, 42);
    enter(&shard, DEFENSIVE_STANCE);
    shard.assert_call("debug_logout_character", &[WARRIOR]);
    let _second = log_in(&shard, 43);
    assert_eq!(shapeshift_spells(&shard), vec![DEFENSIVE_STANCE]);
    let held = aura_spells(&shard);
    assert!(held.contains(&DEFENSIVE_PASSIVE) && !held.contains(&BATTLE_PASSIVE));
    assert_eq!(client_form(&shard), 18);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_stance_and_its_passive_survive_death() {
    let shard = spawned("forms-death");
    enter(&shard, BERSERKER_STANCE);
    shard.assert_call("debug_set_health", &[WARRIOR, "0"]);
    assert_eq!(warrior(&shard)["dead"], "true");
    assert_eq!(shapeshift_spells(&shard), vec![BERSERKER_STANCE]);
    assert!(aura_spells(&shard).contains(&BERSERKER_PASSIVE));
    assert_eq!(client_form(&shard), 19);
}

// Dispel is not tested: `dispel_target` skips every spell with dispel type 0, as the stances are.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_stance_cannot_be_cancelled() {
    const BUFF: u32 = 5090996;
    let shard = fixture("forms-no-cancel");
    let mut wire = log_in(&shard, 42);
    insert_spell(
        &shard,
        BUFF,
        "Cancellable buff",
        (0, 0, 0),
        &[(A_FLAG, 0, 0, P_FLAG)],
    );
    cast(&shard, BUFF);
    let cancel = |wire: &mut ReducerConnection, spell: u32| {
        let _ = wire.call(
            "native_world_receive",
            json!([0x136u32, spell.to_le_bytes().to_vec()]),
        );
    };
    cancel(&mut wire, BUFF);
    assert!(
        !aura_spells(&shard).contains(&BUFF),
        "the request cancels an ordinary buff"
    );
    cancel(&mut wire, BATTLE_STANCE);
    assert_eq!(shapeshift_spells(&shard), vec![BATTLE_STANCE]);
    assert!(aura_spells(&shard).contains(&BATTLE_PASSIVE));
}

fn wolf(shard: &Standalone) -> String {
    support::wolves_beside(shard, WARRIOR, &[3.0]).remove(0)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn each_stance_scales_the_threat_its_passive_names() {
    const MARK: u32 = 5090991;
    let shard = spawned("forms-threat");
    shard.assert_sql("UPDATE game_world_entity SET godmode = true WHERE guid = 1");
    let wolf = wolf(&shard);
    insert_spell(
        &shard,
        MARK,
        "Threat mark",
        (0, 0, CAST_FLAG_ALWAYS_HIT),
        &[(A_FLAG, 0, 0, P_FLAG)],
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell SET is_negative = true, range_yd = 30 WHERE spell_id = {MARK}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET target = {T_TARGET_ENEMY} WHERE spell_id = {MARK}"
    ));
    shard.insert_row(
        "game_spell_threat",
        &[
            ("spell_id", &MARK),
            ("threat", &100),
            ("multiplier", &1.0),
            ("inverse_effect_mask", &0),
        ],
    );
    let threat = || -> i64 {
        shard
            .query_rows(&format!(
                "SELECT threat FROM game_threat WHERE creature_guid = {wolf} AND source_guid = 1"
            ))
            .first()
            .map_or(0, |row| number(row, "threat"))
    };
    let mark = || {
        let before = threat();
        ready(&shard);
        shard.assert_call("debug_force_cast_at", &[WARRIOR, &MARK.to_string(), &wolf]);
        threat() - before
    };
    // The stance passive scales the mark's flat table threat of 100.
    assert_eq!(mark(), 100);
    for (stance, expected) in [
        (BATTLE_STANCE, 80),
        (DEFENSIVE_STANCE, 130),
        (BERSERKER_STANCE, 80),
    ] {
        enter(&shard, stance);
        assert_eq!(mark(), expected, "stance {stance}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn defensive_and_berserker_stance_change_damage_taken_and_done() {
    let shard = spawned("forms-damage");
    let wolf = wolf(&shard);
    let taken = || -> i32 {
        shard.assert_call("debug_compute_swing", &[&wolf, WARRIOR]);
        number(
            &shard
                .query_rows("SELECT damage_taken_pct FROM game_debug_readout WHERE key = 'swing'")
                [0],
            "damage_taken_pct",
        )
    };
    let dealt_max = || -> u32 { number(&warrior(&shard), "sheet_dmg_max") };
    shard.assert_sql("UPDATE game_world_entity SET strength = 2000 WHERE guid = 1");
    enter(&shard, BATTLE_STANCE);
    shard.assert_call(
        "debug_shed_spell_auras",
        &[WARRIOR, &BATTLE_STANCE.to_string()],
    );
    let unshifted = dealt_max();
    assert!(
        unshifted >= 100,
        "a 1% step must be visible, got {unshifted}"
    );
    assert_eq!(taken(), 0);
    enter(&shard, BATTLE_STANCE);
    assert_eq!((taken(), dealt_max()), (0, unshifted));
    enter(&shard, DEFENSIVE_STANCE);
    assert_eq!(taken(), -10);
    let defensive = dealt_max() as f32;
    assert!(
        (defensive - unshifted as f32 * 0.9).abs() <= 1.0,
        "Defensive Stance deals 90% of {unshifted}, got {defensive}"
    );
    enter(&shard, BERSERKER_STANCE);
    assert_eq!((taken(), dealt_max()), (10, unshifted));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn berserker_stance_adds_three_percent_crit() {
    let shard = spawned("forms-crit");
    let crit = || -> u32 { number(&warrior(&shard), "sheet_crit_bp") };
    let unshifted = crit();
    enter(&shard, BATTLE_STANCE);
    assert_eq!(crit(), unshifted);
    enter(&shard, BERSERKER_STANCE);
    assert_eq!(crit(), unshifted + 300);
    enter(&shard, DEFENSIVE_STANCE);
    assert_eq!(crit(), unshifted);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn tactical_mastery_keeps_rage_through_a_stance_change() {
    let shard = spawned("forms-tactical-mastery");
    enter(&shard, BATTLE_STANCE);
    set_rage(&shard, 800);
    enter(&shard, DEFENSIVE_STANCE);
    assert_eq!(rage(&shard), 0);
    insert_spell(
        &shard,
        TACTICAL_MASTERY,
        "Tactical Mastery",
        (0, 0, 0),
        &[(A_FORM_POWER_RETAINED, 500, i32::from(RAGE), P_POWER_TYPE)],
    );
    cast(&shard, TACTICAL_MASTERY);
    // Rage decays out of combat, so the warrior stays in combat for exact readings.
    let unit_flags = number::<u32>(&warrior(&shard), "unit_flags")
        | lyracore_shared::constants::unit_flags::IN_COMBAT;
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {unit_flags}, combat_until_ms = {} \
         WHERE guid = {WARRIOR}",
        u64::MAX
    ));
    set_rage(&shard, 1000);
    enter(&shard, BERSERKER_STANCE);
    assert_eq!(rage(&shard), 500);
    set_rage(&shard, 450);
    enter(&shard, BATTLE_STANCE);
    assert_eq!(rage(&shard), 450);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_cast_gate_reads_the_spell_form_set() {
    const BATTLE_ONLY: u32 = 5090992;
    const NOT_IN_DEFENSIVE: u32 = 5090993;
    let shard = spawned("forms-cast-gate");
    for (spell, required, excluded) in [
        (BATTLE_ONLY, &[17][..], &[][..]),
        (NOT_IN_DEFENSIVE, &[][..], &[18][..]),
    ] {
        insert_spell(&shard, spell, "Gated", (0, 0, 0), &[(A_FLAG, 0, 0, P_FLAG)]);
        require_forms(&shard, spell, required, excluded);
    }
    let casts = |spell: u32| {
        ready(&shard);
        shard
            .call("debug_force_cast", &[WARRIOR, &spell.to_string()])
            .status
            .success()
    };
    assert!(
        !casts(BATTLE_ONLY),
        "a Battle Stance ability needs the stance"
    );
    assert!(casts(NOT_IN_DEFENSIVE));
    enter(&shard, BATTLE_STANCE);
    assert!(casts(BATTLE_ONLY));
    enter(&shard, DEFENSIVE_STANCE);
    assert!(!casts(BATTLE_ONLY));
    assert!(!casts(NOT_IN_DEFENSIVE));
}

const PACKAGE_FORM: u32 = 18_000_001;
const PACKAGE_SHIFT: u32 = 6_000_001;
const PACKAGE_PASSIVE: u32 = 6_000_002;
const PACKAGE_ABILITY: u32 = 6_000_003;
const PACKAGE_CLIENT_FORM: u32 = 5;

fn package_spell_claims(spell: u32, name: &str, attributes: u32, effect: (u8, i32, u8)) -> String {
    let (kind, parameter, parameter_kind) = effect;
    let u8_ = |value: u8| json!({"type": "u8", "value": value});
    let u32_ = |value: u32| json!({"type": "u32", "value": value});
    let i32_ = |value: i32| json!({"type": "i32", "value": value});
    let spell_row = json!({
        "name": {"type": "string", "value": name},
        "power_type": u8_(RAGE), "cost": u32_(0), "cast_time_ms": u32_(0), "gcd_ms": u32_(0),
        "cooldown_ms": u32_(0), "range_yd": u32_(0), "duration_ms": u32_(PERMANENT_MS as u32),
        "school_mask": u8_(1), "dispel_type": u8_(0), "mechanic": u8_(0), "max_stacks": u8_(0),
        "aura_interrupt": {"type": "u16", "value": 0}, "attributes": u32_(attributes),
        "spell_level": u8_(1), "max_level": u8_(0),
        "is_negative": {"type": "bool", "value": false}, "cast_flags": u32_(0),
        "stances": u8_(0), "family_name": u8_(0), "family_flags": {"type": "u64", "value": "0"},
        "proc_flags": u32_(0), "proc_chance": u8_(0), "proc_charges": u8_(0),
    });
    let effect_row = json!({
        "kind": u8_(kind), "base_points": i32_(0), "die_sides": i32_(0),
        "per_level": {"type": "f32", "value": 0.0}, "period_ms": u32_(0), "target": u8_(T_SELF),
        "radius_yd": {"type": "f32", "value": 0.0}, "chain_targets": u8_(0),
        "trigger_spell": u32_(0), "effect_mechanic": u8_(0), "p0": i32_(parameter),
        "p0_kind": u8_(parameter_kind), "p1": i32_(0), "script_id": u32_(0),
        "enters_combat": {"type": "bool", "value": false},
    });
    [
        json!({"table": "game_spell", "key": {"spell_id": spell}, "operation": "insert",
               "fields": spell_row}),
        json!({"table": "game_spell_effect", "key": {"spell_id": spell, "effect_index": 0},
               "operation": "insert", "fields": effect_row}),
    ]
    .map(|claim| claim.to_string())
    .join(",")
}

fn apply_package_form(shard: &Standalone) {
    apply_package_form_with_passive(shard, 0x0005_00D0, json!({}), &[]);
}

/// Applies the Package Form with its passive's attributes and claimed columns, and extra claims.
fn apply_package_form_with_passive(
    shard: &Standalone,
    passive_attributes: u32,
    passive_fields: serde_json::Value,
    extra_claims: &[String],
) {
    let form = json!({"table": "game_form", "key": {"form_id": PACKAGE_FORM},
    "operation": "insert", "fields": {
        "name": {"type": "string", "value": "Kindled Aspect"},
        "spell_id": {"type": "u32", "value": PACKAGE_SHIFT},
        "acts_as_shapeshifted": {"type": "bool", "value": true},
        "power_type": {"type": "u8", "value": RAGE},
        "power_on_entry": {"type": "u8", "value": 1},
        "default_for_class": {"type": "u8", "value": 0},
        "client_form": {"type": "u8", "value": PACKAGE_CLIENT_FORM},
    }});
    let passive = json!({"table": "game_form_spell",
        "key": {"form_id": PACKAGE_FORM, "spell_id": PACKAGE_PASSIVE},
        "operation": "insert", "fields": passive_fields});
    let form_set = json!({"table": "game_spell_form",
        "key": {"spell_id": PACKAGE_ABILITY, "form_id": PACKAGE_FORM},
        "operation": "insert", "fields": {"excluded": {"type": "bool", "value": false}}});
    let claims = [
        package_spell_claims(
            PACKAGE_SHIFT,
            "Kindled Aspect",
            0,
            (A_SHAPESHIFT, PACKAGE_FORM as i32, P_FORM),
        ),
        package_spell_claims(
            PACKAGE_PASSIVE,
            "Kindled Aspect Passive",
            passive_attributes,
            (A_FLAG, 0, P_FLAG),
        ),
        package_spell_claims(PACKAGE_ABILITY, "Kindled Strike", 0, (A_FLAG, 0, P_FLAG)),
        form.to_string(),
        passive.to_string(),
        form_set.to_string(),
    ]
    .into_iter()
    .chain(extra_claims.iter().cloned())
    .collect::<Vec<_>>()
    .join(",");
    let artifact = format!(
        r#"{{"version":1,"package":"example.aspect","source_hash":"{}","claims":[{claims}]}}"#,
        "0".repeat(64)
    );
    shard.assert_call(
        "apply_package_deltas",
        &[&json!("spell").to_string(), &json!(artifact).to_string()],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_package_form_projects_its_passives_and_gates_its_spells() {
    let shard = spawned("forms-package");
    apply_package_form(&shard);
    let casts = |spell: u32| {
        ready(&shard);
        shard
            .call("debug_force_cast", &[WARRIOR, &spell.to_string()])
            .status
            .success()
    };
    assert!(
        !casts(PACKAGE_ABILITY),
        "the ability needs the Package Form"
    );

    set_rage(&shard, 600);
    enter(&shard, PACKAGE_SHIFT);
    assert_eq!(client_form(&shard), PACKAGE_CLIENT_FORM);
    assert!(aura_spells(&shard).contains(&PACKAGE_PASSIVE));
    assert_eq!(rage(&shard), 0, "the Form's power rule zeroes rage");
    assert!(casts(PACKAGE_ABILITY));

    shard.assert_call(
        "debug_shed_spell_auras",
        &[WARRIOR, &PACKAGE_SHIFT.to_string()],
    );
    assert!(shapeshift_spells(&shard).is_empty());
    assert_eq!(client_form(&shard), 0);
    assert!(!aura_spells(&shard).contains(&PACKAGE_PASSIVE));
    assert!(!casts(PACKAGE_ABILITY));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_package_form_passive_that_requires_a_known_spell_comes_once_the_unit_knows_it() {
    const PACKAGE_TALENT: u32 = 6_000_004;
    let shard = spawned("forms-package-required-spell");
    apply_package_form_with_passive(
        &shard,
        0,
        json!({"required_spell": {"type": "u32", "value": PACKAGE_TALENT}}),
        &[package_spell_claims(
            PACKAGE_TALENT,
            "Kindled Instinct",
            0x0005_00D0,
            (A_FLAG, 0, P_FLAG),
        )],
    );
    enter(&shard, PACKAGE_SHIFT);
    assert!(!aura_spells(&shard).contains(&PACKAGE_PASSIVE));
    leave_package_form(&shard);

    shard.assert_call("debug_learn_spell", &[WARRIOR, &PACKAGE_TALENT.to_string()]);
    enter(&shard, PACKAGE_SHIFT);
    assert!(
        aura_spells(&shard).contains(&PACKAGE_PASSIVE),
        "a passive with a condition may name a permanent spell that is not passive"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_package_forms_fallback_byte_never_stands_for_a_druid_form() {
    const MAUL: u32 = 6807;
    let shard = fixture("forms-package-fallback");
    shard.assert_sql("UPDATE game_character SET class = 11 WHERE guid = 1");
    shard.assert_call("debug_spawn_player_entity", &[WARRIOR]);
    shard.assert_call("debug_set_level", &[WARRIOR, "20"]);
    shard.assert_call("debug_seed_druid_forms", &[]);
    apply_package_form(&shard);
    insert_spell(&shard, MAUL, "Maul", (0, 0, 0), &[(A_FLAG, 0, 0, P_FLAG)]);
    require_forms(&shard, MAUL, &[5], &[]);
    enter(&shard, PACKAGE_SHIFT);
    assert_eq!(client_form(&shard), PACKAGE_CLIENT_FORM, "Bear Form's byte");

    ready(&shard);
    let maul = shard.call("debug_force_cast", &[WARRIOR, &MAUL.to_string()]);
    assert!(!maul.status.success(), "the Package Form is not Bear Form");
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(shapeshift_spells(&shard), vec![PACKAGE_SHIFT]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_form_change_never_strips_an_aura_another_unit_cast() {
    const TEST_POLY: u32 = 50023;
    let shard = spawned("forms-foreign-aura");
    let wolf = wolf(&shard);
    shard.assert_call(
        "debug_force_cast_at",
        &[&wolf, &TEST_POLY.to_string(), WARRIOR],
    );
    shard.insert_row(
        "game_form_spell",
        &[
            ("id", &packed_form_spell_id(18, TEST_POLY)),
            ("form_id", &18u32),
            ("spell_id", &TEST_POLY),
        ],
    );

    shard.assert_call("debug_repair_after_publish", &[]);

    assert_eq!(shapeshift_spells(&shard), vec![BATTLE_STANCE]);
    assert!(aura_spells(&shard).contains(&TEST_POLY));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_learned_passive_a_form_also_grants_survives_leaving_that_form() {
    const SHARPENED: u32 = 16942;
    let shard = spawned("forms-learned-passive");
    insert_spell(
        &shard,
        SHARPENED,
        "Sharpened passive",
        (0x1D0, 0, 0),
        &[(A_MOD_COMBAT, 3, i32::from(COMBAT_THREAT), P_COMBAT_FIELD)],
    );
    shard.insert_row(
        "game_form_spell",
        &[
            ("id", &packed_form_spell_id(18, SHARPENED)),
            ("form_id", &18u32),
            ("spell_id", &SHARPENED),
        ],
    );
    shard.assert_call("debug_learn_spell", &[WARRIOR, &SHARPENED.to_string()]);
    for stance in [DEFENSIVE_STANCE, BATTLE_STANCE, BERSERKER_STANCE] {
        enter(&shard, stance);
        assert!(aura_spells(&shard).contains(&SHARPENED), "stance {stance}");
    }
    shard.assert_call("debug_repair_after_publish", &[]);
    assert!(aura_spells(&shard).contains(&SHARPENED));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn removing_a_package_form_takes_its_rows_and_repair_restores_the_unit() {
    let shard = spawned("forms-package-removal");
    apply_package_form(&shard);
    enter(&shard, PACKAGE_SHIFT);

    shard.assert_call(
        "apply_package_deltas",
        &[&json!("spell").to_string(), &json!("").to_string()],
    );
    for table in ["game_form", "game_form_spell", "game_spell_form"] {
        let rows = shard.query_rows(&format!(
            "SELECT * FROM {table} WHERE form_id = {PACKAGE_FORM}"
        ));
        assert!(rows.is_empty(), "{table}: {rows:?}");
    }

    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(shapeshift_spells(&shard), vec![BATTLE_STANCE]);
    assert!(!aura_spells(&shard).contains(&PACKAGE_PASSIVE));
    assert_eq!(client_form(&shard), 17);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn sweeping_strikes_survives_leaving_battle_stance() {
    const SWEEPING_STRIKES: u32 = 12292;
    const RETALIATION: u32 = 20230;
    let shard = spawned("forms-shape-lost");
    for (spell, attributes) in [(SWEEPING_STRIKES, 0x0004_0010), (RETALIATION, 0x0005_0010)] {
        insert_spell(
            &shard,
            spell,
            &format!("Battle ability {spell}"),
            (attributes, 0, 0),
            &[(A_FLAG, 0, 0, P_FLAG)],
        );
        require_forms(&shard, spell, &[17], &[]);
    }
    enter(&shard, BATTLE_STANCE);
    cast(&shard, SWEEPING_STRIKES);
    cast(&shard, RETALIATION);
    enter(&shard, BERSERKER_STANCE);
    let held = aura_spells(&shard);
    assert!(held.contains(&SWEEPING_STRIKES), "{held:?}");
    assert!(held.contains(&RETALIATION), "{held:?}");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn publish_repair_turns_a_shown_stance_into_its_aura() {
    let shard = spawned("forms-repair");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_1 = {} WHERE guid = 1",
        18u32 << 16
    ));
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(shapeshift_spells(&shard), vec![DEFENSIVE_STANCE]);
    assert!(aura_spells(&shard).contains(&DEFENSIVE_PASSIVE));
    assert_eq!(client_form(&shard), 18);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn defiance_comes_and_goes_with_defensive_stance() {
    const DEFIANCE: u32 = 12303;
    let shard = spawned("forms-defiance");
    insert_spell(
        &shard,
        DEFIANCE,
        "Defiance",
        (0x1D0, 0, 0),
        &[(A_MOD_COMBAT, 3, i32::from(COMBAT_THREAT), P_COMBAT_FIELD)],
    );
    require_forms(&shard, DEFIANCE, &[18], &[]);
    shard.assert_call("debug_learn_spell", &[WARRIOR, &DEFIANCE.to_string()]);
    for (stance, held) in [
        (BATTLE_STANCE, false),
        (DEFENSIVE_STANCE, true),
        (BATTLE_STANCE, false),
        (DEFENSIVE_STANCE, true),
    ] {
        enter(&shard, stance);
        assert_eq!(
            aura_spells(&shard).contains(&DEFIANCE),
            held,
            "stance {stance}"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_form_passive_that_needs_its_form_survives_the_switch_into_it() {
    let shard = spawned("forms-switch-order");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = {} WHERE spell_id = {BATTLE_PASSIVE}",
        0x0004_00D0
    ));
    require_forms(&shard, BATTLE_PASSIVE, &[17], &[]);
    enter(&shard, DEFENSIVE_STANCE);
    enter(&shard, BATTLE_STANCE);
    let id = |spell: u32| -> u64 {
        number(
            &shard.query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = 1 AND spell_id = {spell}"
            ))[0],
            "id",
        )
    };
    let newest: u64 = shard
        .query_rows("SELECT id FROM game_aura")
        .iter()
        .map(|row| number(row, "id"))
        .max()
        .unwrap();
    assert_eq!(
        (id(BATTLE_PASSIVE), newest),
        (id(BATTLE_STANCE) + 1, id(BATTLE_STANCE) + 1),
        "the passive is applied once, after the old Form's Auras are gone"
    );
}

const BERSERK: u32 = 23397;

/// Nefarian's warrior call as the spell import writes it.
fn install_berserk(shard: &Standalone) {
    insert_spell(
        shard,
        BERSERK,
        "Berserk",
        (0, 0, CAST_FLAG_LOCKS_FORM),
        &[(A_SHAPESHIFT, 0, 19, P_FORM)],
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET trigger_spell = {BERSERKER_STANCE} WHERE spell_id = {BERSERK}"
    ));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn nefarians_berserk_caps_rage_and_ends_in_berserker_stance() {
    let shard = spawned("forms-berserk");
    install_berserk(&shard);
    enter(&shard, BERSERKER_STANCE);
    set_rage(&shard, 600);
    enter(&shard, BERSERK);
    assert_eq!(
        rage(&shard),
        0,
        "Berserk applies the Form's power rule again"
    );
    assert_eq!(client_form(&shard), 19);
    shard.assert_call("debug_shed_spell_auras", &[WARRIOR, &BERSERK.to_string()]);
    assert_eq!(shapeshift_spells(&shard), vec![BERSERKER_STANCE]);
    assert!(aura_spells(&shard).contains(&BERSERKER_PASSIVE));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_without_a_stance_cannot_use_a_stance_ability() {
    const SHIELD_BASH: u32 = 5090994;
    let shard = spawned("forms-creature-gate");
    let wolf = wolf(&shard);
    insert_spell(
        &shard,
        SHIELD_BASH,
        "Shield Bash",
        (0, 0, 0),
        &[(A_FLAG, 0, 0, P_FLAG)],
    );
    require_forms(&shard, SHIELD_BASH, &[17, 18], &[]);
    let casts = |spell: u32| {
        shard.assert_sql(&format!(
            "DELETE FROM game_global_cooldown WHERE caster_guid = {wolf}"
        ));
        shard.assert_sql(&format!(
            "DELETE FROM game_spell_cd WHERE caster_guid = {wolf}"
        ));
        shard
            .call("debug_force_cast", &[&wolf, &spell.to_string()])
            .status
            .success()
    };
    assert!(
        !casts(SHIELD_BASH),
        "vmangos GetErrorAtShapeshiftedCast has no player exception"
    );
    assert!(casts(BATTLE_STANCE));
    assert!(casts(SHIELD_BASH));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_shard_without_forms_keeps_the_battle_stance_byte() {
    let shard = shard_without_forms("forms-before-reimport");
    let _wire = log_in(&shard, 42);
    assert!(shapeshift_spells(&shard).is_empty());
    assert_eq!(client_form(&shard), 17);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn berserk_locks_the_warrior_out_of_other_stances() {
    let shard = spawned("forms-berserk-lock");
    install_berserk(&shard);
    enter(&shard, BERSERK);
    ready(&shard);
    assert!(!shard
        .call("debug_force_cast", &[WARRIOR, &BATTLE_STANCE.to_string()])
        .status
        .success());
    assert_eq!(shapeshift_spells(&shard), vec![BERSERK]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn recasting_a_stance_ends_the_auras_that_need_a_form() {
    const STANCE_BUFF: u32 = 5_091_990;
    let shard = spawned("forms-recast");
    insert_spell(
        &shard,
        STANCE_BUFF,
        "Stance buff",
        (0x0004_0010, 0, 0),
        &[(A_FLAG, 0, 0, P_FLAG)],
    );
    require_forms(&shard, STANCE_BUFF, &[17], &[]);
    enter(&shard, BATTLE_STANCE);
    cast(&shard, STANCE_BUFF);
    assert!(aura_spells(&shard).contains(&STANCE_BUFF));
    enter(&shard, BATTLE_STANCE);
    assert!(!aura_spells(&shard).contains(&STANCE_BUFF));
    assert!(aura_spells(&shard).contains(&BATTLE_PASSIVE));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_warrior_body_built_without_login_holds_battle_stance() {
    let shard = fixture("forms-body");
    shard.assert_call("debug_spawn_player_entity", &[WARRIOR]);
    assert_eq!(shapeshift_spells(&shard), vec![BATTLE_STANCE]);
    assert!(aura_spells(&shard).contains(&BATTLE_PASSIVE));
    assert_eq!(client_form(&shard), 17);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_equipment_aura_bound_to_a_form_stays_with_the_equipment() {
    const GUARD: u32 = 5090997;
    let shard = spawned("forms-equip-aura");
    insert_spell(
        &shard,
        GUARD,
        "Defensive equip power",
        (0xC0, 0, 0),
        &[(
            A_MOD_COMBAT,
            10,
            i32::from(COMBAT_ATTACK_POWER),
            P_COMBAT_FIELD,
        )],
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET equip_supported = true WHERE spell_id = {GUARD}"
    ));
    require_forms(&shard, GUARD, &[18], &[]);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET spellid_1 = {GUARD}, spelltrigger_1 = 1 WHERE entry = {RECRUITS_TUNIC}"
    ));
    shard.assert_call(
        "debug_grant_item",
        &[WARRIOR, &RECRUITS_TUNIC.to_string(), "1"],
    );
    let slot = shard.query_rows(&format!(
        "SELECT slot FROM game_item_instance WHERE owner_guid = 1 AND entry = {RECRUITS_TUNIC}"
    ))[0]["slot"]
        .clone();
    shard.assert_call("debug_equip_item", &[WARRIOR, &slot]);
    enter(&shard, DEFENSIVE_STANCE);
    let aura = || {
        shard.query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = 1 AND spell_id = {GUARD}"
        ))
    };
    let held = aura();
    assert_eq!(
        held.len(),
        1,
        "the equipment applies its Aura in Defensive Stance"
    );
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(
        aura(),
        held,
        "the Form projection leaves the equipment's Aura alone"
    );
}

const SHARPENED_CLAWS: u32 = 16942;

/// A druid in Cat Form whose Feral Combat tree offers Sharpened Claws, a passive whose Form Set
/// names only the druid's feral Forms.
fn druid_in_cat_form(name: &str) -> Standalone {
    const FERAL_COMBAT: u32 = 281;
    let shard = fixture(name);
    shard.assert_sql("UPDATE game_character SET class = 11 WHERE guid = 1");
    shard.assert_call("debug_spawn_player_entity", &[WARRIOR]);
    shard.assert_call("debug_set_level", &[WARRIOR, "20"]);
    shard.assert_call("debug_seed_druid_forms", &[]);
    enter(&shard, CAT_FORM);
    assert_eq!(client_form(&shard), 1);
    insert_spell(
        &shard,
        SHARPENED_CLAWS,
        "Sharpened Claws",
        (0x1D0, 0, 0),
        &[(A_MOD_COMBAT, 2, i32::from(COMBAT_CRIT), P_COMBAT_PERCENT)],
    );
    require_forms(&shard, SHARPENED_CLAWS, &[1, 5, 8], &[]);
    shard.insert_row(
        "game_talent_tab",
        &[
            ("tab_id", &FERAL_COMBAT),
            ("name", &"Feral Combat"),
            ("class_mask", &(1u32 << 10)),
            ("race_mask", &0u32),
            ("order_index", &1u8),
        ],
    );
    shard.insert_row(
        "game_talent",
        &[
            ("talent_id", &SHARPENED_CLAWS),
            ("name", &"Sharpened Claws"),
            ("tree_id", &0u8),
            ("tier", &0u8),
            ("column", &0u8),
            ("max_rank", &1u8),
            ("required_talent_id", &0u32),
            ("required_points_in_tree", &0u32),
            ("spell_id", &SHARPENED_CLAWS),
            ("tab_id", &FERAL_COMBAT),
        ],
    );
    shard
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_druid_learns_a_talent_passive_bound_to_a_druid_form() {
    let shard = druid_in_cat_form("forms-druid-talent");
    shard.assert_call(
        "debug_learn_talent",
        &[WARRIOR, &SHARPENED_CLAWS.to_string()],
    );
    assert!(aura_spells(&shard).contains(&SHARPENED_CLAWS));
    leave(&shard, CAT_FORM);
    assert!(
        !aura_spells(&shard).contains(&SHARPENED_CLAWS),
        "the talent needs a feral Form"
    );
    enter(&shard, BEAR_FORM);
    assert!(aura_spells(&shard).contains(&SHARPENED_CLAWS));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_druid_keeps_a_talent_passive_bound_to_a_druid_form_across_world_entry() {
    let shard = druid_in_cat_form("forms-druid-relog");
    shard.assert_call(
        "debug_learn_talent",
        &[WARRIOR, &SHARPENED_CLAWS.to_string()],
    );
    shard.assert_call("debug_logout_character", &[WARRIOR]);
    let _wire = log_in(&shard, 42);
    assert!(aura_spells(&shard).contains(&SHARPENED_CLAWS));
}

const DRUID: u8 = 11;
const MANA: u8 = 0;
const NO_RESERVE_POOL: u8 = u8::MAX;
const DRUID_GUID: &str = WARRIOR;

/// A level 20 druid with 700 of 1000 mana who can enter the Package Form, which shows rage.
fn druid_beside_a_rage_form(name: &str) -> (Standalone, ReducerConnection) {
    let (shard, wire) = druid(name);
    apply_package_form(&shard);
    (shard, wire)
}

/// A logged-in level 20 druid with 700 of 1000 mana.
fn druid(name: &str) -> (Standalone, ReducerConnection) {
    let (shard, wire) = logged_in(name, DRUID, 1000);
    shard.assert_call("debug_set_power", &[DRUID_GUID, "700"]);
    (shard, wire)
}

/// A logged-in level 20 Character of `class`.
fn logged_in(name: &str, class: u8, base_mana: u32) -> (Standalone, ReducerConnection) {
    let shard = class_fixture(name, class, base_mana);
    let wire = log_in(&shard, 42);
    shard.assert_call("debug_set_level", &[DRUID_GUID, "20"]);
    (shard, wire)
}

/// A Shard on the virtual clock whose Character 1 is a `class` with level 20 stats.
fn class_fixture(name: &str, class: u8, base_mana: u32) -> Standalone {
    let shard = fixture(name);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_sql(&format!(
        "UPDATE game_character SET class = {class} WHERE guid = 1"
    ));
    shard.insert_row(
        "game_class_level_stats",
        &[
            (
                "class_level",
                &(lyracore_package_delta::packed_class_level_id(class, 20) as u32),
            ),
            ("class", &class),
            ("level", &20u32),
            ("base_health", &500u32),
            ("base_mana", &base_mana),
        ],
    );
    let race: u8 = number(
        &shard.query_rows("SELECT race FROM game_character WHERE guid = 1")[0],
        "race",
    );
    shard.insert_row(
        "game_level_stats",
        &[
            (
                "race_class_level",
                &(lyracore_package_delta::packed_race_class_level_id(race, class, 20) as u32),
            ),
            ("race", &race),
            ("class", &class),
            ("level", &20u32),
        ],
    );
    shard
}

/// The shown pool's power type, current and max, and the Reserve Pool's.
fn pools(shard: &Standalone) -> ((u8, u32, u32), (u8, u32, u32)) {
    let unit = shard
        .query_rows(&format!(
            "SELECT * FROM game_world_entity WHERE guid = {DRUID_GUID}"
        ))
        .remove(0);
    (
        (
            (number::<u32>(&unit, "unit_bytes_0") >> 24) as u8,
            number(&unit, "power"),
            number(&unit, "max_power"),
        ),
        (
            number(&unit, "reserve_power_type"),
            number(&unit, "reserve_power"),
            number(&unit, "reserve_max_power"),
        ),
    )
}

fn leave_package_form(shard: &Standalone) {
    shard.assert_call(
        "debug_shed_spell_auras",
        &[DRUID_GUID, &PACKAGE_SHIFT.to_string()],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_druid_keeps_mana_in_reserve_while_a_form_shows_rage() {
    let (shard, _wire) = druid_beside_a_rage_form("forms-reserve-pool");
    enter(&shard, PACKAGE_SHIFT);
    assert_eq!(
        pools(&shard),
        ((RAGE, 0, 1000), (MANA, 700, 1000)),
        "rage is shown and mana is held in reserve"
    );
    leave_package_form(&shard);
    assert_eq!(
        pools(&shard),
        ((MANA, 700, 1000), (NO_RESERVE_POOL, 0, 0)),
        "leaving the Form shows the druid's mana again"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn reserved_mana_pays_mana_costs_and_regenerates_after_the_five_second_rule() {
    let (shard, _wire) = druid_beside_a_rage_form("forms-reserve-regeneration");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET power_type = {MANA}, cost = 50 WHERE spell_id = {PACKAGE_ABILITY}"
    ));
    enter(&shard, PACKAGE_SHIFT);
    cast(&shard, PACKAGE_ABILITY);
    assert_eq!(pools(&shard), ((RAGE, 0, 1000), (MANA, 650, 1000)));

    shard.assert_call("debug_advance_roll_batch", &["80"]);
    assert_eq!(pools(&shard).1, (MANA, 650, 1000), "within five seconds");
    shard.assert_call("debug_advance_roll_batch", &["80"]);
    let (shown, reserve) = pools(&shard);
    assert_eq!(shown, (RAGE, 0, 1000));
    assert!(reserve.1 > 650, "reserved mana regenerates: {reserve:?}");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn reserved_mana_survives_logout_in_the_form() {
    let (shard, _first) = druid_beside_a_rage_form("forms-reserve-logout");
    enter(&shard, PACKAGE_SHIFT);
    shard.assert_call("debug_logout_character", &[DRUID_GUID]);
    let _second = log_in(&shard, 43);
    assert_eq!(shapeshift_spells(&shard), vec![PACKAGE_SHIFT]);
    assert_eq!(pools(&shard), ((RAGE, 0, 1000), (MANA, 700, 1000)));
}

fn relog(shard: &Standalone) -> ReducerConnection {
    shard.assert_call("debug_logout_character", &[DRUID_GUID]);
    log_in(shard, 43)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_druid_logs_back_into_cat_form_with_its_energy_which_then_regenerates() {
    let (shard, _first) = feral_druid("forms-relog-cat");
    enter(&shard, CAT_FORM);
    shard.assert_call("debug_set_power", &[DRUID_GUID, "80"]);
    let _second = relog(&shard);
    assert_eq!(shapeshift_spells(&shard), vec![CAT_FORM]);
    assert_eq!(pools(&shard), ((ENERGY, 80, 100), (MANA, 700, 1000)));

    shard.assert_call("debug_advance_roll_batch", &["100"]);
    assert_eq!(pools(&shard).0, (ENERGY, 100, 100));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_druid_logs_back_into_bear_form_with_its_rage_which_then_decays() {
    let (shard, _first) = feral_druid("forms-relog-bear");
    enter(&shard, BEAR_FORM);
    shard.assert_call("debug_set_power", &[DRUID_GUID, "400"]);
    let _second = relog(&shard);
    assert_eq!(shapeshift_spells(&shard), vec![BEAR_FORM]);
    assert_eq!(pools(&shard), ((RAGE, 400, 1000), (MANA, 700, 1000)));

    shard.assert_call("debug_advance_roll_batch", &["200"]);
    let shown = pools(&shard).0;
    assert!(shown.1 < 400, "rage decays out of combat: {shown:?}");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_debug_spawned_druid_gets_back_its_bear_rage() {
    let shard = class_fixture("forms-debug-spawn-pool", DRUID, 1000);
    shard.assert_call("debug_seed_druid_forms", &[]);
    shard.assert_call("debug_spawn_player_entity", &[DRUID_GUID]);
    shard.assert_call("debug_set_level", &[DRUID_GUID, "20"]);
    enter(&shard, BEAR_FORM);
    shard.assert_call("debug_set_power", &[DRUID_GUID, "400"]);
    shard.assert_call("debug_logout_character", &[DRUID_GUID]);
    shard.assert_call("debug_spawn_player_entity", &[DRUID_GUID]);
    assert_eq!(pools(&shard), ((RAGE, 400, 1000), (MANA, 1000, 1000)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_transfer_carries_the_bear_forms_rage_and_the_reserved_mana() {
    let source = class_fixture("forms-pool-transfer-source", DRUID, 1000);
    let destination = class_fixture("forms-pool-transfer-destination", DRUID, 1000);
    for shard in [&source, &destination] {
        shard.assert_call("debug_seed_druid_forms", &[]);
    }
    source.assert_call("debug_spawn_player_entity", &[DRUID_GUID]);
    source.assert_call("debug_set_level", &[DRUID_GUID, "20"]);
    source.assert_call("debug_set_power", &[DRUID_GUID, "700"]);
    enter(&source, BEAR_FORM);
    source.assert_call("debug_set_power", &[DRUID_GUID, "400"]);

    source.assert_call(
        "begin_transfer",
        &[
            "509911",
            &actor(DRUID_GUID),
            "0",
            "0",
            "1200",
            "1200",
            "50",
            "0",
            "true",
        ],
    );
    let out = source.query_rows("SELECT blob FROM game_transfer_out WHERE transfer_id = 509911");
    let blob = serde_json::to_string(out[0]["blob"].strip_prefix("0x").unwrap()).unwrap();
    let system = actor("0");
    destination.assert_call("import_character_blob", &["509911", &blob, &system]);
    source.assert_call("confirm_import", &["509911", &system]);
    source.assert_call("finish_transfer", &["509911", &system]);
    destination.assert_call("release_transfer", &["509911", &system]);
    let key = serde_json::to_string(&vec![7u8; 40]).unwrap();
    destination.assert_call(
        "establish_session",
        &["1", &key, r#"{"__identity__":"0x1"}"#],
    );
    destination.assert_call("gw_player_world_port", &["1", &actor(DRUID_GUID)]);

    assert_eq!(shapeshift_spells(&destination), vec![BEAR_FORM]);
    assert_eq!(pools(&destination), ((RAGE, 400, 1000), (MANA, 700, 1000)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_warrior_logs_back_in_with_its_rage_even_when_entry_casts_battle_stance() {
    let shard = fixture("forms-relog-warrior-rage");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let _first = log_in(&shard, 42);
    set_rage(&shard, 300);
    shard.assert_call("debug_logout_character", &[WARRIOR]);
    shard.assert_sql("DELETE FROM game_aura WHERE target_guid = 1");
    let _second = log_in(&shard, 43);
    assert_eq!(shapeshift_spells(&shard), vec![BATTLE_STANCE]);
    assert_eq!(rage(&shard), 300);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_rogue_logs_back_in_with_its_saved_energy() {
    let (shard, _first) = logged_in("forms-relog-rogue-energy", ROGUE, 0);
    shard.assert_call("debug_set_power", &[DRUID_GUID, "30"]);
    let _second = relog(&shard);
    assert_eq!(pools(&shard).0, (ENERGY, 30, 100));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_druid_logged_in_hurt_regenerates_on_the_first_tick() {
    let (shard, _first) = druid("forms-relog-first-tick");
    shard.assert_call("debug_set_health", &[DRUID_GUID, "100"]);
    let _second = relog(&shard);
    let vitals = || {
        (
            number::<u32>(&warrior(&shard), "health"),
            pools(&shard).0 .1,
        )
    };
    assert_eq!(vitals(), (100, 700));

    // Half a second: under the two-second period, so only a tick due at entry lands.
    shard.assert_call("debug_advance_roll_batch", &["10"]);
    assert_eq!(
        vitals(),
        (101, 715),
        "one druid tick at zero Spirit: 1 health and 15 mana"
    );
}

const VITALITY: u32 = 5090992;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn health_and_mana_above_the_base_max_survive_relog() {
    let (shard, _first) = druid("forms-relog-raised-max");
    insert_spell(
        &shard,
        VITALITY,
        "Vitality",
        (0, 0, 0),
        &[
            (A_MOD_STAT, 20, i32::from(STAT_STA), P_STAT_ID),
            (A_MOD_STAT, 20, i32::from(STAT_INT), P_STAT_ID),
        ],
    );
    cast(&shard, VITALITY);
    shard.assert_call("debug_set_health", &[DRUID_GUID, "520"]);
    shard.assert_call("debug_set_power", &[DRUID_GUID, "1020"]);
    let _second = relog(&shard);
    let unit = warrior(&shard);
    assert_eq!(
        (
            number::<u32>(&unit, "health"),
            number::<u32>(&unit, "max_health")
        ),
        (520, 520)
    );
    assert_eq!(pools(&shard).0, (MANA, 1020, 1020));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_mana_energize_reaches_reserved_mana_and_leaves_rage_alone() {
    let (shard, _wire) = druid_beside_a_rage_form("forms-reserve-energize");
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &((PACKAGE_ABILITY as u64) << 2 | 1)),
            ("spell_id", &PACKAGE_ABILITY),
            ("effect_index", &1u8),
            ("kind", &E_ENERGIZE),
            ("base_points", &99i32),
            ("target", &T_SELF),
            ("p_0", &i32::from(MANA)),
            ("p_0_kind", &P_POWER_TYPE),
        ],
    );
    enter(&shard, PACKAGE_SHIFT);
    cast(&shard, PACKAGE_ABILITY);
    let (shown, reserve) = pools(&shard);
    assert_eq!(shown, (RAGE, 0, 1000), "rage gains nothing");
    assert!(
        reserve.1 > 700,
        "reserved mana gains the energize: {reserve:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spirit_healer_restores_reserved_mana_and_empties_the_rage_form_pool() {
    let (shard, _wire) = druid_beside_a_rage_form("forms-reserve-resurrection");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes_ex_3 = 1048576 WHERE spell_id = {PACKAGE_SHIFT}"
    ));
    enter(&shard, PACKAGE_SHIFT);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET power = 300 WHERE guid = {DRUID_GUID}"
    ));
    shard.assert_call("debug_set_health", &[DRUID_GUID, "0"]);
    shard.assert_call("debug_repop", &[DRUID_GUID]);
    shard.assert_call("debug_spirit_healer_res", &[DRUID_GUID]);
    assert_eq!(
        shapeshift_spells(&shard),
        vec![PACKAGE_SHIFT],
        "the Form survives death"
    );
    assert_eq!(
        pools(&shard),
        ((RAGE, 0, 1000), (MANA, 500, 1000)),
        "vmangos Player::ResurrectPlayer(0.5): half mana and no rage"
    );
}

const CAT_FORM: u32 = 768;
const BEAR_FORM: u32 = 5487;
const DIRE_BEAR_FORM: u32 = 9634;
const CAT_PASSIVE: u32 = 3025;
const BEAR_PASSIVES: [u32; 2] = [1178, 21178];
const ENERGY: u8 = 3;

fn leave(shard: &Standalone, form_spell: u32) {
    shard.assert_call(
        "debug_shed_spell_auras",
        &[DRUID_GUID, &form_spell.to_string()],
    );
}

/// The 1.12 client's `CMSG_CANCEL_AURA`.
fn cancel_aura(wire: &mut ReducerConnection, spell: u32) {
    let _ = wire.call(
        "native_world_receive",
        json!([0x136u32, spell.to_le_bytes().to_vec()]),
    );
}

fn feral_druid(name: &str) -> (Standalone, ReducerConnection) {
    let (shard, wire) = druid(name);
    shard.assert_call("debug_seed_druid_forms", &[]);
    (shard, wire)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn bear_form_shows_rage_and_its_passives_until_the_client_cancels_it() {
    let (shard, mut wire) = feral_druid("forms-druid-bear");
    enter(&shard, BEAR_FORM);
    assert_eq!(client_form(&shard), 5);
    assert_eq!(pools(&shard), ((RAGE, 0, 1000), (MANA, 700, 1000)));
    let held = aura_spells(&shard);
    assert!(BEAR_PASSIVES.iter().all(|passive| held.contains(passive)));

    cancel_aura(&mut wire, BEAR_FORM);
    assert!(shapeshift_spells(&shard).is_empty());
    assert_eq!(client_form(&shard), 0);
    assert_eq!(
        pools(&shard),
        ((MANA, 700, 1000), (NO_RESERVE_POOL, 0, 0)),
        "leaving the Form shows mana again"
    );
    let held = aura_spells(&shard);
    assert!(!BEAR_PASSIVES.iter().any(|passive| held.contains(passive)));
}

const DIRE_BEAR_PASSIVE: u32 = 9635;

fn add_armor_effect(shard: &Standalone, spell: u32, index: u8, amount: i32, layer: i32) {
    add_resistance_effect(shard, spell, index, amount, layer, RESIST_ARMOR);
}

fn add_resistance_effect(
    shard: &Standalone,
    spell: u32,
    index: u8,
    amount: i32,
    layer: i32,
    school_mask: u8,
) {
    shard.insert_row(
        "game_spell_effect",
        &[
            (
                "id",
                &lyracore_package_delta::packed_spell_effect_id(spell, index),
            ),
            ("spell_id", &spell),
            ("effect_index", &index),
            ("kind", &A_MOD_RESISTANCE),
            ("base_points", &amount),
            ("target", &T_SELF),
            ("p_0", &i32::from(school_mask)),
            ("p_0_kind", &P_SCHOOL_MASK),
            ("p_1", &layer),
        ],
    );
}

/// The druid's armor as a swing against it reads it.
fn druid_armor(shard: &Standalone) -> u32 {
    shard.assert_call("debug_compute_swing", &[DRUID_GUID, DRUID_GUID]);
    let note = shard.query_rows("SELECT note FROM game_debug_readout WHERE key = 'swing'")[0]
        ["note"]
        .clone();
    let armor = note
        .split("(armor ")
        .nth(1)
        .and_then(|rest| rest.split(',').next());
    armor.and_then(|armor| armor.parse().ok()).unwrap()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn bear_and_dire_bear_forms_multiply_the_armor_from_items_and_nothing_else() {
    let (shard, _wire) = feral_druid("forms-druid-armor");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET stat_armor = 100 WHERE entry = {RECRUITS_TUNIC}"
    ));
    shard.assert_call(
        "debug_grant_item",
        &[DRUID_GUID, &RECRUITS_TUNIC.to_string(), "1"],
    );
    let slot = shard.query_rows(&format!(
        "SELECT slot FROM game_item_instance WHERE owner_guid = 1 AND entry = {RECRUITS_TUNIC}"
    ))[0]["slot"]
        .clone();
    shard.assert_call("debug_equip_item", &[DRUID_GUID, &slot]);
    shard.assert_sql("UPDATE game_world_entity SET agility = 20 WHERE guid = 1");
    add_armor_effect(&shard, 1178, 1, 180, RESISTANCE_BASE_PCT);
    add_armor_effect(&shard, 1178, 2, 30, RESISTANCE_TOTAL_VALUE);
    add_armor_effect(&shard, DIRE_BEAR_PASSIVE, 1, 360, RESISTANCE_BASE_PCT);
    add_armor_effect(&shard, DIRE_BEAR_PASSIVE, 2, 30, RESISTANCE_TOTAL_VALUE);
    assert_eq!(
        druid_armor(&shard),
        140,
        "40 agility armor and 100 template"
    );

    enter(&shard, BEAR_FORM);
    assert_eq!(druid_armor(&shard), 40 + 100 * 28 / 10 + 30);
    leave(&shard, BEAR_FORM);
    enter(&shard, DIRE_BEAR_FORM);
    assert_eq!(druid_armor(&shard), 40 + 100 * 46 / 10 + 30);
    leave(&shard, DIRE_BEAR_FORM);
    assert_eq!(druid_armor(&shard), 140);
}

fn shed(shard: &Standalone, spell: u32) {
    shard.assert_call("debug_shed_spell_auras", &[DRUID_GUID, &spell.to_string()]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn exclusive_resistance_auras_count_only_the_strongest_bonus_and_malus() {
    const AURAS: [(u32, &str, i32, i32); 5] = [
        (5091001, "Weak Bonus", 30, RESISTANCE_EXCLUSIVE),
        (5091002, "Strong Bonus", 50, RESISTANCE_EXCLUSIVE),
        (5091003, "Weak Malus", -10, RESISTANCE_EXCLUSIVE),
        (5091004, "Strong Malus", -20, RESISTANCE_EXCLUSIVE),
        (5091005, "Flat Bonus", 10, RESISTANCE_TOTAL_VALUE),
    ];
    let (shard, _wire) = druid("forms-druid-exclusive-resistance");
    shard.assert_sql("UPDATE game_world_entity SET agility = 20 WHERE guid = 1");
    for (spell, name, amount, layer) in AURAS {
        insert_spell(&shard, spell, name, (0, 0, 0), &[]);
        add_armor_effect(&shard, spell, 0, amount, layer);
    }
    assert_eq!(druid_armor(&shard), 40);
    let armor_after = |cast_spell: u32| {
        cast(&shard, cast_spell);
        druid_armor(&shard)
    };
    assert_eq!(armor_after(5091001), 40 + 30);
    assert_eq!(armor_after(5091002), 40 + 50, "30 gives way to 50");
    assert_eq!(armor_after(5091003), 40 + 50 - 10);
    assert_eq!(armor_after(5091004), 40 + 50 - 20, "-10 gives way to -20");
    assert_eq!(
        armor_after(5091005),
        40 + 50 - 20 + 10,
        "an ordinary flat resistance adds to the exclusive ones"
    );
    shed(&shard, 5091002);
    assert_eq!(
        druid_armor(&shard),
        40 + 30 - 20 + 10,
        "30 takes over again"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn agility_from_auras_and_items_adds_two_armor_per_point() {
    const AGILITY_BUFF: u32 = 5091020;
    const FRACTIONAL_BUFF: u32 = 5091021;
    let (shard, _wire) = druid("forms-druid-agility-armor");
    shard.assert_sql("UPDATE game_world_entity SET agility = 20 WHERE guid = 1");
    insert_spell(
        &shard,
        AGILITY_BUFF,
        "Agility",
        (0, 0, 0),
        &[(A_MOD_STAT, 15, i32::from(STAT_AGI), P_STAT_ID)],
    );
    insert_spell(
        &shard,
        FRACTIONAL_BUFF,
        "All Stats",
        (0, 0, 0),
        &[(A_MOD_STAT_PCT, 10, i32::from(STAT_ALL), P_STAT_ID)],
    );
    assert_eq!(druid_armor(&shard), 40);

    cast(&shard, AGILITY_BUFF);
    assert_eq!(druid_armor(&shard), 70, "35 Agility");
    cast(&shard, FRACTIONAL_BUFF);
    assert_eq!(druid_armor(&shard), 76, "38 Agility, rounded down");

    shard.assert_sql(&format!(
        "UPDATE game_item_template SET stat_armor = 0, stat_agility = 5 WHERE entry = {RECRUITS_TUNIC}"
    ));
    shard.assert_call(
        "debug_grant_item",
        &[DRUID_GUID, &RECRUITS_TUNIC.to_string(), "1"],
    );
    let slot = shard.query_rows(&format!(
        "SELECT slot FROM game_item_instance WHERE owner_guid = 1 AND entry = {RECRUITS_TUNIC}"
    ))[0]["slot"]
        .clone();
    shard.assert_call("debug_equip_item", &[DRUID_GUID, &slot]);
    assert_eq!(druid_armor(&shard), 88, "44 Agility with gear");

    shed(&shard, AGILITY_BUFF);
    shed(&shard, FRACTIONAL_BUFF);
    assert_eq!(druid_armor(&shard), 50, "25 Agility");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn resistance_auras_show_as_each_schools_buff_and_malus_in_the_client_fields() {
    const ARMOR_BUFF: u32 = 5091030;
    const FROST_BUFF: u32 = 5091031;
    const ARMOR_MALUS: u32 = 5091032;
    let (shard, mut wire) = druid("forms-druid-resistance-fields");
    shard.assert_sql("UPDATE game_world_entity SET agility = 20 WHERE guid = 1");
    for (spell, name, amount, school_mask) in [
        (ARMOR_BUFF, "Armor Buff", 50, RESIST_ARMOR),
        (FROST_BUFF, "Frost Buff", 30, 16),
        (ARMOR_MALUS, "Armor Malus", -10, RESIST_ARMOR),
    ] {
        insert_spell(&shard, spell, name, (0, 0, 0), &[]);
        add_resistance_effect(
            &shard,
            spell,
            0,
            amount,
            RESISTANCE_TOTAL_VALUE,
            school_mask,
        );
    }
    let positive = idx::PLAYER_FIELD_RESISTANCEBUFFMODSPOSITIVE;
    let negative = idx::PLAYER_FIELD_RESISTANCEBUFFMODSNEGATIVE;
    for (spell, school, total, modifier, amount) in [
        (ARMOR_BUFF, 0, 40 + 50, positive, 50),
        (FROST_BUFF, 4, 30, positive, 30),
        (ARMOR_MALUS, 0, 40 + 50 - 10, negative, -10),
    ] {
        cast(&shard, spell);
        let mut fields = UpdateMaskValues::new();
        fields.set_u32(idx::UNIT_RESISTANCES + school, total);
        fields.set_u32(modifier + school, amount as u32);
        let (opcode, body) = lyracore_protocol::codec::build_values_update_raw(1, &fields);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let packets = wire.wait_for_packets(Duration::from_secs(1)).unwrap();
            if packets
                .iter()
                .any(|packet| packet.opcode == Some(opcode) && packet.body == body)
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "missing resistance update for spell {spell}"
            );
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn arcane_resilience_adds_half_the_intellect_as_armor_and_follows_it() {
    const RESILIENCE: u32 = 5091010;
    const INTELLECT_BUFF: u32 = 5091011;
    let (shard, _wire) = druid("forms-druid-arcane-resilience");
    shard.assert_sql("UPDATE game_world_entity SET agility = 20, intellect = 100 WHERE guid = 1");
    insert_spell(&shard, RESILIENCE, "Arcane Resilience", (0, 0, 0), &[]);
    add_armor_effect(&shard, RESILIENCE, 0, 50, RESISTANCE_INTELLECT_PCT);
    insert_spell(
        &shard,
        INTELLECT_BUFF,
        "Intellect",
        (0, 0, 0),
        &[(A_MOD_STAT, 20, i32::from(STAT_INT), P_STAT_ID)],
    );
    assert_eq!(druid_armor(&shard), 40);

    cast(&shard, RESILIENCE);
    assert_eq!(druid_armor(&shard), 40 + 50, "100 Intellect");
    cast(&shard, INTELLECT_BUFF);
    assert_eq!(druid_armor(&shard), 40 + 60, "120 Intellect from a buff");

    shard.assert_sql(&format!(
        "UPDATE game_item_template SET stat_armor = 0, stat_intellect = 10 WHERE entry = {RECRUITS_TUNIC}"
    ));
    shard.assert_call(
        "debug_grant_item",
        &[DRUID_GUID, &RECRUITS_TUNIC.to_string(), "1"],
    );
    let slot = shard.query_rows(&format!(
        "SELECT slot FROM game_item_instance WHERE owner_guid = 1 AND entry = {RECRUITS_TUNIC}"
    ))[0]["slot"]
        .clone();
    shard.assert_call("debug_equip_item", &[DRUID_GUID, &slot]);
    assert_eq!(druid_armor(&shard), 40 + 65, "130 Intellect with gear");

    shed(&shard, INTELLECT_BUFF);
    assert_eq!(druid_armor(&shard), 40 + 55, "110 Intellect");
    shed(&shard, RESILIENCE);
    assert_eq!(druid_armor(&shard), 40);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_client_cancels_one_feral_form_before_casting_the_next() {
    let (shard, mut wire) = feral_druid("forms-druid-switch");
    enter(&shard, BEAR_FORM);
    let casts = |spell: u32| {
        ready(&shard);
        shard
            .call("debug_force_cast", &[DRUID_GUID, &spell.to_string()])
            .status
            .success()
    };
    // vmangos GetErrorAtShapeshiftedCast: the form spells are SPELL_ATTR_NOT_SHAPESHIFT.
    assert!(!casts(CAT_FORM), "Cat Form is refused in Bear Form");
    assert!(!casts(BEAR_FORM), "recasting Bear Form does not leave it");
    assert_eq!(shapeshift_spells(&shard), vec![BEAR_FORM]);

    cancel_aura(&mut wire, BEAR_FORM);
    enter(&shard, CAT_FORM);
    assert_eq!(client_form(&shard), 1);
    assert_eq!(pools(&shard), ((ENERGY, 0, 100), (MANA, 700, 1000)));
    let held = aura_spells(&shard);
    assert!(held.contains(&CAT_PASSIVE));
    assert!(!BEAR_PASSIVES.iter().any(|passive| held.contains(passive)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_druid_form_ends_at_death() {
    let (shard, _wire) = feral_druid("forms-druid-death");
    enter(&shard, DIRE_BEAR_FORM);
    shard.assert_call("debug_set_health", &[DRUID_GUID, "0"]);
    assert_eq!(warrior(&shard)["dead"], "true");
    assert!(shapeshift_spells(&shard).is_empty());
    assert_eq!(client_form(&shard), 0);
    let ((shown, ..), (reserve, ..)) = pools(&shard);
    assert_eq!((shown, reserve), (MANA, NO_RESERVE_POOL));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_feral_form_frees_the_druid_from_roots_and_snares_as_it_comes_and_goes() {
    const ROOT: u32 = 5090980;
    const SNARE: u32 = 5090981;
    const DAZE: u32 = 5090982;
    const MECHANICLESS_SLOW: u32 = 5090983;
    let (shard, _wire) = feral_druid("forms-druid-snares");
    let slow = (A_MOD_SPEED, -50, i32::from(SPEED_MOVE), P_SPEED_KIND);
    // Spell.dbc mechanics: root 7, snare 11 and daze 27.
    for (spell, name, effect, mechanic) in [
        (ROOT, "Root", (A_CONTROL, 0, M_ROOT, P_MECHANIC), 7),
        (SNARE, "Snare", slow, 11),
        (DAZE, "Daze", slow, 27),
        (MECHANICLESS_SLOW, "Slow", slow, 0),
    ] {
        insert_spell(&shard, spell, name, (0, 0, 0), &[effect]);
        shard.assert_sql(&format!(
            "UPDATE game_spell SET mechanic = {mechanic} WHERE spell_id = {spell}"
        ));
        cast(&shard, spell);
    }
    let hindered = || {
        let held = aura_spells(&shard);
        [ROOT, SNARE, DAZE, MECHANICLESS_SLOW].map(|spell| held.contains(&spell))
    };
    assert_eq!(hindered(), [true; 4]);

    enter(&shard, BEAR_FORM);
    assert_eq!(
        hindered(),
        [false, false, true, true],
        "vmangos 9033 ends roots and snares, but not a daze or a slow without a mechanic"
    );
    cast(&shard, ROOT);
    cast(&shard, SNARE);
    leave(&shard, BEAR_FORM);
    assert_eq!(
        hindered(),
        [false, false, true, true],
        "and again on leaving"
    );
}

const FUROR_RAGE: u32 = 17057;
const ALLOW_WHILE_NOT_SHAPESHIFTED: u32 = 0x80000;

/// A druid holding an entry chance passive for `forms`, as the `spell` import writes Furor, beside
/// Furor's rage spell.
fn druid_with_entry_chance(
    name: &str,
    chance_spell: u32,
    forms: &[u32],
) -> (Standalone, ReducerConnection) {
    let (shard, wire) = feral_druid(name);
    insert_spell(
        &shard,
        chance_spell,
        "Entry chance",
        (0x1D0, 0, 0),
        &[(A_FORM_ENTRY_CHANCE, 100, 0, P_NONE)],
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes_ex_2 = {ALLOW_WHILE_NOT_SHAPESHIFTED} \
         WHERE spell_id = {chance_spell}"
    ));
    require_forms(&shard, chance_spell, forms, &[]);
    insert_spell(
        &shard,
        FUROR_RAGE,
        "Furor",
        (0, 0, 0),
        &[(E_ENERGIZE, 100, i32::from(RAGE), P_POWER_TYPE)],
    );
    cast(&shard, chance_spell);
    (shard, wire)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn furor_gives_a_druid_entering_bear_form_ten_rage() {
    const FUROR: u32 = 17061;
    let (shard, _wire) = druid_with_entry_chance("forms-druid-furor", FUROR, &[1, 5, 8]);
    enter(&shard, BEAR_FORM);
    assert_eq!(
        pools(&shard).0,
        (RAGE, 100, 1000),
        "rank 5 always gives 10 rage"
    );
    assert!(aura_spells(&shard).contains(&FUROR));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_entry_chance_for_another_form_does_not_fire_on_bear_form_entry() {
    const MOONKIN_TALENT: u32 = 5090984;
    const MOONKIN_FORM: u32 = 31;
    let (shard, _wire) =
        druid_with_entry_chance("forms-druid-chance-scope", MOONKIN_TALENT, &[MOONKIN_FORM]);
    enter(&shard, BEAR_FORM);
    assert_eq!(pools(&shard).0, (RAGE, 0, 1000));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn publish_repair_turns_a_shown_druid_form_into_its_aura() {
    let (shard, _wire) = feral_druid("forms-druid-repair");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_1 = {} WHERE guid = {DRUID_GUID}",
        5u32 << 16
    ));
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(shapeshift_spells(&shard), vec![BEAR_FORM]);
    assert_eq!(pools(&shard), ((RAGE, 0, 1000), (MANA, 700, 1000)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn publish_repair_puts_no_dead_or_ghost_druid_into_a_druid_form() {
    let (shard, _wire) = feral_druid("forms-druid-repair-dead");
    let show_bear_byte = || {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET unit_bytes_1 = {} WHERE guid = {DRUID_GUID}",
            5u32 << 16
        ));
    };
    shard.assert_call("debug_set_health", &[DRUID_GUID, "0"]);
    show_bear_byte();
    shard.assert_call("debug_repair_after_publish", &[]);
    assert!(shapeshift_spells(&shard).is_empty(), "a corpse");

    shard.assert_call("debug_repop", &[DRUID_GUID]);
    show_bear_byte();
    shard.assert_call("debug_repair_after_publish", &[]);
    assert!(shapeshift_spells(&shard).is_empty(), "a ghost");
}

const OWN_POOL: u8 = u8::MAX;
const NOT_SHAPESHIFT: u32 = 0x10000;

/// Writes a Form that shows the unit's own pool, as the `spell` import writes Forms 3, 4, 16, 28,
/// 30 and 31, and the spell that enters it.
fn install_own_pool_form(
    shard: &Standalone,
    (form_id, name, spell): (u32, &str, u32),
    (acts_as_shapeshifted, blocks_mounting): (bool, bool),
    other_effects: &[(u8, i32, i32, u8)],
) {
    let mut effects = vec![(A_SHAPESHIFT, 0, form_id as i32, P_FORM)];
    effects.extend_from_slice(other_effects);
    insert_spell(shard, spell, name, (NOT_SHAPESHIFT, 0, 0), &effects);
    shard.insert_row(
        "game_form",
        &[
            ("form_id", &form_id),
            ("name", &name),
            ("spell_id", &spell),
            ("acts_as_shapeshifted", &acts_as_shapeshifted),
            ("power_type", &OWN_POOL),
            ("power_on_entry", &0u8),
            ("default_for_class", &0u8),
            ("client_form", &(form_id as u8)),
            ("natural_attack_ms", &0u32),
            ("attack_power_from_agility", &false),
            ("clears_snares", &false),
            ("entry_chance_spell", &0u32),
            ("blocks_mounting", &blocks_mounting),
        ],
    );
}

const ROGUE: u8 = 4;
const STEALTH_FORM: u32 = 30;
const STEALTH: u32 = 5090985;
const STEALTH_OPENER: u32 = 5090986;
const UNSAFE_IN_STEALTH: u32 = 5090987;

/// A logged-in level 20 rogue with 80 energy who knows a Stealth shaped like 1784: it enters Form
/// 30, stealths and slows, and breaks on damage.
fn rogue_with_stealth(name: &str) -> (Standalone, ReducerConnection) {
    let (shard, wire) = logged_in(name, ROGUE, 0);
    shard.assert_call("debug_set_power", &[DRUID_GUID, "80"]);
    install_own_pool_form(
        &shard,
        (STEALTH_FORM, "Stealth", STEALTH),
        (false, false),
        &[
            (A_STEALTH, 5, 0, P_NONE),
            (A_MOD_SPEED, -50, i32::from(SPEED_MOVE), P_SPEED_KIND),
        ],
    );
    // Stealth 1784 breaks on damage, action and attacking (bits 0, 8 and 10).
    shard.assert_sql(&format!(
        "UPDATE game_spell SET aura_interrupt = 1281, dispel_type = 5 WHERE spell_id = {STEALTH}"
    ));
    (shard, wire)
}

fn stealth_auras(shard: &Standalone) -> usize {
    shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = 1 AND spell_id = {STEALTH}"
        ))
        .len()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn stealth_is_a_form_that_keeps_energy_and_a_break_ends_all_of_it() {
    let (shard, _wire) = rogue_with_stealth("forms-stealth");
    insert_spell(
        &shard,
        UNSAFE_IN_STEALTH,
        "Unsafe in Stealth",
        (0, 0, 0),
        &[(A_MOD_STAT, 1, i32::from(STAT_STR), P_STAT_ID)],
    );
    enter(&shard, STEALTH);
    assert_eq!(stealth_auras(&shard), 3, "Form, stealth and slow");
    assert_eq!(client_form(&shard), STEALTH_FORM);
    assert_eq!(
        pools(&shard),
        ((ENERGY, 80, 100), (NO_RESERVE_POOL, 0, 0)),
        "vmangos keeps a rogue's energy in Stealth"
    );

    cast(&shard, UNSAFE_IN_STEALTH);
    assert_eq!(stealth_auras(&shard), 0, "the break ends every effect");
    assert_eq!(client_form(&shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn sap_without_the_talent_breaks_stealth_unless_the_attribute_spares_it() {
    let (shard, _wire) = rogue_with_stealth("forms-sap-stealth");
    insert_spell(
        &shard,
        STEALTH_OPENER,
        "Sap icon",
        (0, 0, CAST_FLAG_SAP_ICON | CAST_FLAG_AIMS_AT_ENEMIES),
        &[(A_MOD_STAT, 1, i32::from(STAT_STR), P_STAT_ID)],
    );
    enter(&shard, STEALTH);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes_ex = 32 WHERE spell_id = {STEALTH_OPENER}"
    ));
    cast(&shard, STEALTH_OPENER);
    assert_eq!(stealth_auras(&shard), 3);

    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes_ex = 0 WHERE spell_id = {STEALTH_OPENER}"
    ));
    cast(&shard, STEALTH_OPENER);
    assert_eq!(stealth_auras(&shard), 0);
    assert_eq!(client_form(&shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_rogue_can_use_an_opener_only_in_stealth() {
    let (shard, _wire) = rogue_with_stealth("forms-stealth-opener");
    insert_spell(
        &shard,
        STEALTH_OPENER,
        "Opener",
        (0, 0, 0),
        &[(A_MOD_STAT, 1, i32::from(STAT_STR), P_STAT_ID)],
    );
    // Ambush, Garrote, Cheap Shot, Sap and Pick Pocket name Stealth in Spell.dbc `Stances`.
    require_forms(&shard, STEALTH_OPENER, &[STEALTH_FORM], &[]);
    let casts = || {
        ready(&shard);
        shard
            .call(
                "debug_force_cast",
                &[DRUID_GUID, &STEALTH_OPENER.to_string()],
            )
            .status
            .success()
    };
    assert!(!casts(), "outside Stealth");
    enter(&shard, STEALTH);
    assert!(casts(), "in Stealth");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_self_cast_can_require_stealth_without_a_form_requirement() {
    let (shard, _wire) = rogue_with_stealth("forms-stealth-attribute");
    insert_spell(
        &shard,
        STEALTH_OPENER,
        "Stealth only",
        (0x0002_0000, 0, 0),
        &[(A_MOD_STAT, 1, i32::from(STAT_STR), P_STAT_ID)],
    );
    assert!(!casts_succeed(&shard, STEALTH_OPENER));
    enter(&shard, STEALTH);
    assert!(casts_succeed(&shard, STEALTH_OPENER));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn publish_repair_ends_a_stealth_left_without_its_stealth_aura() {
    let (shard, _wire) = rogue_with_stealth("forms-stealth-remnant");
    enter(&shard, STEALTH);
    // An earlier break shed only the A_STEALTH Aura.
    shard.assert_sql(&format!(
        "DELETE FROM game_aura WHERE target_guid = 1 AND eff_kind = {A_STEALTH}"
    ));
    shard.assert_call("debug_repair_after_publish", &[]);
    assert_eq!(stealth_auras(&shard), 0);
    assert_eq!(client_form(&shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_druid_leaving_cat_form_for_an_own_pool_form_shows_mana() {
    const TRAVEL_FORM: u32 = 5090988;
    let (shard, _wire) = feral_druid("forms-own-pool");
    install_own_pool_form(&shard, (3, "Travel Form", TRAVEL_FORM), (true, true), &[]);
    // Castable in Cat Form, so the switch skips the client's cancel.
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = 0 WHERE spell_id = {TRAVEL_FORM}"
    ));
    enter(&shard, CAT_FORM);
    shard.assert_call("debug_set_power", &[DRUID_GUID, "60"]);
    enter(&shard, TRAVEL_FORM);
    assert_eq!(client_form(&shard), 3);
    assert_eq!(pools(&shard), ((MANA, 700, 1000), (NO_RESERVE_POOL, 0, 0)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn moonkin_form_keeps_its_unit_from_mounting() {
    use lyracore_package_delta::fixture_ids::{
        FIXTURE_MOUNT_SPELL, LEARN_APPRENTICE_RIDING_SPELL_ID, RIDING_TRAINER_ENTRY,
    };
    const MOONKIN_FORM: u32 = 5090989;
    let shard = spawned("forms-moonkin-mount");
    // Moonkin Form's SHAPESHIFT_FLAG_STANCE lets spells treat the unit as unshifted, but vmangos
    // Unit::IsInDisallowedMountForm names it.
    install_own_pool_form(
        &shard,
        (31, "Moonkin Form", MOONKIN_FORM),
        (false, true),
        &[],
    );
    shard.assert_call("debug_set_money", &[WARRIOR, "1000"]);
    shard.assert_call(
        "debug_spawn_at_feet",
        &[WARRIOR, &RIDING_TRAINER_ENTRY.to_string(), "5"],
    );
    let trainer = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {RIDING_TRAINER_ENTRY}"
    ))[0]["guid"]
        .clone();
    shard.assert_call(
        "gw_trainer_buy",
        &[
            &support::actor(WARRIOR),
            &trainer,
            &LEARN_APPRENTICE_RIDING_SPELL_ID.to_string(),
        ],
    );
    let mounts = || {
        ready(&shard);
        shard
            .call(
                "debug_force_cast",
                &[WARRIOR, &FIXTURE_MOUNT_SPELL.to_string()],
            )
            .status
            .success()
    };
    enter(&shard, MOONKIN_FORM);
    assert!(!mounts(), "in Moonkin Form");
    shard.assert_call(
        "debug_shed_spell_auras",
        &[WARRIOR, &MOONKIN_FORM.to_string()],
    );
    assert!(mounts(), "out of it");
}

const NIGHT_ELF: u8 = 4;
const TAUREN: u8 = 6;
const WOLF_MODEL_TEMPLATE: u32 = 12861;
const WOLF_MODEL: u32 = 1825;
const WOLF_TRANSFORM: u32 = 5090001;
const WOLF_SCALE: f32 = 1.5;

/// A level 20 druid of `race` who can enter the feral Forms.
fn druid_of_race(name: &str, race: u8) -> Standalone {
    let shard = fixture(name);
    shard.assert_sql(&format!(
        "UPDATE game_character SET class = 11, race = {race} WHERE guid = 1"
    ));
    shard.assert_call("debug_spawn_player_entity", &[WARRIOR]);
    shard.assert_call("debug_set_level", &[WARRIOR, "20"]);
    shard.assert_call("debug_seed_druid_forms", &[]);
    shard
}

/// The unit's shown model, native model and scale.
fn model(shard: &Standalone) -> (u32, u32, f32) {
    let unit = warrior(shard);
    (
        number(&unit, "display_id"),
        number(&unit, "native_display_id"),
        number(&unit, "scale_x"),
    )
}

fn assert_scale(shown: f32, expected: f32) {
    assert!((shown - expected).abs() < 1e-6, "{shown} is not {expected}");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_night_elf_and_a_tauren_in_cat_form_show_their_teams_model_at_cat_scale() {
    for (race, cat_model) in [(NIGHT_ELF, 892), (TAUREN, 8571)] {
        let shard = druid_of_race(&format!("forms-cat-model-{race}"), race);
        enter(&shard, CAT_FORM);
        let (shown, _, scale) = model(&shard);
        assert_eq!(shown, cat_model, "race {race}");
        assert_scale(scale, 0.8);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_bear_forms_show_their_teams_model_at_full_scale() {
    for (race, form_spell, bear_model) in [
        (NIGHT_ELF, BEAR_FORM, 2281),
        (TAUREN, BEAR_FORM, 2289),
        (TAUREN, DIRE_BEAR_FORM, 2289),
    ] {
        let shard = druid_of_race(&format!("forms-bear-model-{race}-{form_spell}"), race);
        enter(&shard, form_spell);
        let (shown, _, scale) = model(&shard);
        assert_eq!(shown, bear_model, "race {race}, spell {form_spell}");
        assert_scale(scale, 1.0);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn leaving_a_form_restores_the_native_model_and_scale() {
    for race in [NIGHT_ELF, TAUREN] {
        let shard = druid_of_race(&format!("forms-leave-model-{race}"), race);
        let native = model(&shard);
        enter(&shard, CAT_FORM);
        assert_ne!(model(&shard).0, native.0);
        leave(&shard, CAT_FORM);
        let (shown, native_display, scale) = model(&shard);
        assert_eq!((shown, native_display), (native.0, native.1), "race {race}");
        assert_scale(scale, native.2);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_stance_keeps_the_units_own_model() {
    let shard = spawned("forms-stance-model");
    let native = model(&shard);
    enter(&shard, DEFENSIVE_STANCE);
    assert_eq!(model(&shard), native);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_transform_during_a_form_wins_and_the_form_model_returns_when_it_ends() {
    let shard = druid_of_race("forms-transform-model", NIGHT_ELF);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET entry = {WOLF_MODEL_TEMPLATE}, display_id = {WOLF_MODEL}, \
         scale = {WOLF_SCALE} WHERE entry = {}",
        lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY
    ));
    insert_spell(
        &shard,
        WOLF_TRANSFORM,
        "Wolf transform",
        (0, 0, 0),
        &[(A_TRANSFORM, 0, WOLF_MODEL_TEMPLATE as i32, P_ENTRY)],
    );
    enter(&shard, CAT_FORM);
    assert_eq!(model(&shard).0, 892);
    cast(&shard, WOLF_TRANSFORM);
    let (shown, _, scale) = model(&shard);
    assert_eq!(shown, WOLF_MODEL, "the transform wins over Cat Form");
    assert_scale(scale, WOLF_SCALE);
    shard.assert_call(
        "debug_shed_spell_auras",
        &[WARRIOR, &WOLF_TRANSFORM.to_string()],
    );
    let (shown, _, scale) = model(&shard);
    assert_eq!(shown, 892, "Cat Form's model returns");
    assert_scale(scale, 0.8);
}

const LEADER_OF_THE_PACK_TALENT: u32 = 17007;
const LEADER_OF_THE_PACK: u32 = 24932;
const HEART_OF_THE_WILD: [u32; 5] = [17003, 17004, 17005, 17006, 24894];
const HEART_OF_THE_WILD_CAT: u32 = 24900;
const HEART_OF_THE_WILD_BEAR: u32 = 24899;
const FERAL_COMBAT_TAB: u32 = 281;
// One Aura pass: game_aura_schedule runs every second, 20 ticks of the 50 ms virtual clock.
const AURA_PASS_TICKS: &str = "20";

/// The amount of the Aura of `spell` that a unit holds, if it holds one.
fn amount_on(shard: &Standalone, guid: u64, spell: u32) -> Option<i32> {
    shard
        .query_rows(&format!(
            "SELECT amount FROM game_aura WHERE target_guid = {guid} AND spell_id = {spell}"
        ))
        .first()
        .map(|row| number(row, "amount"))
}

fn druid_amount(shard: &Standalone, spell: u32) -> Option<i32> {
    amount_on(shard, 1, spell)
}

fn learn_leader_of_the_pack(shard: &Standalone) {
    shard.assert_call(
        "debug_learn_spell",
        &[DRUID_GUID, &LEADER_OF_THE_PACK_TALENT.to_string()],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn leader_of_the_pack_comes_with_each_feral_form_for_a_druid_who_knows_it() {
    let (shard, _wire) = feral_druid("forms-leader-of-the-pack");
    enter(&shard, CAT_FORM);
    assert!(
        !aura_spells(&shard).contains(&LEADER_OF_THE_PACK),
        "vmangos HandleShapeshiftBoosts casts 24932 only when the druid HasSpell(17007)"
    );
    leave(&shard, CAT_FORM);

    learn_leader_of_the_pack(&shard);
    for form in [CAT_FORM, BEAR_FORM, DIRE_BEAR_FORM] {
        enter(&shard, form);
        assert!(aura_spells(&shard).contains(&LEADER_OF_THE_PACK), "{form}");
        leave(&shard, form);
        assert!(!aura_spells(&shard).contains(&LEADER_OF_THE_PACK), "{form}");
    }
}

/// A Character of the fixture Account standing five yards from the druid, in its Group, both of
/// one friendly faction.
fn party_member(shard: &Standalone) -> u64 {
    shard.assert_call(
        "create_character",
        &["1", "\"Member\"", "1", "1", "0", "0", "0", "0", "0", "0"],
    );
    let member: u64 = number(
        &shard.query_rows("SELECT guid FROM game_character WHERE name = 'Member'")[0],
        "guid",
    );
    let druid = warrior(shard);
    shard.assert_sql(&format!(
        "UPDATE game_character SET map_id = {}, x = {}, y = {}, z = {} WHERE guid = {member}",
        druid["map_id"],
        number::<f32>(&druid, "x") + 5.0,
        druid["y"],
        druid["z"]
    ));
    shard.assert_call("debug_spawn_player_entity", &[&member.to_string()]);
    // The fixture imports no faction templates, and an area Aura reaches only a friendly member.
    const PARTY_FACTION: u32 = 24_933;
    shard.insert_row(
        "game_faction_template",
        &[
            ("id", &PARTY_FACTION),
            ("faction", &PARTY_FACTION),
            ("faction_group", &1),
            ("friend_group", &1),
            ("enemy_group", &2),
        ],
    );
    for guid in [1, member] {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET faction_template = {PARTY_FACTION} WHERE guid = {guid}"
        ));
    }
    const GROUP: u64 = 24_932;
    shard.insert_row(
        "game_group",
        &[("group_id", &GROUP), ("leader_guid", &1u64)],
    );
    let no_identity = format!("0x{}", "00".repeat(32));
    for (id, character_guid) in [(GROUP * 10, 1u64), (GROUP * 10 + 1, member)] {
        shard.insert_row(
            "game_group_member",
            &[
                ("id", &id),
                ("group_id", &GROUP),
                ("character_guid", &character_guid),
                ("owner_identity", &no_identity),
            ],
        );
    }
    member
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn leader_of_the_pack_reaches_a_party_member_and_leaves_them_with_the_form() {
    let (shard, _wire) = feral_druid("forms-leader-of-the-pack-party");
    learn_leader_of_the_pack(&shard);
    let member = party_member(&shard);
    enter(&shard, CAT_FORM);
    shard.assert_call("debug_advance_roll_batch", &[AURA_PASS_TICKS]);
    let druid_crit = druid_amount(&shard, LEADER_OF_THE_PACK);
    assert!(druid_crit.is_some());
    assert_eq!(
        amount_on(&shard, member, LEADER_OF_THE_PACK),
        druid_crit,
        "vmangos AreaAura::Update gives the Subgroup member the druid's 24932"
    );

    leave(&shard, CAT_FORM);
    assert_eq!(druid_amount(&shard, LEADER_OF_THE_PACK), None);
    assert_eq!(
        amount_on(&shard, member, LEADER_OF_THE_PACK),
        None,
        "the copy goes with the druid's Aura, before the next pass"
    );
}

/// The casters of the Auras of Leader of the Pack that a unit holds.
fn leader_of_the_pack_casters(shard: &Standalone, guid: u64) -> Vec<u64> {
    shard
        .query_rows(&format!(
            "SELECT caster_guid FROM game_aura WHERE target_guid = {guid} AND spell_id = {LEADER_OF_THE_PACK}"
        ))
        .iter()
        .map(|row| number(row, "caster_guid"))
        .collect()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_druid_holding_another_druids_leader_of_the_pack_takes_its_own_in_cat_form() {
    let (shard, _wire) = feral_druid("forms-leader-of-the-pack-two-druids");
    learn_leader_of_the_pack(&shard);
    let other = party_member(&shard);
    shard.assert_call(
        "debug_learn_spell",
        &[&other.to_string(), &LEADER_OF_THE_PACK_TALENT.to_string()],
    );
    enter(&shard, CAT_FORM);
    shard.assert_call("debug_advance_roll_batch", &[AURA_PASS_TICKS]);
    assert_eq!(leader_of_the_pack_casters(&shard, other), vec![1]);

    shard.assert_call(
        "debug_force_cast",
        &[&other.to_string(), &CAT_FORM.to_string()],
    );
    assert_eq!(
        leader_of_the_pack_casters(&shard, other),
        vec![other],
        "vmangos AddSpellAuraHolder removes the other caster's 24932 for the druid's own"
    );
    shard.assert_call("debug_advance_roll_batch", &[AURA_PASS_TICKS]);
    assert_eq!(
        leader_of_the_pack_casters(&shard, other),
        vec![other],
        "vmangos AreaAura::Update gives no copy to a unit that holds 24932"
    );
    leave(&shard, CAT_FORM);
    assert_eq!(leader_of_the_pack_casters(&shard, other), vec![other]);
}

/// A logged-in feral druid whose Feral Combat tree offers Heart of the Wild, whose five ranks raise
/// Intellect by 4, 8, 12, 16 and 20 percent as Spell.dbc gives them.
fn druid_with_heart_of_the_wild(name: &str) -> (Standalone, ReducerConnection) {
    let (shard, wire) = feral_druid(name);
    for (rank, spell) in (1..).zip(HEART_OF_THE_WILD) {
        insert_spell(
            &shard,
            spell,
            "Heart of the Wild",
            (0x1D0, 0, 0),
            &[(A_MOD_STAT_PCT, 4 * rank, i32::from(STAT_INT), P_STAT_ID)],
        );
    }
    shard.insert_row(
        "game_talent_tab",
        &[
            ("tab_id", &FERAL_COMBAT_TAB),
            ("name", &"Feral Combat"),
            ("class_mask", &(1u32 << 10)),
            ("race_mask", &0u32),
            ("order_index", &1u8),
        ],
    );
    shard.insert_row(
        "game_talent",
        &[
            ("talent_id", &HEART_OF_THE_WILD[0]),
            ("name", &"Heart of the Wild"),
            ("tree_id", &0u8),
            ("tier", &0u8),
            ("column", &0u8),
            ("max_rank", &5u8),
            ("required_talent_id", &0u32),
            ("required_points_in_tree", &0u32),
            ("spell_id", &HEART_OF_THE_WILD[0]),
            ("tab_id", &FERAL_COMBAT_TAB),
            ("rank_spell_2", &HEART_OF_THE_WILD[1]),
            ("rank_spell_3", &HEART_OF_THE_WILD[2]),
            ("rank_spell_4", &HEART_OF_THE_WILD[3]),
            ("rank_spell_5", &HEART_OF_THE_WILD[4]),
        ],
    );
    (shard, wire)
}

fn learn_heart_of_the_wild_to_rank(shard: &Standalone, rank: usize) {
    for _ in 0..rank {
        shard.assert_call(
            "debug_learn_talent",
            &[DRUID_GUID, &HEART_OF_THE_WILD[0].to_string()],
        );
    }
    assert_eq!(
        druid_amount(shard, HEART_OF_THE_WILD[rank - 1]),
        Some(4 * rank as i32)
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn heart_of_the_wild_gives_cat_strength_and_bear_stamina_at_the_talent_ranks_amount() {
    let (shard, _wire) = druid_with_heart_of_the_wild("forms-heart-of-the-wild");
    learn_heart_of_the_wild_to_rank(&shard, 3);
    let bonuses = |shard: &Standalone| {
        (
            druid_amount(shard, HEART_OF_THE_WILD_CAT),
            druid_amount(shard, HEART_OF_THE_WILD_BEAR),
        )
    };
    enter(&shard, CAT_FORM);
    assert_eq!(
        bonuses(&shard),
        (Some(12), None),
        "vmangos casts 24900 with CastCustomSpell at rank 3's 12 percent"
    );
    leave(&shard, CAT_FORM);
    assert_eq!(bonuses(&shard), (None, None));
    for form in [BEAR_FORM, DIRE_BEAR_FORM] {
        enter(&shard, form);
        assert_eq!(bonuses(&shard), (None, Some(12)), "{form}");
        leave(&shard, form);
        assert_eq!(bonuses(&shard), (None, None), "{form}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn world_entry_in_cat_form_recasts_heart_of_the_wild_at_the_current_rank() {
    let (shard, _first) = druid_with_heart_of_the_wild("forms-heart-of-the-wild-relog");
    learn_heart_of_the_wild_to_rank(&shard, 2);
    enter(&shard, CAT_FORM);
    assert_eq!(druid_amount(&shard, HEART_OF_THE_WILD_CAT), Some(8));
    shard.assert_call(
        "debug_learn_talent",
        &[DRUID_GUID, &HEART_OF_THE_WILD[0].to_string()],
    );
    assert_eq!(
        druid_amount(&shard, HEART_OF_THE_WILD_CAT),
        Some(8),
        "vmangos casts 24900 only when the Form's Aura applies"
    );
    shard.assert_call("debug_logout_character", &[DRUID_GUID]);
    let _second = log_in(&shard, 43);
    assert_eq!(shapeshift_spells(&shard), vec![CAT_FORM]);
    assert_eq!(
        druid_amount(&shard, HEART_OF_THE_WILD_CAT),
        Some(12),
        "loading the Form's Aura runs HandleShapeshiftBoosts again at rank 3"
    );
}

const CANCELLED_BY_SHAPESHIFT: u32 = 5090990;
const KEPT_BY_SHAPESHIFT: u32 = 5090991;
const BREAKS_ON_SHAPESHIFT: u32 = 4;

/// Two self buffs, the first of which carries AURA_INTERRUPT_SHAPESHIFTING_CANCELS.
fn cast_shapeshift_cancelled_and_kept_buffs(shard: &Standalone) {
    for (spell, name) in [
        (CANCELLED_BY_SHAPESHIFT, "Cancelled by shapeshift"),
        (KEPT_BY_SHAPESHIFT, "Kept by shapeshift"),
    ] {
        insert_spell(
            shard,
            spell,
            name,
            (0, 0, 0),
            &[(A_MOD_STAT, 1, i32::from(STAT_STR), P_STAT_ID)],
        );
    }
    shard.assert_sql(&format!(
        "UPDATE game_spell SET aura_interrupt = {BREAKS_ON_SHAPESHIFT} WHERE spell_id = {CANCELLED_BY_SHAPESHIFT}"
    ));
    cast(shard, CANCELLED_BY_SHAPESHIFT);
    cast(shard, KEPT_BY_SHAPESHIFT);
    let held = aura_spells(shard);
    assert!(held.contains(&CANCELLED_BY_SHAPESHIFT) && held.contains(&KEPT_BY_SHAPESHIFT));
}

fn casts_succeed(shard: &Standalone, spell: u32) -> bool {
    ready(shard);
    shard
        .call("debug_force_cast", &[WARRIOR, &spell.to_string()])
        .status
        .success()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn entering_a_shapeshifted_form_ends_the_auras_that_shapeshifting_cancels() {
    let (shard, _wire) = feral_druid("forms-shapeshift-cancels");
    cast_shapeshift_cancelled_and_kept_buffs(&shard);

    enter(&shard, BEAR_FORM);
    let held = aura_spells(&shard);
    assert!(!held.contains(&CANCELLED_BY_SHAPESHIFT));
    assert!(held.contains(&KEPT_BY_SHAPESHIFT));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_unit_in_a_shapeshifted_form_refuses_an_aura_that_shapeshifting_cancels() {
    let (shard, _wire) = feral_druid("forms-shapeshift-refuses");
    cast_shapeshift_cancelled_and_kept_buffs(&shard);
    enter(&shard, BEAR_FORM);

    assert!(
        !casts_succeed(&shard, CANCELLED_BY_SHAPESHIFT),
        "vmangos CheckCast returns SPELL_FAILED_BAD_TARGETS for a self-cast"
    );
    assert!(!aura_spells(&shard).contains(&CANCELLED_BY_SHAPESHIFT));
    assert!(casts_succeed(&shard, KEPT_BY_SHAPESHIFT));

    leave(&shard, BEAR_FORM);
    assert!(casts_succeed(&shard, CANCELLED_BY_SHAPESHIFT));
    assert!(aura_spells(&shard).contains(&CANCELLED_BY_SHAPESHIFT));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn entering_a_stance_keeps_the_auras_that_shapeshifting_cancels() {
    let shard = spawned("forms-stance-keeps-shapeshift-cancelled");
    cast_shapeshift_cancelled_and_kept_buffs(&shard);

    enter(&shard, DEFENSIVE_STANCE);
    let held = aura_spells(&shard);
    assert!(held.contains(&CANCELLED_BY_SHAPESHIFT));
    assert!(held.contains(&KEPT_BY_SHAPESHIFT));

    shard.assert_call(
        "debug_shed_spell_auras",
        &[WARRIOR, &CANCELLED_BY_SHAPESHIFT.to_string()],
    );
    assert!(
        casts_succeed(&shard, CANCELLED_BY_SHAPESHIFT),
        "a stance is not shapeshifted"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn feline_grace_shortens_a_fall_only_in_cat_form() {
    const FELINE_GRACE: u32 = 5090990;
    let (shard, mut wire) = feral_druid("forms-feline-grace");
    // Feline Grace 20719: 17 yd of SPELL_AURA_SAFE_FALL (144), in Cat Form (Form 1) only.
    insert_spell(
        &shard,
        FELINE_GRACE,
        "Feline Grace fixture",
        (SPELL_ATTR_PASSIVE, 0, 0),
        &[(A_FLAG, 17, 0, P_NONE)],
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET p_1 = 144 WHERE spell_id = {FELINE_GRACE}"
    ));
    require_forms(&shard, FELINE_GRACE, &[1], &[]);
    shard.assert_call(
        "debug_learn_spell",
        &[DRUID_GUID, &FELINE_GRACE.to_string()],
    );

    // A 21.72 yd fall costs 148 of 1000 health, and nothing once 17 yd come off.
    assert_eq!(health_lost_in_a_fall(&shard, &mut wire, 1_000), 148);
    enter(&shard, CAT_FORM);
    assert_eq!(health_lost_in_a_fall(&shard, &mut wire, 2_000), 0);
    leave(&shard, CAT_FORM);
    assert_eq!(health_lost_in_a_fall(&shard, &mut wire, 3_000), 148);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_physical_damage_taken_modifiers_scale_a_landing() {
    const PROTECTION: u32 = 5_090_992;
    let (shard, mut wire) = feral_druid("forms-physical-fall");
    insert_spell(
        &shard,
        PROTECTION,
        "Fall protection fixture",
        (SPELL_ATTR_PASSIVE, 0, 0),
        &[
            (A_MOD_DAMAGE_TAKEN, -50, 1, P_SCHOOL_MASK),
            (A_MOD_DAMAGE_TAKEN, -50, 4, P_SCHOOL_MASK),
        ],
    );
    shard.assert_call("debug_learn_spell", &[DRUID_GUID, &PROTECTION.to_string()]);
    assert_eq!(health_lost_in_a_fall(&shard, &mut wire, 1_000), 74);
}

/// Lands the Character where it stands after a 1.5 s fall, from 1000 of 1000 health.
fn health_lost_in_a_fall(
    shard: &Standalone,
    wire: &mut ReducerConnection,
    move_time_ms: u32,
) -> u32 {
    shard.assert_sql(
        "UPDATE game_world_entity SET godmode = false, health = 1000, max_health = 1000 \
         WHERE guid = 1",
    );
    let at = warrior(shard);
    let [x, y, z, o] = ["x", "y", "z", "orientation"].map(|column| number::<f32>(&at, column));
    for (opcode, flags, timestamp, altitude, elapsed) in [
        (
            lyracore_protocol::codec::CMSG_MOVE_FALL_RESET_OPCODE,
            lyracore_shared::movement_flags::FALLING_FAR,
            move_time_ms - 1,
            z + 21.72,
            0u32,
        ),
        (
            lyracore_shared::opcodes::movement::MSG_MOVE_FALL_LAND,
            0,
            move_time_ms,
            z,
            1_500,
        ),
    ] {
        let mut body = flags.to_le_bytes().to_vec();
        body.extend_from_slice(&timestamp.to_le_bytes());
        for value in [x, y, altitude, o] {
            body.extend_from_slice(&value.to_le_bytes());
        }
        body.extend_from_slice(&elapsed.to_le_bytes());
        wire.call("native_world_receive", json!([opcode, body]))
            .unwrap();
    }
    1_000 - number::<u32>(&warrior(shard), "health")
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn feral_passives_scale_attack_power_from_spell_level_up_to_their_own_cap() {
    let (shard, mut wire) = feral_druid("feral-passive-level");
    shard.assert_sql("UPDATE game_world_entity SET level = 60 WHERE guid = 1");
    for (form, passive, spell_level, max_level, per_level, expected) in [
        (CAT_FORM, CAT_PASSIVE, 20, 0, 2, 120),
        (BEAR_FORM, BEAR_PASSIVES[0], 10, 40, 3, 120),
        (DIRE_BEAR_FORM, DIRE_BEAR_PASSIVE, 40, 70, 3, 180),
    ] {
        shard.assert_sql(&format!("UPDATE game_spell SET spell_level = {spell_level}, base_level = {spell_level}, max_level = {max_level} WHERE spell_id = {passive}"));
        shard.assert_sql(&format!("UPDATE game_spell_effect SET per_level = {per_level}.0 WHERE spell_id = {passive} AND effect_index = 0"));
        wire.drain_packets();
        ready(&shard);
        wire.call("debug_force_cast", json!([1, form])).unwrap();
        let rows = shard.query_rows(&format!("SELECT amount FROM game_aura WHERE target_guid = 1 AND spell_id = {passive} AND eff_p0 = {COMBAT_ATTACK_POWER}"));
        assert_eq!(rows[0]["amount"], expected.to_string(), "form {form}");
        let mut mods = vec![];
        for packet in wire.drain_packets() {
            if packet.opcode != Some(0xa9) {
                continue;
            }
            let decoded = wire_client::decode::decode(0xa9, &packet.body).unwrap();
            use wire_client::decode::Field;
            if let Some(Field::List(objects)) = decoded.fields.get("objects") {
                for object in objects {
                    let Field::Object(object) = object else {
                        continue;
                    };
                    if object.get("guid") != Some(&Field::Guid(1)) {
                        continue;
                    }
                    if let Some(Field::Object(values)) = object.get("values") {
                        if let Some(Field::Unsigned(value)) = values.get("field_166") {
                            mods.push(*value);
                        }
                    }
                }
            }
        }
        assert_eq!(mods.last(), Some(&expected), "form {form}");
        leave(&shard, form);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn furor_and_enrage_children_take_their_slots_before_the_parent_holder() {
    let (shard, _wire) = druid_with_entry_chance("form-entry-slots", 17061, &[1, 5, 8]);
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &((u64::from(FUROR_RAGE) << 2) | 1)),
            ("spell_id", &FUROR_RAGE),
            ("effect_index", &1),
            ("target", &T_SELF),
            ("kind", &A_FLAG),
            ("p_0_kind", &P_FLAG),
            ("p_1", &94),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell SET duration_ms = 3000 WHERE spell_id = {FUROR_RAGE}"
    ));
    let slot = |spell: u32| -> u32 {
        let rows = shard.query_rows(&format!(
            "SELECT slot FROM game_aura WHERE target_guid = 1 AND spell_id = {spell}"
        ));
        assert!(!rows.is_empty(), "missing aura {spell}");
        let n = number(&rows[0], "slot");
        assert!(n < 32, "invisible buff {spell}");
        n
    };
    enter(&shard, BEAR_FORM);
    assert!(slot(FUROR_RAGE) < slot(BEAR_FORM));
    insert_spell(&shard, 25503, "Armor penalty", (0, 0, 0), &[]);
    add_armor_effect(&shard, 25503, 1, -27, RESISTANCE_BASE_PCT);
    insert_spell(
        &shard,
        5229,
        "Enrage",
        (0, 0, 0),
        &[(A_FLAG, 0, 0, P_FLAG), (E_SCRIPTED, 0, 0, P_NONE)],
    );
    shard.assert_sql(
        "UPDATE game_spell SET duration_ms = 10000 WHERE spell_id = 25503 OR spell_id = 5229",
    );
    cast(&shard, 5229);
    assert!(slot(25503) < slot(5229));
}
