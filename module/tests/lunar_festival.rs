mod support;

use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{
    E_SUMMON_HOSTILE, E_SUMMON_OBJECT, P_ENTRY, P_GAMEOBJECT_ENTRY, T_SELF,
};
use support::{position, Standalone};

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn the_green_cluster_places_five_transient_visuals_relative_to_one_launcher() {
    let mut shard = Standalone::start("lunar-cluster");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.insert_row(
        "game_creature_template",
        &[
            ("entry", &15873),
            ("name", &"Festival cluster"),
            ("level", &5),
            ("max_level", &5),
            ("health", &100),
            ("max_level_health", &100),
            ("scale", &1),
            ("base_attack_time_ms", &2000),
            ("faction_template", &35),
        ],
    );
    for (entry, kind, focus) in [(180772, 8, 1352), (180851, 10, 0)] {
        shard.insert_row(
            "game_gameobject_template",
            &[
                ("entry", &entry),
                ("name", &"Festival fixture"),
                ("type_id", &kind),
                ("size", &1.0),
                ("data_0", &focus),
                ("data_1", &if focus == 1352 { 35 } else { 0 }),
            ],
        );
    }
    for id in [26327u32, 26360, 26308, 26307, 26306, 26305] {
        let (kind, entry, param, focus) = if id == 26327 {
            (E_SUMMON_HOSTILE, 15873, P_ENTRY, 1352)
        } else {
            (E_SUMMON_OBJECT, 180851, P_GAMEOBJECT_ENTRY, 0)
        };
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &"Lunar Festival"),
                ("duration_ms", &10000),
                ("max_duration_ms", &10000),
                ("range_yd", &10),
                ("school_mask", &1),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(id, 0)),
                ("spell_id", &id),
                ("kind", &kind),
                ("target", &T_SELF),
                ("p_0", &entry),
                ("p_0_kind", &param),
                ("p_1", &focus),
            ],
        );
    }
    shard.assert_call("debug_spawn_gameobject_at_feet", &["1", "180772", "3.0"]);
    shard.assert_call("debug_force_cast_at", &["1", "26327", "1"]);
    // The display fires on the summoned creature's first update.
    assert!(support::poll_until(support::POLL_TIMEOUT, || {
        shard
            .query_rows("SELECT guid FROM game_gameobject WHERE template_entry = 180851")
            .len()
            == 5
    }));
    let launcher =
        shard.query_rows("SELECT x, y, z FROM game_gameobject WHERE template_entry = 180772");
    let (x, y, z) = position(&launcher[0]);
    let visuals = shard.query_rows(
        "SELECT x, y, z, respawn_at_micros FROM game_gameobject WHERE template_entry = 180851",
    );
    assert_eq!(visuals.len(), 5);
    for (dx, dy, dz) in [
        (0., 0., 8.),
        (3.5, -1., 5.),
        (0., 2., 5.),
        (0., 0., 2.),
        (-3.5, -1., 5.),
    ] {
        assert!(
            visuals.iter().any(|row| {
                let (a, b, c) = position(row);
                (a - x - dx).abs() < 0.01
                    && (b - y - dy).abs() < 0.01
                    && (c - z - dz).abs() < 0.01
                    && support::number::<u64>(row, "respawn_at_micros") > 0
            }),
            "{visuals:?}"
        );
    }
}
