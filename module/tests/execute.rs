mod support;

use lyracore_package_delta::{fixture_ids::TEST_WOLF_ENTRY, packed_spell_effect_id};
use lyracore_shared::packing::power_type::RAGE;
use lyracore_shared::spell::taxonomy::{
    CAST_FLAG_ALWAYS_HIT, CAST_FLAG_CANNOT_CRIT, E_DAMAGE, E_SCRIPTED, T_TARGET_ENEMY,
};
use support::{refused, Standalone};

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn execute_charges_before_scaling_and_only_empties_rage_on_a_landed_child() {
    let mut shard = Standalone::start("warrior-execute");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .map(|row| row["guid"].parse::<u64>().unwrap())
        .max()
        .unwrap()
        .to_string();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, armor = 0, health = 2000, max_health = 10000 WHERE guid = {wolf}"
    ));
    for (id, kind, cost, base) in [(5308, E_SCRIPTED, 150, 125), (20647, E_DAMAGE, 1, 1)] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &"Execute"),
                ("power_type", &RAGE),
                ("cost", &cost),
                ("school_mask", &1),
                (
                    "cast_flags",
                    &(CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CANNOT_CRIT),
                ),
                ("is_negative", &true),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(id, 0)),
                ("spell_id", &id),
                ("kind", &kind),
                ("base_points", &base),
                ("target", &T_TARGET_ENEMY),
            ],
        );
    }
    let args = ["1", "5308", wolf.as_str()];
    let rage = || {
        shard.query_rows("SELECT power FROM game_world_entity WHERE guid = 1")[0]["power"]
            .parse::<u32>()
            .unwrap()
    };
    let health = || {
        shard.query_rows(&format!(
            "SELECT health FROM game_world_entity WHERE guid = {wolf}"
        ))[0]["health"]
            .parse::<u32>()
            .unwrap()
    };

    shard.assert_call("debug_set_power", &["1", "250"]);
    refused(&shard, "debug_cast_at", &args, "below 20% health");
    assert_eq!(rage(), 250);

    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 1999 WHERE guid = {wolf}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET school_immune_mask = 1 WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    shard.assert_call("debug_cast_at", &args);
    assert_eq!(rage(), 100);
    assert_eq!(health(), 1999);

    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET school_immune_mask = 0 WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    shard.assert_call("debug_set_power", &["1", "250"]);
    shard.assert_call("debug_cast_at", &args);
    assert_eq!(health(), 1999 - 125 - 30);
    assert_eq!(rage(), 0);
}
