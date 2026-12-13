mod support;

use lyracore_shared::constants::tracer_spell::{AURA_SLOTS, BUFF_SLOT_COUNT};
use support::{wolves_beside, Standalone};

const TEST_POLY: &str = "50023";

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_control_hit_advances_diminishing_returns_even_without_a_free_slot() {
    let mut shard = Standalone::start("diminishing-returns-refusal");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    let casters = wolves_beside(&shard, "1", &[3.0, 5.0]);
    let debuff_slots = (AURA_SLOTS - BUFF_SLOT_COUNT).to_string();
    shard.assert_call(
        "debug_fill_aura_slots",
        &["1", &casters[0], "true", &debuff_slots],
    );

    shard.assert_call("debug_force_cast_at", &[&casters[0], TEST_POLY, "1"]);
    assert!(polymorphs(&shard).is_empty());
    assert_eq!(dr_levels(&shard), ["1"]);
    assert!(shard
        .query_rows("SELECT aura_id FROM game_dr_aura")
        .is_empty());

    shard.assert_sql("DELETE FROM game_aura WHERE target_guid = 1");
    shard.assert_call("debug_force_cast_at", &[&casters[1], TEST_POLY, "1"]);
    assert_eq!(polymorphs(&shard).len(), 1);
    assert_eq!(dr_levels(&shard), ["2"]);
    let links = shard.query_rows("SELECT aura_id FROM game_dr_aura");
    assert_eq!(links.len(), 1);
    assert_eq!(links[0]["aura_id"], polymorphs(&shard)[0]["id"]);

    shard.assert_call("debug_shed_spell_auras", &["1", TEST_POLY]);
    assert!(shard
        .query_rows("SELECT aura_id FROM game_dr_aura")
        .is_empty());
    assert_eq!(dr_levels(&shard), ["2"]);
}

fn polymorphs(shard: &Standalone) -> Vec<support::Row> {
    shard.query_rows(&format!(
        "SELECT id FROM game_aura WHERE target_guid = 1 AND spell_id = {TEST_POLY}"
    ))
}

fn dr_levels(shard: &Standalone) -> Vec<String> {
    shard
        .query_rows("SELECT level FROM game_dr_state WHERE target_guid = 1")
        .into_iter()
        .map(|row| row["level"].clone())
        .collect()
}
