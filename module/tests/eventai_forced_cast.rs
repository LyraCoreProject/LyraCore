mod support;

use lyracore_package_delta::fixture_ids::{TEST_WOLF_ELDER_ENTRY, TEST_WOLF_ENTRY};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::E_SUMMON_GUARDIANS;
use support::Standalone;

const GUARDIAN_SPELL: u32 = 5_153_301;
const SCHEDULER_WINDOW_MS: u32 = 50;

fn stage(name: &str, forced: bool) -> (Standalone, String) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    // The guardian's template, TEST_WOLF_ELDER_ENTRY, is a scenario fixture.
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_sql("UPDATE game_world_entity SET godmode = true WHERE guid = 1");
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &GUARDIAN_SPELL),
            ("name", &"Forced cast guardian fixture"),
            ("duration_ms", &600_000),
            ("max_duration_ms", &600_000),
            ("school_mask", &1),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(GUARDIAN_SPELL, 0)),
            ("spell_id", &GUARDIAN_SPELL),
            ("kind", &E_SUMMON_GUARDIANS),
            ("base_points", &0),
            ("die_sides", &1),
            ("p_0", &TEST_WOLF_ELDER_ENTRY),
            ("p_0_kind", &9),
        ],
    );
    // vmangos CastFlags 4, CF_FORCE_CAST, is the last field.
    let rules = format!(
        "900101,timer-combat:0:0,100,4294967295,repeat:1000:1000,all,ordinary,any-posture,\
         cast:{GUARDIAN_SPELL}:self:0:direct:actor:selected:0:0:0:0:0:{}",
        u8::from(forced)
    );
    shard.assert_call(
        "import_creature_ai_definitions",
        &[&lyracore_shared::eventai::encode_definition(
            &format!("entry:{TEST_WOLF_ENTRY}"),
            &rules,
        )],
    );
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "2"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .into_iter()
        .map(|row| row["guid"].parse::<u64>().unwrap())
        .max()
        .unwrap()
        .to_string();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = true, health = 1000, \
         max_health = 1000 WHERE guid = {wolf}"
    ));
    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &["1", &wolf, "10", "50000"],
    );
    advance_ms(&shard, 1_500);
    (shard, wolf)
}

fn advance_ms(shard: &Standalone, ms: u32) {
    assert_eq!(ms % SCHEDULER_WINDOW_MS, 0, "{ms} ms");
    shard.assert_call(
        "debug_advance_roll_batch",
        &[&(ms / SCHEDULER_WINDOW_MS).to_string()],
    );
}

fn guardians(shard: &Standalone, owner: &str) -> usize {
    shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE owner_guid = {owner} \
             AND entry = {TEST_WOLF_ELDER_ENTRY}"
        ))
        .len()
}

// vmangos Creature::TryToCast: without CF_FORCE_CAST, a creature does not summon a second
// guardian of an entry while one lives.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_eventai_cast_does_not_summon_a_guardian_its_caster_already_has() {
    let (shard, wolf) = stage("eventai-unforced-guardian-cast", false);
    let first = guardians(&shard, &wolf);
    assert!(first > 0, "the first cast summons its guardian");

    advance_ms(&shard, 3_000);

    assert_eq!(guardians(&shard, &wolf), first);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_forced_eventai_cast_summons_another_guardian_while_one_lives() {
    let (shard, wolf) = stage("eventai-forced-guardian-cast", true);
    let first = guardians(&shard, &wolf);
    assert!(first > 0, "the first cast summons its guardian");

    advance_ms(&shard, 3_000);

    assert!(guardians(&shard, &wolf) > first);
}
