mod support;

use std::collections::BTreeMap;

use lyracore_package_delta::fixture_ids::{PROFESSION_TRAINER_ENTRY, TEST_WOLF_ENTRY};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::guid;
use lyracore_shared::spell::taxonomy::{A_FLAG, E_SANCTUARY, T_SELF};
use support::Standalone;

const PLAYER_GUID: u64 = 1;
const MANA_BURN: u32 = 8129;
const TEST_WOLF_GUID: u64 = guid::creature(TEST_WOLF_ENTRY, 1);
const TRAINER_GUID: u64 = guid::creature(PROFESSION_TRAINER_ENTRY, 1);

type SqlRow = BTreeMap<String, String>;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_new_timed_cast_replaces_only_the_casters_pending_rows() {
    let mut standalone = Standalone::start("pending-cast-replacement");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("debug_spawn_player_entity", &["1"]);
    support::give_active_mana(&standalone, TEST_WOLF_GUID, 100);
    standalone
        .assert_sql("UPDATE game_spell SET cast_time_ms = 60000, gcd_ms = 0 WHERE spell_id = 8129");

    assert!(pending_casts(&standalone).is_empty());

    cast_at(
        &standalone,
        PLAYER_GUID,
        TEST_WOLF_GUID,
        [12.5, 13.25, 42.0],
    );
    let first_rows = pending_casts(&standalone);
    let first = only_cast_for(&first_rows, PLAYER_GUID);
    assert_pending_payload(first, PLAYER_GUID, TEST_WOLF_GUID, ["12.5", "13.25", "42"]);
    assert_one_shot(first);
    let first_id = first["scheduled_id"].clone();

    cast_at(&standalone, TEST_WOLF_GUID, PLAYER_GUID, [20.0, 21.0, 22.0]);
    let two_casters = pending_casts(&standalone);
    assert_eq!(two_casters.len(), 2);
    let wolf_before = only_cast_for(&two_casters, TEST_WOLF_GUID).clone();

    cast_at(&standalone, TRAINER_GUID, PLAYER_GUID, [30.0, 31.0, 32.0]);
    standalone.assert_call(
        "debug_reassign_pending_casts",
        &[&TRAINER_GUID.to_string(), &PLAYER_GUID.to_string()],
    );
    let staged = pending_casts(&standalone);
    assert_eq!(casts_for(&staged, PLAYER_GUID).len(), 2);
    assert_eq!(only_cast_for(&staged, TEST_WOLF_GUID), &wolf_before);
    let stale_ids: Vec<String> = casts_for(&staged, PLAYER_GUID)
        .into_iter()
        .map(|row| row["scheduled_id"].clone())
        .collect();
    assert!(stale_ids.contains(&first_id));

    cast_at(
        &standalone,
        PLAYER_GUID,
        TEST_WOLF_GUID,
        [101.5, 102.25, 103.75],
    );

    let replaced = pending_casts(&standalone);
    assert_eq!(replaced.len(), 2);
    assert_eq!(only_cast_for(&replaced, TEST_WOLF_GUID), &wolf_before);
    let player = only_cast_for(&replaced, PLAYER_GUID);
    assert!(!stale_ids.contains(&player["scheduled_id"]));
    assert_pending_payload(
        player,
        PLAYER_GUID,
        TEST_WOLF_GUID,
        ["101.5", "102.25", "103.75"],
    );
    assert_one_shot(player);
}

const PERMANENT_FEIGN_DEATH: u32 = 29266;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn permanent_feign_death_interrupts_a_hostile_cast_at_the_creature() {
    let mut standalone = Standalone::start("permanent-feign-death-interrupt");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("debug_spawn_player_entity", &["1"]);
    support::give_active_mana(&standalone, TEST_WOLF_GUID, 100);
    standalone
        .assert_sql("UPDATE game_spell SET cast_time_ms = 60000, gcd_ms = 0 WHERE spell_id = 8129");
    // 29266 as the spell import shapes it: a self Dummy Aura (Spell.dbc aura 4).
    standalone.insert_row(
        "game_spell",
        &[
            ("spell_id", &PERMANENT_FEIGN_DEATH),
            ("name", &"Permanent Feign Death"),
            ("duration_ms", &600_000),
            ("gcd_ms", &0),
        ],
    );
    standalone.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(PERMANENT_FEIGN_DEATH, 0)),
            ("spell_id", &PERMANENT_FEIGN_DEATH),
            ("kind", &A_FLAG),
            ("target", &T_SELF),
            ("p_1", &4),
        ],
    );

    cast_at(&standalone, PLAYER_GUID, TEST_WOLF_GUID, [0.0, 0.0, 0.0]);
    only_cast_for(&pending_casts(&standalone), PLAYER_GUID);

    // vmangos Unit::SetFeignDeath calls InterruptSpellsCastedOnMe.
    standalone.assert_call(
        "debug_cast_spell_at",
        &[
            &TEST_WOLF_GUID.to_string(),
            &PERMANENT_FEIGN_DEATH.to_string(),
            &TEST_WOLF_GUID.to_string(),
            "0",
            "0",
            "0",
        ],
    );
    assert!(
        !standalone
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {TEST_WOLF_GUID} \
                 AND spell_id = {PERMANENT_FEIGN_DEATH}"
            ))
            .is_empty(),
        "the wolf feigns death"
    );
    assert!(
        casts_for(&pending_casts(&standalone), PLAYER_GUID).is_empty(),
        "the Character's Mana Burn at the feigning wolf is interrupted"
    );
}

const SANCTUARY: u32 = 14093;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_sanctuary_stops_the_hostile_cast_at_its_target() {
    let mut standalone = Standalone::start("sanctuary-interrupt");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("debug_spawn_player_entity", &["1"]);
    standalone
        .assert_sql("UPDATE game_spell SET cast_time_ms = 60000, gcd_ms = 0 WHERE spell_id = 8129");
    // Vanished (14093) as the spell import shapes it: one self sanctuary effect.
    standalone.insert_row(
        "game_spell",
        &[
            ("spell_id", &SANCTUARY),
            ("name", &"Vanished"),
            ("gcd_ms", &0),
        ],
    );
    standalone.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SANCTUARY, 0)),
            ("spell_id", &SANCTUARY),
            ("kind", &E_SANCTUARY),
            ("target", &T_SELF),
        ],
    );

    cast_at(&standalone, TEST_WOLF_GUID, PLAYER_GUID, [0.0, 0.0, 0.0]);
    only_cast_for(&pending_casts(&standalone), TEST_WOLF_GUID);

    standalone.assert_call(
        "debug_cast_spell_at",
        &[
            &PLAYER_GUID.to_string(),
            &SANCTUARY.to_string(),
            &PLAYER_GUID.to_string(),
            "0",
            "0",
            "0",
        ],
    );
    assert!(
        casts_for(&pending_casts(&standalone), TEST_WOLF_GUID).is_empty(),
        "vmangos EffectSanctuary interrupts the wolf's Mana Burn at the Character"
    );
}

fn pending_casts(standalone: &Standalone) -> Vec<SqlRow> {
    standalone.query_rows("SELECT * FROM game_pending_cast")
}

fn cast_at(standalone: &Standalone, caster: u64, target: u64, dest: [f32; 3]) {
    let args = [
        caster.to_string(),
        MANA_BURN.to_string(),
        target.to_string(),
        dest[0].to_string(),
        dest[1].to_string(),
        dest[2].to_string(),
    ];
    standalone.assert_call(
        "debug_cast_spell_at",
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
    );
}

fn casts_for(rows: &[SqlRow], caster: u64) -> Vec<&SqlRow> {
    let caster = caster.to_string();
    rows.iter()
        .filter(|row| row["caster_guid"] == caster)
        .collect()
}

fn only_cast_for(rows: &[SqlRow], caster: u64) -> &SqlRow {
    let matches = casts_for(rows, caster);
    assert_eq!(matches.len(), 1, "expected one pending cast for {caster}");
    matches[0]
}

fn assert_pending_payload(row: &SqlRow, caster: u64, target: u64, dest: [&str; 3]) {
    assert_eq!(row["caster_guid"], caster.to_string());
    assert_eq!(row["spell_id"], MANA_BURN.to_string());
    assert_eq!(row["level"], "1");
    assert_eq!(row["target_guid"], target.to_string());
    assert_eq!(row["pushback_count"], "0");
    assert_eq!(row["has_dest"], "true");
    assert_eq!(row["dest_x"], dest[0]);
    assert_eq!(row["dest_y"], dest[1]);
    assert_eq!(row["dest_z"], dest[2]);
}

fn assert_one_shot(row: &SqlRow) {
    let scheduled_at = &row["scheduled_at"];
    assert!(
        scheduled_at.starts_with("(Time = (__timestamp_micros_since_unix_epoch__ = "),
        "pending cast was not a one-shot schedule: {scheduled_at}"
    );
    assert!(
        scheduled_at.ends_with("+00:00))"),
        "pending cast deadline was not a UTC timestamp: {scheduled_at}"
    );
}
