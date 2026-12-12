mod support;

use lyracore_package_delta::{fixture_ids::TEST_WOLF_ENTRY, packed_spell_effect_id};
use lyracore_shared::packing::power_type::ENERGY;
use lyracore_shared::spell::taxonomy::{
    A_PERIODIC_HEAL, CAST_FLAG_ALWAYS_HIT, CAST_FLAG_CANNOT_CRIT, CAST_FLAG_COMBO_FINISHER,
    E_FINISHER_DAMAGE, E_HEAL, SPELL_FAMILY_DRUID, T_TARGET_ALLY, T_TARGET_ENEMY,
};
use support::{number, refused, Standalone};

fn stage(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard
}

fn field(shard: &Standalone, guid: u64, column: &str) -> u32 {
    number(
        &shard.query_rows(&format!(
            "SELECT {column} FROM game_world_entity WHERE guid = {guid}"
        ))[0],
        column,
    )
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn ferocious_bite_converts_only_the_energy_left_after_a_landed_cast() {
    let shard = stage("druid-bite");
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .map(|row| number::<u64>(row, "guid"))
        .max()
        .unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, armor = 0, health = 2000, max_health = 2000 WHERE guid = {wolf}"
    ));
    let bytes = (field(&shard, 1, "unit_bytes_0") & 0x00ff_ffff) | (u32::from(ENERGY) << 24);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_0 = {bytes}, power = 100, max_power = 100 WHERE guid = 1"
    ));
    shard.insert_row(
        "game_combo_point",
        &[
            ("id", &0),
            ("owner_guid", &1),
            ("target_guid", &wolf),
            ("points", &3),
        ],
    );
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &31018),
            ("name", &"Ferocious Bite"),
            ("power_type", &ENERGY),
            ("cost", &35),
            ("school_mask", &1),
            (
                "cast_flags",
                &(CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CANNOT_CRIT | CAST_FLAG_COMBO_FINISHER),
            ),
            ("is_negative", &true),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(31018, 0)),
            ("spell_id", &31018),
            ("kind", &E_FINISHER_DAMAGE),
            ("base_points", &10),
            ("points_per_combo", &5.0),
            ("target", &T_TARGET_ENEMY),
        ],
    );
    let target = wolf.to_string();
    let args = ["1", "31018", &target];
    for mask in [1, 0] {
        shard.assert_sql(&format!(
            "UPDATE game_creature_template SET school_immune_mask = {mask} WHERE entry = {TEST_WOLF_ENTRY}"
        ));
        shard.assert_call("debug_set_power", &["1", "100"]);
        shard.assert_call("debug_cast_at", &args);
        if mask == 1 {
            assert_eq!(field(&shard, 1, "power"), 65);
            assert_eq!(field(&shard, wolf, "health"), 2000);
        } else {
            assert_eq!(field(&shard, 1, "power"), 0);
            // Three combo points and truncation of 65 * 2.7.
            assert_eq!(field(&shard, wolf, "health"), 2000 - 10 - 15 - 175);
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn swiftmend_requires_a_druid_heal_and_consumes_the_shortest_first() {
    let shard = stage("druid-swiftmend");
    shard.assert_sql(
        "UPDATE game_world_entity SET simulation_indexed = false, health = 100, max_health = 2000 WHERE guid = 1",
    );
    for (id, family, flags, duration, amount) in [
        (18562, SPELL_FAMILY_DRUID, 0, 0, 1),
        (5090911, 6, 0x10, 3000, 99),
        (774, SPELL_FAMILY_DRUID, 0x10, 12000, 10),
        (8936, SPELL_FAMILY_DRUID, 0x40, 6000, 20),
    ] {
        let kind = if id == 18562 { E_HEAL } else { A_PERIODIC_HEAL };
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &format!("Heal {id}")),
                ("family_name", &family),
                ("family_flags", &flags),
                ("duration_ms", &duration),
                ("cast_flags", &CAST_FLAG_CANNOT_CRIT),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(id, 0)),
                ("spell_id", &id),
                ("kind", &kind),
                ("base_points", &amount),
                ("period_ms", &if duration > 0 { 3000 } else { 0 }),
                ("target", &T_TARGET_ALLY),
            ],
        );
    }
    let cast = |id| shard.assert_call("debug_cast_at", &["1", id, "1"]);
    let refuse = || {
        refused(
            &shard,
            "debug_cast_at",
            &["1", "18562", "1"],
            "requires Regrowth",
        )
    };
    cast("5090911");
    refuse();
    cast("774");
    cast("8936");
    shard.assert_sql("UPDATE game_aura SET caster_guid = 2 WHERE spell_id = 8936");
    cast("18562");
    assert_eq!(field(&shard, 1, "health"), 100 + 1 + 6 * 20);
    cast("18562");
    assert_eq!(field(&shard, 1, "health"), 100 + 1 + 6 * 20 + 1 + 4 * 10);
    refuse();
}
