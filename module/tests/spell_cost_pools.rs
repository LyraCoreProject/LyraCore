mod support;

use lyracore_package_delta::fixture_ids::{EATING_SPELL, FIXTURE_JERKY, TEST_WOLF_ENTRY};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::guid;
use lyracore_shared::packing::power_type::{HEALTH, MANA, RAGE};
use lyracore_shared::spell::taxonomy::{A_MOD_HEALTH_REGEN_PCT, T_SELF};
use support::{actor, number, refused, Row, Standalone};

const WOLF: u64 = guid::creature(TEST_WOLF_ENTRY, 1);
const ACTOR: &str = r#"{"guid":1,"ownership":null}"#;
const FIREBALL: &str = "133";
const COST: u32 = 10;
const MAGE_CLASS: u32 = 8;
const WARRIOR_CLASS: u32 = 1;
const CREATURE_SPELL: u32 = 5_142_201;
const BATTLE_STANCE: u32 = 2457;

fn fixture(name: &str, spell_power_type: u8) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    stop_regeneration(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_character SET class = {MAGE_CLASS} WHERE guid = 1"
    ));
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_learn_spell", &["1", FIREBALL]);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_time_ms = 0, gcd_ms = 0, cooldown_ms = 0, \
         power_type = {spell_power_type}, cost = {COST} WHERE spell_id = {FIREBALL}"
    ));
    shard
}

// Character regeneration runs on the melee tick, creature regeneration on the movement tick.
fn stop_regeneration(shard: &Standalone) {
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
}

fn entity(shard: &Standalone) -> Row {
    shard
        .query_rows("SELECT * FROM game_world_entity WHERE guid = 1")
        .remove(0)
}

fn cast_fireball(shard: &Standalone) {
    shard.assert_call("gw_cast_spell", &[ACTOR, FIREBALL, &WOLF.to_string()]);
}

fn become_warrior(shard: &Standalone) {
    let bytes: u32 = number(&entity(shard), "unit_bytes_0");
    let bytes = (bytes & 0x00FF_00FF) | (WARRIOR_CLASS << 8) | (u32::from(RAGE) << 24);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_0 = {bytes}, power = 1000, max_power = 1000 \
         WHERE guid = 1"
    ));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_mana_cost_is_refused_for_a_caster_without_a_mana_pool() {
    let shard = fixture("cost-pool-missing", MANA);
    become_warrior(&shard);
    refused(
        &shard,
        "gw_cast_spell",
        &[ACTOR, FIREBALL, &WOLF.to_string()],
        "not enough power: have 0, need 10",
    );
    assert_eq!(
        number::<u32>(&entity(&shard), "power"),
        1000,
        "rage is untouched"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_use_all_mana_spell_with_no_base_cost_drains_current_mana() {
    let shard = fixture("cost-pool-drain", MANA);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes_ex = 2, cost = 0 WHERE spell_id = {FIREBALL}"
    ));
    shard.assert_call("debug_set_power", &["1", "50"]);
    cast_fireball(&shard);
    let after = entity(&shard);
    assert_eq!(number::<u32>(&after, "power"), 0);
    assert!(number::<u64>(&after, "mana_regen_paused_until_ms") > 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_mana_payment_can_leave_the_existing_regeneration_timer_unchanged() {
    let shard = fixture("cost-pool-regen", MANA);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes_ex_2 = {} WHERE spell_id = {FIREBALL}",
        0x0200_0000
    ));
    shard.assert_sql(
        "UPDATE game_world_entity SET power = 50, mana_regen_paused_until_ms = 123 WHERE guid = 1",
    );
    cast_fireball(&shard);
    let after = entity(&shard);
    assert_eq!(number::<u32>(&after, "power"), 50 - COST);
    assert_eq!(number::<u64>(&after, "mana_regen_paused_until_ms"), 123);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_percentage_cost_checks_and_spends_base_mana_before_intellect() {
    let shard = fixture("cost-pool-percentage", MANA);
    let level = number::<u32>(&entity(&shard), "level");
    shard.insert_row(
        "game_class_level_stats",
        &[
            ("class_level", &((MAGE_CLASS << 8) | level)),
            ("class", &MAGE_CLASS),
            ("level", &level),
            ("base_health", &500u32),
            ("base_mana", &109u32),
        ],
    );
    shard.assert_sql("UPDATE game_world_entity SET power = 12, max_power = 300 WHERE guid = 1");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cost = 0, cost_percentage = 12 WHERE spell_id = {FIREBALL}"
    ));
    refused(
        &shard,
        "gw_cast_spell",
        &[ACTOR, FIREBALL, &WOLF.to_string()],
        "not enough power: have 12, need 13",
    );
    shard.assert_call("debug_set_power", &["1", "13"]);
    cast_fireball(&shard);
    assert_eq!(number::<u32>(&entity(&shard), "power"), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_level_scaled_cost_is_checked_and_paid_at_the_casters_level() {
    let shard = fixture("cost-pool-level", MANA);
    // A player must meet the spell level before the cast checks power.
    shard.assert_call("debug_set_level", &["1", "2"]);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = {}, spell_level = 1 WHERE spell_id = {FIREBALL}",
        0x0008_0000
    ));
    // vmangos truncates 10 / (1.117 / 2 - 0.1327) to 23.
    shard.assert_call("debug_set_power", &["1", "22"]);
    refused(
        &shard,
        "gw_cast_spell",
        &[ACTOR, FIREBALL, &WOLF.to_string()],
        "not enough power: have 22, need 23",
    );
    assert_eq!(number::<u32>(&entity(&shard), "power"), 22);
    shard.assert_call("debug_set_power", &["1", "23"]);
    cast_fireball(&shard);
    assert_eq!(number::<u32>(&entity(&shard), "power"), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_health_cost_is_paid_from_health() {
    let shard = fixture("cost-pool-health", HEALTH);
    shard.assert_call("debug_set_health", &["1", "50"]);
    shard.assert_call("debug_set_power", &["1", "50"]);
    let mana = number::<u32>(&entity(&shard), "power");
    assert_eq!(mana, 50, "the mage holds mana that could pay the cost");
    cast_fireball(&shard);
    let after = entity(&shard);
    assert_eq!(number::<u32>(&after, "health"), 50 - COST);
    assert_eq!(number::<u32>(&after, "power"), mana, "mana is untouched");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_health_cost_is_refused_at_or_below_the_health_it_takes() {
    let shard = fixture("cost-pool-health-short", HEALTH);
    shard.assert_call("debug_set_power", &["1", "50"]);
    assert!(
        number::<u32>(&entity(&shard), "power") >= COST,
        "mana could pay the cost"
    );
    shard.assert_call("debug_set_health", &["1", &COST.to_string()]);
    refused(
        &shard,
        "gw_cast_spell",
        &[ACTOR, FIREBALL, &WOLF.to_string()],
        "not enough power",
    );
    assert_eq!(number::<u32>(&entity(&shard), "health"), COST);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_item_spell_casts_without_its_cost_for_a_caster_without_that_pool() {
    let mut shard = Standalone::start("cost-pool-item");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    stop_regeneration(&shard);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    become_warrior(&shard);
    shard.assert_call("debug_set_power", &["1", "50"]);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET power_type = {MANA}, cost = {COST} WHERE spell_id = {EATING_SPELL}"
    ));
    shard.assert_call("debug_grant_item", &["1", &FIXTURE_JERKY.to_string(), "2"]);
    let slot = shard
        .query_rows(&format!(
            "SELECT slot FROM game_item_instance WHERE owner_guid = 1 AND entry = {FIXTURE_JERKY}"
        ))
        .remove(0)["slot"]
        .clone();
    shard.assert_call("gw_use_item", &[&actor("1"), &slot]);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT stack_count FROM game_item_instance WHERE owner_guid = 1 AND entry = {FIXTURE_JERKY}"
        ))[0]["stack_count"],
        "1"
    );
    assert_eq!(
        number::<u32>(&entity(&shard), "power"),
        50,
        "rage is untouched"
    );
}

fn creature_fixture(name: &str, spell_power_type: u8, mana: u32) -> (Standalone, u64) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    // Spawn determines the pool type. Setting current power alone would give the wolf rage.
    if mana > 0 {
        shard.assert_sql(&format!(
            "UPDATE game_creature_template SET mana = {mana}, max_level_mana = {mana}, \
             unit_class = {MAGE_CLASS} WHERE entry = {TEST_WOLF_ENTRY}"
        ));
    }
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    stop_regeneration(&shard);
    let creature = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .filter_map(|row| row["guid"].parse::<u64>().ok())
        .max()
        .expect("the spawned creature must exist");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 50, max_health = 100 WHERE guid = {creature}"
    ));
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &CREATURE_SPELL),
            ("name", &"Creature cost fixture"),
            ("power_type", &spell_power_type),
            ("cost", &COST),
            ("duration_ms", &10_000),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(CREATURE_SPELL, 0)),
            ("spell_id", &CREATURE_SPELL),
            ("effect_index", &0),
            ("kind", &A_MOD_HEALTH_REGEN_PCT),
            ("target", &T_SELF),
        ],
    );
    (shard, creature)
}

fn creature_cast_args(creature: u64) -> [String; 3] {
    let creature = creature.to_string();
    [creature.clone(), CREATURE_SPELL.to_string(), creature]
}

fn cast_creature_spell(shard: &Standalone, creature: u64) {
    let args = creature_cast_args(creature);
    shard.assert_call("debug_force_cast_at", &args.each_ref().map(String::as_str));
}

fn refuse_creature_spell(shard: &Standalone, creature: u64, tag: &str) {
    let args = creature_cast_args(creature);
    refused(
        shard,
        "debug_force_cast_at",
        &args.each_ref().map(String::as_str),
        tag,
    );
}

fn creature_row(shard: &Standalone, creature: u64) -> Row {
    shard
        .query_rows(&format!(
            "SELECT * FROM game_world_entity WHERE guid = {creature}"
        ))
        .remove(0)
}

fn holds_spell_aura(shard: &Standalone, creature: u64) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT spell_id FROM game_aura WHERE target_guid = {creature} \
             AND spell_id = {CREATURE_SPELL}"
        ))
        .is_empty()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_that_holds_mana_pays_a_mana_cost() {
    let (shard, creature) = creature_fixture("cost-pool-creature-mana", MANA, 50);
    let before = creature_row(&shard, creature);
    assert_eq!(
        number::<u32>(&before, "unit_bytes_0") >> 24,
        u32::from(MANA)
    );
    assert_eq!(number::<u32>(&before, "power"), 50);
    cast_creature_spell(&shard, creature);
    assert_eq!(
        number::<u32>(&creature_row(&shard, creature), "power"),
        50 - COST
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_that_holds_too_little_mana_is_refused_a_mana_cost() {
    let (shard, creature) = creature_fixture("cost-pool-creature-mana-short", MANA, 50);
    shard.assert_call("debug_set_power", &[&creature.to_string(), "5"]);
    refuse_creature_spell(&shard, creature, "not enough power: have 5, need 10");
    assert_eq!(number::<u32>(&creature_row(&shard, creature), "power"), 5);
    assert!(!holds_spell_aura(&shard, creature));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_without_mana_casts_a_mana_spell_free() {
    let (shard, creature) = creature_fixture("cost-pool-creature-no-mana", MANA, 0);
    let before = creature_row(&shard, creature);
    assert_eq!(
        number::<u32>(&before, "unit_bytes_0") >> 24,
        u32::from(RAGE)
    );
    assert_eq!(number::<u32>(&before, "max_power"), 0);
    assert_eq!(number::<u8>(&before, "reserve_power_type"), u8::MAX);
    assert_eq!(number::<u32>(&before, "reserve_max_power"), 0);
    cast_creature_spell(&shard, creature);
    assert!(holds_spell_aura(&shard, creature));
    assert_eq!(number::<u32>(&creature_row(&shard, creature), "power"), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_pays_a_health_cost_from_health() {
    let (shard, creature) = creature_fixture("cost-pool-creature-health", HEALTH, 0);
    cast_creature_spell(&shard, creature);
    assert_eq!(
        number::<u32>(&creature_row(&shard, creature), "health"),
        50 - COST
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_is_refused_a_health_cost_at_or_below_the_health_it_takes() {
    let (shard, creature) = creature_fixture("cost-pool-creature-health-short", HEALTH, 0);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = {COST} WHERE guid = {creature}"
    ));
    refuse_creature_spell(&shard, creature, "not enough power");
    assert_eq!(
        number::<u32>(&creature_row(&shard, creature), "health"),
        COST
    );
    assert!(!holds_spell_aura(&shard, creature));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_in_a_stance_casts_a_rage_spell_at_0_rage_and_keeps_0_rage() {
    let (shard, creature) = creature_fixture("cost-pool-creature-stance", RAGE, 0);
    shard.assert_call("debug_seed_warrior_forms", &[]);
    let guid = creature.to_string();
    shard.assert_call(
        "debug_force_cast_at",
        &[&guid, &BATTLE_STANCE.to_string(), &guid],
    );
    let in_stance = creature_row(&shard, creature);
    assert_eq!(
        number::<u32>(&in_stance, "unit_bytes_0") >> 24,
        u32::from(RAGE)
    );
    // SpellAuras.cpp:2522 only switches pools when the power type changes.
    assert_eq!(number::<u32>(&in_stance, "max_power"), 0);
    assert_eq!(number::<u32>(&in_stance, "power"), 0);
    cast_creature_spell(&shard, creature);
    assert!(holds_spell_aura(&shard, creature));
    assert_eq!(number::<u32>(&creature_row(&shard, creature), "power"), 0);
}
