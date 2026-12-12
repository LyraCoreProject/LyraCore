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
    for owner in ["1", "2"] {
        shard.assert_call("debug_spawn_player_entity", &[owner]);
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
    cast(&shard, 1, FIRE);
    cast(&shard, 1, EARTH);
    cast(&shard, 2, FIRE);
    let first = occupants(&shard, 1);
    let second = occupants(&shard, 2);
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
    assert_eq!(occupants(&shard, 2), second);

    shard.assert_sql("UPDATE game_world_entity SET dead = true, health = 0 WHERE guid = 2");
    assert!(poll_until(POLL_TIMEOUT, || occupants(&shard, 2).is_empty()));
    assert_removed(&shard, second[0].1);
}
