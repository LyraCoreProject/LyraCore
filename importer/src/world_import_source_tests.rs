use super::*;
use crate::standalone_support;

#[test]
fn tavern_import_selects_patch_and_replaces_rows() {
    let connection = rusqlite::Connection::open_in_memory().unwrap();
    connection.execute_batch("CREATE TABLE areatrigger_tavern (id INTEGER, patch_min INTEGER, PRIMARY KEY (id, patch_min)); INSERT INTO areatrigger_tavern VALUES (71,0),(71,10),(72,10),(73,11)").unwrap();
    let source = WorldSource::fixture(connection);
    let statements = build_tavern_area_trigger_sql(&source).unwrap();
    assert_eq!(
        statements,
        vec![
            "DELETE FROM game_tavern_area_trigger WHERE trigger_id >= 0".to_string(),
            "INSERT INTO game_tavern_area_trigger (trigger_id) VALUES (71),(72)".to_string(),
        ]
    );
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
    let statements = build_crit_per_agility_sql(&source).unwrap();
    let inserts = statements.join(";");
    assert!(inserts.contains("(258,1,2,5)"));
    assert!(inserts.contains("(316,1,60,20)"));
    assert!(inserts.contains("(2108,8,60,20)"));
    assert_eq!(inserts.matches("),(").count(), 119);
    let connection = source.fixture_connection();
    connection
        .execute(
            "UPDATE player_crit_per_agility SET rate = 0 WHERE level = 60",
            [],
        )
        .unwrap();
    assert!(build_crit_per_agility_sql(&source).is_err());
    connection
        .execute("DELETE FROM player_crit_per_agility WHERE level = 60", [])
        .unwrap();
    assert!(build_crit_per_agility_sql(&source).is_err());
}
