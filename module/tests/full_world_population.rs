mod support;

use std::time::Duration;

use lyracore_package_delta::fixture_ids::{PROFESSION_TRAINER_ENTRY, TEST_WOLF_ENTRY};
use lyracore_shared::guid;
use lyracore_shared::instance::{BATTLEGROUND_MAPS, DUNGEON_MAPS};
use support::{actor, load_spawns, poll_until, world_spawn, Standalone};

fn source_guid(map_id: u32) -> u64 {
    guid::creature(TEST_WOLF_ENTRY, 1_000_000 + map_id)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_linked_spawn_waits_for_its_own_instances_master() {
    let mut shard = Standalone::start("linked-creature-spawn");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    let master = guid::creature(TEST_WOLF_ENTRY, 88100);
    let follower = guid::creature(TEST_WOLF_ENTRY, 88079);
    shard.insert_row(
        "game_creature_spawn_link",
        &[
            ("source_guid", &follower),
            ("master_guid", &master),
            ("requires_ready", &false),
        ],
    );
    let spawn = |guid| world_spawn(guid, TEST_WOLF_ENTRY, 533, [10.0, 20.0, 30.0], 0, 300);
    load_spawns(&shard, "clear", &[spawn(follower), spawn(master)]);
    let copy = |instance, source| {
        shard.query_rows(&format!(
            "SELECT guid FROM game_creature_spawn WHERE instance_id = {instance} AND source_guid = {source}"
        ))[0]["guid"].clone()
    };
    let present = |guid: &str| {
        !shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE guid = {guid}"
            ))
            .is_empty()
    };
    for instance in [101, 102] {
        shard.assert_call(
            "ensure_instance",
            &[&instance.to_string(), "533", "0", &actor("1")],
        );
        assert!(present(&copy(instance, master)));
        assert!(!present(&copy(instance, follower)));
    }
    shard.assert_call("debug_kill_creature", &["1", &copy(101, master)]);
    let waiting = copy(101, follower);
    assert!(poll_until(Duration::from_secs(10), || present(&waiting)));
    assert!(!present(&copy(102, follower)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn legacy_pools_choose_one_position_and_keep_instance_lives_independent() {
    let mut shard = Standalone::start("legacy-creature-pools");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    let mut spawns = Vec::new();
    for (pool, map, count, event) in [
        (1069, 0, 8, None),
        (46330, 230, 4, None),
        (1163, 0, 3, Some(27)),
    ] {
        let population = (2_u64 << 32) + pool;
        shard.insert_row(
            "game_creature_population",
            &[
                ("population_id", &population),
                ("max_count", &1),
                ("is_pool", &true),
            ],
        );
        for index in 0..count {
            let guid = (0xF130u64 << 48) | (51000u64 << 24) | (pool * 100 + index);
            shard.insert_row(
                "game_creature_population_member",
                &[
                    ("source_guid", &guid),
                    ("population_id", &population),
                    ("entry", &TEST_WOLF_ENTRY),
                ],
            );
            if let Some(event_entry) = event {
                shard.insert_row(
                    "game_event_link",
                    &[
                        ("link_id", &guid),
                        ("spawn_guid", &guid),
                        ("event_entry", &event_entry),
                    ],
                );
            }
            spawns.push(world_spawn(
                guid,
                TEST_WOLF_ENTRY,
                map,
                [10.0, 20.0, 30.0],
                0,
                1,
            ));
        }
    }
    load_spawns(&shard, "clear", &spawns);
    assert_eq!(
        shard
            .query_rows("SELECT guid FROM game_creature_spawn WHERE source_guid = 0")
            .len(),
        15
    );
    assert!(poll_until(Duration::from_secs(10), || shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .len()
        == 1));
    let mut copies = Vec::new();
    for instance in [901, 902] {
        shard.assert_call(
            "ensure_instance",
            &[&instance.to_string(), "230", "0", &actor("1")],
        );
        let rows = shard.query_rows(&format!(
            "SELECT guid FROM game_creature_spawn WHERE instance_id = {instance}"
        ));
        assert_eq!(rows.len(), 1);
        copies.push(rows[0]["guid"].clone());
    }
    assert_ne!(copies[0], copies[1]);
    shard.assert_call("debug_kill_creature", &["1", &copies[0]]);
    assert!(poll_until(Duration::from_secs(90), || {
        let survivor = shard.query_rows(&format!(
            "SELECT dead FROM game_world_entity WHERE guid = {}",
            copies[1]
        ));
        assert_eq!(survivor[0]["dead"], "false");
        // A pool may reroll another placement instead of reusing the dead copy.
        let living = shard.query_rows(
            "SELECT guid FROM game_world_entity WHERE instance_id = 901 AND dead = false",
        );
        living.len() == 1
            && (living[0]["guid"] != copies[0]
                || shard.query_rows(&format!(
                    "SELECT life_seq FROM game_creature_spawn WHERE guid = {}",
                    copies[0]
                ))[0]["life_seq"]
                    == "2")
    }));
    shard.assert_call("debug_reap_instance", &["901"]);
    assert!(shard
        .query_rows("SELECT guid FROM game_world_entity WHERE instance_id = 901")
        .is_empty());
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE guid = {}",
                copies[1]
            ))
            .len(),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_instance_selects_a_whole_creature_pack_with_its_own_limit() {
    let mut shard = Standalone::start("nested-creature-packs");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    let root = (2_u64 << 32) + 4294;
    shard.insert_row(
        "game_creature_population",
        &[
            ("population_id", &root),
            ("max_count", &1),
            ("is_pool", &true),
        ],
    );
    let mut spawns = Vec::new();
    let mut packs = Vec::new();
    for (offset, size) in [(1, 4), (2, 3)] {
        let child = root + offset;
        shard.insert_row(
            "game_creature_population",
            &[
                ("population_id", &child),
                ("max_count", &size),
                ("is_pool", &true),
                ("parent_id", &root),
                ("chance_bp", &5000),
            ],
        );
        let mut pack = Vec::new();
        for index in 0..size {
            let guid = guid::creature(TEST_WOLF_ENTRY, 88000 + offset as u32 * 10 + index);
            shard.insert_row(
                "game_creature_population_member",
                &[
                    ("source_guid", &guid),
                    ("population_id", &child),
                    ("entry", &TEST_WOLF_ENTRY),
                ],
            );
            spawns.push(world_spawn(
                guid,
                TEST_WOLF_ENTRY,
                429,
                [10.0, 20.0, 30.0],
                0,
                1,
            ));
            pack.push(guid.to_string());
        }
        packs.push(pack);
    }
    load_spawns(&shard, "clear", &spawns);
    for instance in [901, 902] {
        shard.assert_call(
            "ensure_instance",
            &[&instance.to_string(), "429", "0", &actor("1")],
        );
        let mut chosen: Vec<_> = shard
            .query_rows(&format!(
                "SELECT source_guid FROM game_creature_spawn WHERE instance_id = {instance}"
            ))
            .into_iter()
            .map(|row| row["source_guid"].clone())
            .collect();
        chosen.sort();
        assert!(packs.contains(&chosen), "one complete pack: {chosen:?}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn all_dungeon_populations_have_independent_spawn_and_patrol_lifecycles() {
    let mut shard = Standalone::start("full-world-population");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    let maps: Vec<u32> = DUNGEON_MAPS
        .iter()
        .chain(BATTLEGROUND_MAPS)
        .copied()
        .chain([0, 1, 369, 449, 450])
        .collect();
    let spawns: Vec<_> = maps
        .iter()
        .map(|&map_id| {
            world_spawn(
                source_guid(map_id),
                TEST_WOLF_ENTRY,
                map_id,
                [10.0, 20.0, 30.0],
                2,
                1,
            )
        })
        .collect();
    load_spawns(&shard, "clear", &spawns);
    let mut imported_maps: Vec<u32> = shard
        .query_rows("SELECT map_id FROM game_creature_spawn_map")
        .iter()
        .map(|row| row["map_id"].parse().unwrap())
        .collect();
    imported_maps.sort_unstable();
    let mut expected_maps = maps.clone();
    expected_maps.sort_unstable();
    assert_eq!(imported_maps, expected_maps);
    assert!(poll_until(Duration::from_secs(10), || {
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
            ))
            .len()
            == 5
    }));
    for map_id in DUNGEON_MAPS.iter().chain(BATTLEGROUND_MAPS) {
        assert!(
            shard
                .query_rows(&format!(
                    "SELECT guid FROM game_world_entity WHERE guid = {}",
                    source_guid(*map_id)
                ))
                .is_empty(),
            "map {map_id} source became an instance-zero entity"
        );
    }
    for (index, &map_id) in DUNGEON_MAPS.iter().enumerate() {
        let waypoint_id = 5_090_000 + index * 1000;
        shard.insert_row(
            "game_creature_waypoint",
            &[
                ("id", &waypoint_id),
                ("creature_guid", &source_guid(map_id)),
                ("x", &11),
                ("y", &20),
                ("z", &30),
            ],
        );
        let instance_id = 1000 + index;
        shard.assert_call(
            "ensure_instance",
            &[
                &instance_id.to_string(),
                &map_id.to_string(),
                "0",
                &actor("1"),
            ],
        );
        let copies = shard.query_rows(&format!(
            "SELECT guid, instance_id, respawn_secs FROM game_creature_spawn WHERE instance_id = {instance_id}"
        ));
        assert_eq!(copies.len(), 1, "map {map_id}: {copies:?}");
        let guid = &copies[0]["guid"];
        assert_ne!(guid, &source_guid(map_id).to_string());
        assert_eq!(copies[0]["respawn_secs"], "1");
        assert_eq!(
            shard
                .query_rows(&format!(
                    "SELECT id FROM game_creature_waypoint WHERE creature_guid = {guid}"
                ))
                .len(),
            1
        );
    }
    let instance_id = 1000
        + DUNGEON_MAPS
            .iter()
            .position(|map_id| *map_id == 533)
            .unwrap();
    let query = format!("SELECT guid, instance_id, life_seq FROM game_creature_spawn WHERE instance_id = {instance_id}");
    let copy = shard.query_rows(&query).remove(0);
    let guid = &copy["guid"];
    shard.assert_call("debug_kill_creature", &["1", guid]);
    assert!(
        poll_until(Duration::from_secs(90), || {
            shard
                .query_rows(&query)
                .first()
                .is_some_and(|row| row["life_seq"] == "2")
        }),
        "Instance creature did not respawn"
    );
    let live = shard.query_rows(&format!(
        "SELECT instance_id, dead FROM game_world_entity WHERE guid = {guid}"
    ));
    assert_eq!(live[0]["instance_id"], instance_id.to_string());
    assert_eq!(live[0]["dead"], "false");
    shard.assert_call("debug_reap_instance", &[&instance_id.to_string()]);
    assert!(shard.query_rows(&query).is_empty());
    assert!(shard
        .query_rows(&format!(
            "SELECT id FROM game_creature_waypoint WHERE creature_guid = {guid}"
        ))
        .is_empty());
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_creature_spawn WHERE guid = {}",
                source_guid(533)
            ))
            .len(),
        1
    );
    seed_dungeon_exit(&shard);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_teleport", &["1", "33", "10", "20", "30", "0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_set_health", &["1", "0"]);
    shard.assert_call("debug_repop", &["1"]);
    let ghost = shard
        .query_rows("SELECT map_id,x,y FROM game_character WHERE guid = 1")
        .remove(0);
    assert_eq!(ghost["map_id"], "0");
    assert_eq!(ghost["x"].parse::<f32>().unwrap(), 110.0);
    assert_eq!(ghost["y"].parse::<f32>().unwrap(), 200.0);
}

fn seed_dungeon_exit(shard: &Standalone) {
    shard.insert_row(
        "game_area",
        &[
            ("id", &5099000),
            ("map_id", &33),
            ("name", &"Fixture dungeon"),
        ],
    );
    shard.insert_row(
        "game_area_trigger",
        &[
            ("id", &5099000),
            ("map_id", &33),
            ("x", &10),
            ("y", &20),
            ("z", &30),
            ("radius", &1),
        ],
    );
    shard.insert_row(
        "game_areatrigger_teleport",
        &[
            ("trigger_id", &5099000),
            ("x", &100),
            ("y", &200),
            ("z", &30),
            ("name", &"Fixture exit"),
        ],
    );
    shard.insert_rows(
        "game_graveyard",
        &[
            &[
                ("id", &5099001),
                ("x", &10),
                ("y", &20),
                ("z", &30),
                ("name", &"Near dungeon coordinates"),
            ],
            &[
                ("id", &5099002),
                ("x", &110),
                ("y", &200),
                ("z", &30),
                ("name", &"Near outside entrance"),
            ],
        ],
    );
    shard.insert_rows(
        "game_graveyard_zone",
        &[
            &[
                ("row_id", &5099001),
                ("safe_loc_id", &5099001),
                ("zone_id", &5099000),
            ],
            &[
                ("row_id", &5099002),
                ("safe_loc_id", &5099002),
                ("zone_id", &5099000),
            ],
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_selected_world_entry_keeps_its_source_and_uses_its_own_guid_and_patrol() {
    let mut shard = Standalone::start("world-source-choice");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    let source = source_guid(0);
    let selected = guid::creature(PROFESSION_TRAINER_ENTRY, guid::creature_spawn_id(source));
    shard.insert_row(
        "game_creature_population",
        &[("population_id", &5099000), ("max_count", &1)],
    );
    shard.insert_row(
        "game_creature_population_member",
        &[
            ("source_guid", &source),
            ("population_id", &5099000),
            ("choices", &PROFESSION_TRAINER_ENTRY),
        ],
    );
    shard.insert_row(
        "game_creature_waypoint",
        &[
            ("id", &5099000),
            ("creature_guid", &source),
            ("x", &11),
            ("y", &20),
            ("z", &30),
        ],
    );
    let spawns = [world_spawn(
        source,
        TEST_WOLF_ENTRY,
        0,
        [10.0, 20.0, 30.0],
        2,
        1,
    )];
    for _ in 0..2 {
        load_spawns(&shard, "clear", &spawns);
        assert!(poll_until(Duration::from_secs(10), || {
            !shard
                .query_rows(&format!(
                    "SELECT guid FROM game_world_entity WHERE guid = {selected}"
                ))
                .is_empty()
        }));
        assert!(shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE guid = {source}"
            ))
            .is_empty());
        let rows = shard.query_rows(&format!(
            "SELECT entry,source_guid FROM game_creature_spawn WHERE guid = {selected}"
        ));
        assert_eq!(rows[0]["entry"], PROFESSION_TRAINER_ENTRY.to_string());
        assert_eq!(rows[0]["source_guid"], source.to_string());
        assert_eq!(
            shard
                .query_rows(&format!(
                    "SELECT guid FROM game_creature_spawn WHERE guid = {source}"
                ))
                .len(),
            1
        );
        assert_eq!(
            shard
                .query_rows(&format!(
                    "SELECT id FROM game_creature_waypoint WHERE creature_guid = {selected}"
                ))
                .len(),
            1
        );
        assert_eq!(
            shard
                .query_rows(&format!(
                    "SELECT id FROM game_creature_waypoint WHERE creature_guid = {source}"
                ))
                .len(),
            1
        );
    }
    let extra = world_spawn(
        source_guid(533),
        TEST_WOLF_ENTRY,
        533,
        [10.0, 20.0, 30.0],
        0,
        1,
    );
    load_spawns(&shard, "insert", &[extra]);
    let mut maps: Vec<u32> = shard
        .query_rows("SELECT map_id FROM game_creature_spawn_map")
        .iter()
        .map(|row| row["map_id"].parse().unwrap())
        .collect();
    maps.sort_unstable();
    assert_eq!(maps, [0, 533]);
    load_spawns(&shard, "clear", &spawns);
    let maps = shard.query_rows("SELECT map_id FROM game_creature_spawn_map");
    assert_eq!(maps.len(), 1);
    assert_eq!(maps[0]["map_id"], "0");
}
