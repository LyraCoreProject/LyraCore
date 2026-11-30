mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::guid;
use lyracore_shared::spell::taxonomy::{
    A_MOD_RESISTANCE, A_MOD_SPEED, A_PERIODIC_DAMAGE, CAST_FLAG_ALWAYS_HIT, CAST_FLAG_CANNOT_CRIT,
    CAST_FLAG_IGNORE_RESISTANCES, E_DAMAGE, E_SUMMON_PET, P_ENTRY, P_SCHOOL_MASK, P_SPEED_KIND,
    SPEED_MOVE, T_GROUND_AREA_AT_CASTER, T_SELF, T_TARGET_ENEMY,
};
use lyracore_shared::spell_custom::SINGLE_TARGET_AURA;
use support::{number, Field, Standalone};

const CHARACTER: u64 = 1;
// A Character's pet keeps its owner's low guid under the unit high part.
const PET: u64 = guid::compose(guid::UNIT, CHARACTER);
const SUMMON_PET: u32 = 5_143_501;
const SINGLE_TARGET_SLOW: u32 = 5_143_502;
const PLAIN_CURSE: u32 = 5_143_503;
const PLAIN_AREA: u32 = 5_143_504;
const TRAVELLING_BOLT: u32 = 5_143_505;
const BOLT_SPEED_YPS: f32 = 28.0;
const OTHER_MAP: &str = "1";
const CHARACTER_FACTION: u32 = 9_501;
const WOLF_FACTION: u32 = 9_502;
const WOLF_HEALTH: u32 = 100_000;
const FIRE: u8 = 0x04;
const DURATION_MS: u32 = 30_000;
const AREA_RADIUS_YD: f32 = 10.0;
const PERIOD_MS: u32 = 1_000;
const TICK_DAMAGE: i32 = 10;
// 61 ticks of 50 ms pass three area periods.
const THREE_PERIOD_TICKS: &str = "61";
// 20 ticks of 50 ms pass a bolt's flight of at most 535 ms within 15 yards.
const FLIGHT_TICKS: &str = "20";
// CMSG_PET_ACTION data 0x07000003: a command action carrying COMMAND_DISMISS.
const DISMISS: &str = "117440515";

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_that_leaves_frees_the_unit_its_single_target_aura_holds() {
    let (shard, wolf) = stage("leave-world-pet-single-target");
    summon_pet(&shard);
    cast(&shard, PET, SINGLE_TARGET_SLOW, wolf);
    cast(&shard, PET, PLAIN_CURSE, wolf);
    assert_eq!(
        held_spells(&shard, wolf, PET),
        [SINGLE_TARGET_SLOW, PLAIN_CURSE]
    );

    shard.assert_call("debug_pet_command", &[&CHARACTER.to_string(), DISMISS, "0"]);

    assert_eq!(
        held_spells(&shard, wolf, PET),
        [PLAIN_CURSE],
        "vmangos Unit::RemoveNotOwnSingleTargetAuras ends only the single-target Aura"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_that_logs_out_frees_the_unit_its_single_target_aura_holds() {
    let (shard, wolf) = stage("leave-world-character-single-target");
    cast(&shard, CHARACTER, SINGLE_TARGET_SLOW, wolf);
    cast(&shard, CHARACTER, PLAIN_CURSE, wolf);
    assert_eq!(
        held_spells(&shard, wolf, CHARACTER),
        [SINGLE_TARGET_SLOW, PLAIN_CURSE]
    );

    shard.assert_call("debug_logout_character", &[&CHARACTER.to_string()]);

    assert_eq!(held_spells(&shard, wolf, CHARACTER), [PLAIN_CURSE]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_that_logs_out_loses_the_single_target_aura_another_unit_cast_on_it() {
    let (shard, wolf) = stage("leave-world-held-single-target-logout");
    cast(&shard, wolf, SINGLE_TARGET_SLOW, CHARACTER);
    cast(&shard, wolf, PLAIN_CURSE, CHARACTER);
    assert_eq!(
        held_spells(&shard, CHARACTER, wolf),
        [SINGLE_TARGET_SLOW, PLAIN_CURSE]
    );

    shard.assert_call("debug_logout_character", &[&CHARACTER.to_string()]);

    assert_eq!(held_spells(&shard, CHARACTER, wolf), [PLAIN_CURSE]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_that_changes_map_loses_the_single_target_aura_another_unit_cast_on_it() {
    let (shard, wolf) = stage("leave-world-held-single-target-map-change");
    cast(&shard, wolf, SINGLE_TARGET_SLOW, CHARACTER);
    cast(&shard, wolf, PLAIN_CURSE, CHARACTER);
    assert_eq!(
        held_spells(&shard, CHARACTER, wolf),
        [SINGLE_TARGET_SLOW, PLAIN_CURSE]
    );

    let row = shard
        .query_rows(&format!(
            "SELECT x, y, z FROM game_world_entity WHERE guid = {CHARACTER}"
        ))
        .remove(0);
    shard.assert_call(
        "debug_teleport",
        &[
            &CHARACTER.to_string(),
            OTHER_MAP,
            &row["x"],
            &row["y"],
            &row["z"],
            "0",
        ],
    );

    assert_eq!(
        held_spells(&shard, CHARACTER, wolf),
        [PLAIN_CURSE],
        "vmangos ExecuteTeleportFar removes the Character from its map through Unit::RemoveFromWorld"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_dismissed_pets_travelling_spell_does_not_land() {
    let (shard, wolf) = stage("leave-world-pet-travelling-spell");
    summon_pet(&shard);
    cast(&shard, PET, TRAVELLING_BOLT, wolf);
    assert_eq!(
        pending_impacts(&shard, PET),
        1,
        "the bolt must be in flight"
    );

    shard.assert_call("debug_pet_command", &[&CHARACTER.to_string(), DISMISS, "0"]);
    shard.assert_call("debug_advance_roll_batch", &[FLIGHT_TICKS]);

    assert_eq!(pending_impacts(&shard, PET), 0);
    assert_eq!(
        health(&shard, wolf),
        WOLF_HEALTH,
        "vmangos kills the caster's spell events with the caster, so nothing lands"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_that_leaves_ends_its_ground_area() {
    let (shard, wolf) = stage("leave-world-pet-ground-area");
    summon_pet(&shard);
    cast(&shard, PET, PLAIN_AREA, wolf);
    assert_eq!(ground_areas(&shard, PET), 1, "the pet must place its area");

    shard.assert_call("debug_pet_command", &[&CHARACTER.to_string(), DISMISS, "0"]);

    assert_eq!(ground_areas(&shard, PET), 0, "vmangos RemoveAllDynObjects");
    assert!(shard
        .query_rows(&format!(
            "SELECT guid FROM game_dynamic_object WHERE caster_guid = {PET}"
        ))
        .is_empty());
    shard.assert_call("debug_advance_roll_batch", &[THREE_PERIOD_TICKS]);
    assert_eq!(
        health(&shard, wolf),
        WOLF_HEALTH,
        "a gone pet's area deals no tick"
    );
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
        .map(|row| number::<u64>(row, "guid"))
        .max()
        .expect("the spawned wolf must exist");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, level = 60, target_guid = 0, \
         health = {WOLF_HEALTH}, max_health = {WOLF_HEALTH} WHERE guid = {wolf}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = false, level = 60 WHERE guid = {CHARACTER}"
    ));
    hostile_factions(&shard);
    set_faction(&shard, CHARACTER, CHARACTER_FACTION);
    set_faction(&shard, wolf, WOLF_FACTION);
    insert_spell(
        &shard,
        SINGLE_TARGET_SLOW,
        &[("custom_flags", &SINGLE_TARGET_AURA)],
        &[
            ("kind", &A_MOD_SPEED),
            ("target", &T_TARGET_ENEMY),
            ("base_points", &-50),
            ("p_0", &i32::from(SPEED_MOVE)),
            ("p_0_kind", &P_SPEED_KIND),
        ],
    );
    insert_spell(
        &shard,
        PLAIN_CURSE,
        &[],
        &[
            ("kind", &A_MOD_RESISTANCE),
            ("target", &T_TARGET_ENEMY),
            ("base_points", &-10),
            ("p_0", &i32::from(FIRE)),
            ("p_0_kind", &P_SCHOOL_MASK),
        ],
    );
    insert_spell(
        &shard,
        PLAIN_AREA,
        &[],
        &[
            ("kind", &A_PERIODIC_DAMAGE),
            ("target", &T_GROUND_AREA_AT_CASTER),
            ("base_points", &TICK_DAMAGE),
            ("period_ms", &PERIOD_MS),
            ("radius_yd", &AREA_RADIUS_YD),
        ],
    );
    insert_spell(
        &shard,
        TRAVELLING_BOLT,
        &[("speed_yps", &BOLT_SPEED_YPS)],
        &[
            ("kind", &E_DAMAGE),
            ("target", &T_TARGET_ENEMY),
            ("base_points", &59),
        ],
    );
    (shard, wolf)
}

// The bare Standalone has no faction rows; these make the Character's side and the wolf enemies.
fn hostile_factions(shard: &Standalone) {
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
}

fn set_faction(shard: &Standalone, guid: u64, faction: u32) {
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {faction} WHERE guid = {guid}"
    ));
}

fn summon_pet(shard: &Standalone) {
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
    cast(shard, CHARACTER, SUMMON_PET, CHARACTER);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, target_guid = 0, level = 60 \
         WHERE guid = {PET}"
    ));
    set_faction(shard, PET, CHARACTER_FACTION);
}

// A zero range skips the range check, and without a speed the spell lands in its cast.
fn insert_spell(shard: &Standalone, spell_id: u32, spell: &[Field], effect: &[Field]) {
    let name = format!("Leave world fixture {spell_id}");
    let cast_flags = CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CANNOT_CRIT | CAST_FLAG_IGNORE_RESISTANCES;
    let mut spell_row: Vec<Field> = vec![
        ("spell_id", &spell_id),
        ("name", &name),
        ("school_mask", &FIRE),
        ("range_yd", &0),
        ("duration_ms", &DURATION_MS),
        ("is_negative", &true),
        ("gcd_ms", &0),
        ("cast_flags", &cast_flags),
    ];
    spell_row.extend_from_slice(spell);
    shard.insert_row("game_spell", &spell_row);
    let effect_id = packed_spell_effect_id(spell_id, 0);
    let mut effect_row: Vec<Field> = vec![
        ("id", &effect_id),
        ("spell_id", &spell_id),
        ("effect_index", &0u8),
    ];
    effect_row.extend_from_slice(effect);
    shard.insert_row("game_spell_effect", &effect_row);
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

fn held_spells(shard: &Standalone, unit: u64, caster: u64) -> Vec<u32> {
    let mut spells: Vec<u32> = shard
        .query_rows(&format!(
            "SELECT spell_id FROM game_aura WHERE target_guid = {unit} AND caster_guid = {caster}"
        ))
        .iter()
        .map(|row| number(row, "spell_id"))
        .collect();
    spells.sort_unstable();
    spells.dedup();
    spells
}

fn pending_impacts(shard: &Standalone, caster: u64) -> usize {
    shard
        .query_rows(&format!(
            "SELECT scheduled_id FROM game_pending_spell_impact WHERE caster_guid = {caster}"
        ))
        .len()
}

fn ground_areas(shard: &Standalone, caster: u64) -> usize {
    shard
        .query_rows(&format!(
            "SELECT id FROM game_ground_area WHERE caster_guid = {caster}"
        ))
        .len()
}

fn health(shard: &Standalone, guid: u64) -> u32 {
    number(
        &shard.query_rows(&format!(
            "SELECT health FROM game_world_entity WHERE guid = {guid}"
        ))[0],
        "health",
    )
}
