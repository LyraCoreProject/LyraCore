mod support;

use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{E_SUMMON_HOSTILE, P_ENTRY, T_SELF};
use support::{number, position, refused, Standalone};

#[test]
#[ignore = "requires the SpacetimeDB CLI and Wasm toolchain"]
fn tribal_fire_allows_one_plains_vision_to_start_walking_from_the_caster() {
    let mut shard = Standalone::start("inducing-vision");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.insert_row(
        "game_creature_template",
        &[
            ("entry", &2983),
            ("name", &"The Plains Vision"),
            ("level", &5),
            ("max_level", &5),
            ("health", &100),
            ("max_level_health", &100),
            ("scale", &1),
            ("base_attack_time_ms", &2000),
            ("faction_template", &35),
        ],
    );
    shard.insert_row(
        "game_gameobject_template",
        &[
            ("entry", &2914),
            ("name", &"Tribal Fire"),
            ("type_id", &8),
            ("size", &1.0),
            ("data_0", &9),
            ("data_1", &10),
        ],
    );
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &4981),
            ("name", &"Inducing Vision"),
            ("duration_ms", &u32::MAX),
            ("max_duration_ms", &u32::MAX),
            ("range_yd", &0),
            ("school_mask", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(4981, 0)),
            ("spell_id", &4981),
            ("kind", &E_SUMMON_HOSTILE),
            ("target", &T_SELF),
            ("p_0", &2983),
            ("p_0_kind", &P_ENTRY),
            ("p_1", &9),
        ],
    );
    let cast = &["1", "4981", "1"];
    refused(
        &shard,
        "debug_force_cast_at",
        cast,
        "required spell focus is out of range",
    );
    let visions = "SELECT guid, x, y, z, orientation FROM game_world_entity WHERE entry = 2983";
    assert!(shard.query_rows(visions).is_empty());

    shard.assert_call("debug_spawn_gameobject_at_feet", &["1", "2914", "8.0"]);
    shard.assert_call("debug_force_cast_at", cast);
    let spawned = shard.query_rows(visions);
    assert_eq!(spawned.len(), 1);
    let caster =
        shard.query_rows("SELECT x, y, z, orientation FROM game_world_entity WHERE guid = 1");
    assert_eq!(position(&spawned[0]), position(&caster[0]));
    assert_eq!(spawned[0]["orientation"], caster[0]["orientation"]);
    let guid = number::<u64>(&spawned[0], "guid");
    let origin = shard.query_rows(&format!(
        "SELECT creator_guid, created_by_spell FROM game_creature_ai_summon_origin WHERE creature_guid = {guid}"
    ));
    assert_eq!(origin[0]["creator_guid"], "0");
    assert_eq!(origin[0]["created_by_spell"], "4981");
    let walk = shard.query_rows(&format!(
        "SELECT point, life FROM game_plains_vision WHERE actor = {guid}"
    ));
    assert_eq!(walk.len(), 1);
    assert_eq!(number::<u8>(&walk[0], "point"), 0);
    let expiry = shard.query_rows(&format!(
        "SELECT life_seq FROM game_creature_ai_summon_expiry WHERE creature_guid = {guid}"
    ));
    assert_eq!(walk[0]["life"], expiry[0]["life_seq"]);
}
