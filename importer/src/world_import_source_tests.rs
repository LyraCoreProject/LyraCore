use super::*;
use crate::standalone_support;

#[test]
fn tavern_import_selects_patch_and_replaces_rows() {
    let connection = rusqlite::Connection::open_in_memory().unwrap();
    connection.execute_batch("CREATE TABLE areatrigger_tavern (id INTEGER, patch_min INTEGER, PRIMARY KEY (id, patch_min)); INSERT INTO areatrigger_tavern VALUES (71,0),(71,10),(72,10),(73,11)").unwrap();
    let source = WorldSource::fixture(connection);
    let load = build_tavern_area_trigger(&source).unwrap();
    assert_eq!(
        (load.family, load.table),
        ("globals", "game_tavern_area_trigger")
    );
    assert_eq!(load.text(), ["trigger_id=71", "trigger_id=72"]);
}

#[test]
fn a_creature_ai_import_brings_the_quests_and_gossip_families() {
    let args = |family| {
        crate::cli::world_import_args([
            "--dump",
            "fixture.sqlite",
            "--family",
            family,
            "--world-profile",
            "full-world",
        ])
    };
    let ai = args("creature-ai");
    assert_eq!(companion_families(&ai), ["quests", "gossip"]);
    assert_eq!(
        companion_families(&args("creatures")),
        [game_events::FAMILY]
    );
    assert!(companion_families(&args("quests")).is_empty());
    // The Package stage of a companion family runs with the import too.
    for family in ["creature-ai", "quests", "gossip"] {
        assert!(writes_family(&ai, family), "{family}");
    }
    assert!(!writes_family(&ai, "items"));

    let manifest = |family: &str| Some(format!(r#"{{"family":"{family}"}}"#));
    let mut plan = DumpPlan {
        stmts: vec!["DELETE FROM game_creature_ai_summon".into()],
        stamps: vec![("creature-ai", 1)],
        world_source_manifest: manifest("creature-ai"),
        ..Default::default()
    };
    for (family, table) in [
        ("quests", "game_quest_script"),
        ("gossip", "game_gossip_script"),
    ] {
        plan.absorb(DumpPlan {
            stmts: vec![format!("DELETE FROM {table}")],
            loads: vec![crate::load::TableLoad {
                family,
                table,
                rows: Vec::new(),
            }],
            stamps: vec![(family, 2)],
            world_source_manifest: manifest(family),
            ..Default::default()
        })
        .unwrap();
    }
    assert_eq!(
        plan.stmts,
        [
            "DELETE FROM game_creature_ai_summon",
            "DELETE FROM game_quest_script",
            "DELETE FROM game_gossip_script"
        ]
    );
    let loaded: Vec<_> = plan.loads.iter().map(|load| load.table).collect();
    assert_eq!(loaded, ["game_quest_script", "game_gossip_script"]);
    assert_eq!(
        plan.stamps,
        [("creature-ai", 1), ("quests", 2), ("gossip", 2)]
    );
    let manifests: serde_json::Value =
        serde_json::from_str(&plan.world_source_manifest.unwrap()).unwrap();
    let families: Vec<_> = manifests
        .as_array()
        .unwrap()
        .iter()
        .map(|manifest| manifest["family"].as_str().unwrap())
        .collect();
    assert_eq!(families, ["creature-ai", "quests", "gossip"]);
}

fn source_args(profile: &str) -> (WorldSource, WorldImportArgs) {
    let path = std::env::var("LYRACORE_VMANGOS_SQLITE").unwrap();
    let client = std::env::var("LYRACORE_TEST_DBC").unwrap();
    let source = WorldSource::open(std::path::Path::new(&path)).unwrap();
    let args = crate::cli::world_import_args([
        "--dump",
        &path,
        "--dbc",
        &client,
        "--world-profile",
        profile,
    ]);
    (source, args)
}

#[test]
#[ignore = "requires LYRACORE_VMANGOS_SQLITE and LYRACORE_TEST_DBC"]
fn creature_ai_alone_owns_event_requirements() {
    for profile in ["full-world", "alliance-single"] {
        let (source, mut args) = source_args(profile);
        args.family = Some("quests".into());
        let quests = build_vmangos_plan(&source, &args).unwrap();
        assert!(!quests
            .stmts
            .iter()
            .any(|sql| sql.contains("game_quest_event_requirement")));
        args.family = Some("creature-ai".into());
        let ai = build_vmangos_plan(&source, &args).unwrap();
        assert!(ai
            .stmts
            .iter()
            .any(|sql| sql.starts_with("DELETE FROM game_quest_event_requirement")));
        let inserted: Vec<_> = ai
            .stmts
            .iter()
            .filter(|sql| sql.starts_with("INSERT INTO game_quest_event_requirement"))
            .collect();
        assert_eq!(inserted.len(), 1);
        assert_eq!(inserted[0].contains(",2460)"), profile == "full-world");
        assert!(inserted[0].contains(",2608)"));
    }
}

#[test]
#[ignore = "requires LYRACORE_VMANGOS_SQLITE, LYRACORE_TEST_DBC, SpacetimeDB and Wasm"]
fn full_world_source_loads_every_definition_and_spawn_locally() {
    let (source, args) = source_args("full-world");
    let plan = build_vmangos_plan(&source, &args).unwrap();
    assert_eq!(plan.spawn_row_count, 65_969);
    assert_eq!(
        plan.stmts
            .iter()
            .filter(|sql| sql.starts_with("DELETE FROM game_quest_event_requirement"))
            .count(),
        1
    );
    let mut node = standalone_support::Standalone::start("full-world-source");
    node.publish_module();
    node.assert_call("claim_operator", &[]);
    node.assert_call("install_guid_range", &["0"]);
    for (index, statement) in plan.stmts.iter().enumerate() {
        node.assert_sql(statement);
        if index % 100 == 0 {
            eprintln!(
                "full-world catalogue: {index}/{} statements",
                plan.stmts.len()
            );
        }
    }
    crate::load::load_into(&node, &plan.loads);
    for (index, (reducer, batch)) in plan.reducer_batches(&args).unwrap().iter().enumerate() {
        if index % 50 == 0 {
            eprintln!("full-world reducer batch {index}: {reducer}");
        }
        node.assert_call(reducer, &[&serde_json::to_string(batch).unwrap()]);
    }
    assert_eq!(
        node.query_rows("SELECT entry FROM game_creature_template")
            .len(),
        10_376
    );
    let sources = node.query_rows(
        "SELECT guid, map_id FROM game_creature_spawn WHERE source_guid = 0 AND instance_id = 0",
    );
    assert_eq!(sources.len(), 65_969);
    let maps: std::collections::BTreeSet<_> = sources
        .iter()
        .map(|row| row["map_id"].parse::<u32>().unwrap())
        .collect();
    assert_eq!(maps.len(), 36);
    for map in lyracore_shared::instance::DUNGEON_MAPS
        .iter()
        .chain(lyracore_shared::instance::BATTLEGROUND_MAPS)
    {
        assert!(node
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE map_id = {map} AND instance_id = 0"
            ))
            .is_empty());
    }
    assert!(
        standalone_support::poll_until(std::time::Duration::from_secs(180), || {
            std::thread::sleep(std::time::Duration::from_secs(2));
            [0, 1].into_iter().all(|map| {
                node.query_rows(&format!(
                    "SELECT guid FROM game_world_entity WHERE map_id = {map} AND instance_id = 0"
                ))
                .len()
                    > 1_500
            })
        }),
        "continent populations did not materialize within three minutes"
    );
    for (index, batch) in plan.spawn_batches.iter().enumerate() {
        let reducer = if index == 0 {
            "import_creature_spawns"
        } else {
            "import_creature_spawns_append"
        };
        node.assert_call(reducer, &[&serde_json::to_string(batch).unwrap()]);
    }
    assert_eq!(
        node.query_rows(
            "SELECT guid FROM game_creature_spawn WHERE source_guid = 0 AND instance_id = 0"
        )
        .len(),
        65_969
    );
}

#[test]
fn crit_catalogue_interpolates_missing_levels_and_refuses_invalid_rates() {
    let connection = rusqlite::Connection::open_in_memory().unwrap();
    connection.execute_batch("CREATE TABLE player_crit_per_agility (class INTEGER, level INTEGER, rate REAL); INSERT INTO player_crit_per_agility VALUES (1,1,4),(1,3,6),(1,60,20),(8,1,10),(8,60,20)").unwrap();
    let source = WorldSource::fixture(connection);
    let rows = build_crit_per_agility(&source).unwrap().text();
    for row in [
        "class_level=258,class=1,level=2,rate=5",
        "class_level=316,class=1,level=60,rate=20",
        "class_level=2108,class=8,level=60,rate=20",
    ] {
        assert!(rows.iter().any(|loaded| loaded == row), "{row}");
    }
    assert_eq!(rows.len(), 120);
    let connection = source.fixture_connection();
    connection
        .execute(
            "UPDATE player_crit_per_agility SET rate = 0 WHERE level = 60",
            [],
        )
        .unwrap();
    assert!(build_crit_per_agility(&source).is_err());
    connection
        .execute("DELETE FROM player_crit_per_agility WHERE level = 60", [])
        .unwrap();
    assert!(build_crit_per_agility(&source).is_err());
}

fn globals_source() -> WorldSource {
    let connection = rusqlite::Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE player_classlevelstats (class INTEGER, level INTEGER, basehp INTEGER, basemana INTEGER);
             INSERT INTO player_classlevelstats VALUES (1,2,60,0);
             CREATE TABLE player_levelstats (race INTEGER, class INTEGER, level INTEGER, str INTEGER, agi INTEGER, sta INTEGER, inte INTEGER, spi INTEGER);
             INSERT INTO player_levelstats VALUES (2,1,3,24,20,23,21,22);
             CREATE TABLE player_crit_per_agility (class INTEGER, level INTEGER, rate REAL);
             INSERT INTO player_crit_per_agility VALUES (1,1,4.5),(1,60,20);
             CREATE TABLE playercreateinfo (race INTEGER, class INTEGER, map INTEGER, zone INTEGER, position_x REAL, position_y REAL, position_z REAL, orientation REAL);
             INSERT INTO playercreateinfo VALUES (2,1,1,14,-618.5,-4251.75,38.5,0.25);
             CREATE TABLE game_graveyard_zone (id INTEGER, ghost_zone INTEGER, faction INTEGER, patch_min INTEGER, patch_max INTEGER, PRIMARY KEY (id, ghost_zone, patch_min));
             INSERT INTO game_graveyard_zone VALUES (105,12,469,0,10);
             CREATE TABLE playercreateinfo_spell (race INTEGER, class INTEGER, spell INTEGER, build_min INTEGER, build_max INTEGER);
             INSERT INTO playercreateinfo_spell VALUES (2,1,20572,0,5875);
             CREATE TABLE playercreateinfo_action (race INTEGER, class INTEGER, button INTEGER, action INTEGER, type INTEGER);
             INSERT INTO playercreateinfo_action VALUES (2,1,0,6603,0);
             CREATE TABLE playercreateinfo_item (race INTEGER, class INTEGER, itemid INTEGER, amount INTEGER);
             INSERT INTO playercreateinfo_item VALUES (2,1,117,4);
             CREATE TABLE areatrigger_teleport (id INTEGER, patch INTEGER, name TEXT, required_condition INTEGER, target_map INTEGER, target_position_x REAL, target_position_y REAL, target_position_z REAL, target_orientation REAL, PRIMARY KEY (id, patch));
             INSERT INTO areatrigger_teleport VALUES (45,0,' Scarlet Monastery ',0,1,3.5,-4.25,5.75,1.5);
             CREATE TABLE areatrigger_tavern (id INTEGER, patch_min INTEGER, PRIMARY KEY (id, patch_min));
             INSERT INTO areatrigger_tavern VALUES (71,0);",
        )
        .unwrap();
    WorldSource::fixture(connection)
}

fn one_row(load: &TableLoad, table: &str) -> String {
    assert_eq!((load.family, load.table), ("globals", table));
    let [row] = load.text().try_into().unwrap();
    row
}

#[test]
fn class_level_stats_key_each_class_and_level() {
    let [stats, _] = build_stats(&globals_source()).unwrap();
    assert_eq!(
        one_row(&stats, "game_class_level_stats"),
        "class_level=258,class=1,level=2,base_health=60,base_mana=0"
    );
}

#[test]
fn level_stats_key_each_race_class_and_level() {
    let [_, stats] = build_stats(&globals_source()).unwrap();
    assert_eq!(
        one_row(&stats, "game_level_stats"),
        "race_class_level=131331,race=2,class=1,level=3,strength=24,agility=20,stamina=23,intellect=21,spirit=22"
    );
}

#[test]
fn start_positions_keep_map_zone_and_facing() {
    assert_eq!(
        one_row(&build_start_position(&globals_source()).unwrap(), "game_start_position"),
        "race_class=513,race=2,class=1,map_id=1,zone_id=14,x=-618.5,y=-4251.75,z=38.5,orientation=0.25,display_id=0"
    );
}

#[test]
fn graveyard_zones_number_rows_from_one() {
    assert_eq!(
        one_row(
            &build_graveyard_zone(&globals_source()).unwrap(),
            "game_graveyard_zone"
        ),
        "row_id=1,safe_loc_id=105,zone_id=12,faction=469"
    );
}

#[test]
fn createinfo_spells_number_rows_from_one() {
    assert_eq!(
        one_row(
            &build_createinfo_spell(&globals_source()).unwrap(),
            "game_createinfo_spell"
        ),
        "id=1,race=2,class=1,spell_id=20572"
    );
}

#[test]
fn createinfo_actions_number_rows_from_one() {
    assert_eq!(
        one_row(
            &build_createinfo_action(&globals_source()).unwrap(),
            "game_createinfo_action"
        ),
        "row_id=1,race=2,class=1,button=0,action=6603,action_type=0"
    );
}

#[test]
fn areatrigger_teleports_trim_the_name_and_keep_the_target() {
    assert_eq!(
        one_row(
            &build_areatrigger_teleport(&globals_source()).unwrap(),
            "game_areatrigger_teleport"
        ),
        "trigger_id=45,target_map=1,x=3.5,y=-4.25,z=5.75,o=1.5,name='Scarlet Monastery'"
    );
}

/// One load of every table the `globals` family builds, each with rows.
pub(crate) fn sample_loads() -> Vec<TableLoad> {
    globals_loads(&globals_source(), None).unwrap()
}
