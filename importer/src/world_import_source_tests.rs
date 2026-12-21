use super::*;
use crate::standalone_support;

#[test]
fn two_families_spawns_load_as_one_table() {
    let load = |guid: u64| {
        Some(TableLoad::new(
            "creatures",
            "game_creature_spawn",
            vec![Row::new().with("guid", guid)],
        ))
    };
    let mut combined = None;
    for more in [load(1), None, load(2)] {
        append_rows(&mut combined, more);
    }
    let guids: Vec<_> = combined
        .unwrap()
        .rows
        .iter()
        .map(|row| row.get("guid").cloned())
        .collect();
    assert_eq!(guids, [Some(Value::Int(1)), Some(Value::Int(2))]);
}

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
        stamps: vec![("creature-ai", 1)],
        world_source_manifest: manifest("creature-ai"),
        ..Default::default()
    };
    for (family, table) in [
        ("quests", "game_quest_script"),
        ("gossip", "game_gossip_script"),
    ] {
        plan.absorb(DumpPlan {
            loads: vec![crate::load::TableLoad::new(family, table, Vec::new())],
            stamps: vec![(family, 2)],
            world_source_manifest: manifest(family),
            ..Default::default()
        })
        .unwrap();
    }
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
#[ignore = "requires LYRACORE_STRICT_SOURCE_PROFILE=0, LYRACORE_VMANGOS_SQLITE and LYRACORE_TEST_DBC"]
fn snapshot_drift_full_world_plan_reports_skipped_scripts() {
    let (source, args) = source_args("full-world");
    let plan = build_vmangos_plan(&source, &args).unwrap();
    let manifests: serde_json::Value =
        serde_json::from_str(&plan.world_source_manifest.unwrap()).unwrap();
    let ai = manifests
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["family"] == "creature-ai")
        .unwrap();
    eprintln!("{}", source.findings_summary(&args.source_sha));
    for table in ScriptTable::ALL {
        let name = table.source_table();
        for id in source.skipped_ids(name).unwrap() {
            assert!(
                ai["scripts"][name]["unsupported"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|finding| finding["id"] == id
                        && finding["reason"]
                            .as_str()
                            .unwrap()
                            .ends_with(":no-loadable-commands")),
                "{name} {id}"
            );
        }
    }
}

#[test]
#[ignore = "requires LYRACORE_VMANGOS_SQLITE"]
fn pinned_globals_and_pets_plans_load_dodge_rates_and_owner_auras() {
    let path = std::env::var("LYRACORE_VMANGOS_SQLITE").unwrap();
    let source = WorldSource::open(std::path::Path::new(&path)).unwrap();
    let mut args = crate::cli::world_import_args([
        "--dump",
        &path,
        "--family",
        "globals",
        "--world-profile",
        "full-world",
    ]);
    let globals = build_vmangos_plan(&source, &args).unwrap();
    let rates = crate::load::loaded_text(&globals.loads, "game_dodge_per_agility");
    assert_eq!(rates.len(), 9 * 60);
    assert_eq!(rates[0], "class_level=257,class=1,level=1,rate=4");

    args.family = Some("pets".into());
    let pets = build_vmangos_plan(&source, &args).unwrap();
    let levels = crate::load::loaded_text(&pets.loads, "game_pet_level_stats");
    assert_eq!(levels.len(), 483 + 20 * 63);
    assert!(levels.iter().any(|row| row.contains(
        "entry=575,level=35,health=1403,mana=0,armor=1328,intellect=35,spirit=49,strength=69,agility=59,stamina=138,"
    )));
    let auras = crate::load::loaded_text(&pets.loads, "game_pet_owner_aura");
    assert_eq!(auras.len(), 23);
    assert!(auras
        .iter()
        .any(|row| row.ends_with(",spell_id=23785,pet_entry=416,aura_spell=23759")));
}

#[test]
#[ignore = "requires LYRACORE_VMANGOS_SQLITE and LYRACORE_TEST_DBC"]
fn creature_ai_alone_owns_event_requirements() {
    for profile in ["full-world", "alliance-single"] {
        let (source, mut args) = source_args(profile);
        args.family = Some("quests".into());
        let quests = build_vmangos_plan(&source, &args).unwrap();
        assert!(!quests
            .loads
            .iter()
            .any(|load| load.table == "game_quest_event_requirement"));
        args.family = Some("creature-ai".into());
        let ai = build_vmangos_plan(&source, &args).unwrap();
        let requirements: Vec<_> = ai
            .loads
            .iter()
            .filter(|load| load.table == "game_quest_event_requirement")
            .collect();
        assert_eq!(requirements.len(), 1);
        let rows = requirements[0].text();
        let has = |quest: u32| {
            rows.iter()
                .any(|row| row.ends_with(&format!(",quest_entry={quest}")))
        };
        assert_eq!(has(2460), profile == "full-world");
        assert!(has(2608));
    }
}

#[test]
#[ignore = "requires LYRACORE_VMANGOS_SQLITE, LYRACORE_TEST_DBC, SpacetimeDB and Wasm"]
fn full_world_source_loads_every_definition_and_spawn_locally() {
    let (source, args) = source_args("full-world");
    let plan = build_vmangos_plan(&source, &args).unwrap();
    // Disabled placements loaded by scripts and the Ruins squad remain map data.
    const SPAWNS: usize = 65_969 + 32;
    assert_eq!(plan.spawns.as_ref().unwrap().rows.len(), SPAWNS);
    assert_eq!(
        plan.loads
            .iter()
            .filter(|load| load.table == "game_quest_event_requirement")
            .count(),
        1
    );
    let mut node = standalone_support::Standalone::start("full-world-source");
    node.publish_module();
    node.assert_call("claim_operator", &[]);
    node.assert_call("install_guid_range", &["0"]);
    crate::load::load_into(&node, &plan.loads);
    for (index, step) in plan.steps(&args).unwrap().into_iter().enumerate() {
        match step {
            Step::Load(load) => crate::load::load_into(&node, std::slice::from_ref(load)),
            Step::Call(reducer, batch) => {
                if index % 50 == 0 {
                    eprintln!("full-world reducer batch {index}: {reducer}");
                }
                node.assert_call(reducer, &[&serde_json::to_string(batch).unwrap()]);
            }
        }
    }
    assert_eq!(
        node.query_rows("SELECT entry FROM game_creature_template")
            .len(),
        10_381
    );
    let sources = node.query_rows(
        "SELECT guid, map_id FROM game_creature_spawn WHERE source_guid = 0 AND instance_id = 0",
    );
    assert_eq!(sources.len(), SPAWNS);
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
    crate::load::load_into(&node, plan.spawns.as_slice());
    assert_eq!(
        node.query_rows(
            "SELECT guid FROM game_creature_spawn WHERE source_guid = 0 AND instance_id = 0"
        )
        .len(),
        SPAWNS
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

#[test]
fn dodge_rates_interpolate_by_class_and_reject_duplicate_levels() {
    let source = globals_source();
    let load = build_dodge_per_agility(&source).unwrap();
    assert_eq!(load.table, "game_dodge_per_agility");
    assert_eq!(load.text()[2], "class_level=259,class=1,level=3,rate=8");
    source
        .fixture_connection()
        .execute("INSERT INTO player_dodge_per_agility VALUES (1,4,11)", [])
        .unwrap();
    assert!(build_dodge_per_agility(&source).is_err());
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
             CREATE TABLE player_dodge_per_agility (class INTEGER, level INTEGER, rate REAL);
             INSERT INTO player_dodge_per_agility VALUES (1,1,4),(1,4,10),(1,60,20);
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
             CREATE TABLE locales_areatrigger (entry INTEGER PRIMARY KEY, message_loc1 TEXT,message_loc2 TEXT,message_loc3 TEXT,message_loc4 TEXT,message_loc5 TEXT,message_loc6 TEXT,message_loc7 TEXT,message_loc8 TEXT);
             INSERT INTO locales_areatrigger VALUES (45,NULL,'Clé requise','',NULL,NULL,NULL,NULL,'Ключ');
             CREATE TABLE areatrigger_teleport (id INTEGER, patch INTEGER, name TEXT, message TEXT, required_level INTEGER, required_condition INTEGER, target_map INTEGER, target_position_x REAL, target_position_y REAL, target_position_z REAL, target_orientation REAL, PRIMARY KEY (id, patch));
             INSERT INTO areatrigger_teleport VALUES (45,0,' Scarlet Monastery ','Bring a key.',20,42,1,3.5,-4.25,5.75,1.5);
             CREATE TABLE cinematic_waypoints (cinematic INTEGER, timer INTEGER, position_x REAL, position_y REAL, position_z REAL, PRIMARY KEY (cinematic,timer));
             INSERT INTO cinematic_waypoints VALUES (81,0,10.0,20.0,30.0);
             CREATE TABLE areatrigger_tavern (id INTEGER, patch_min INTEGER, PRIMARY KEY (id, patch_min));
             INSERT INTO areatrigger_tavern VALUES (71,0);
             CREATE TABLE faction (id INTEGER, build INTEGER, team INTEGER, PRIMARY KEY (id, build));
             INSERT INTO faction VALUES (169,5875,0),(369,5875,169),(87,5875,0);
             CREATE TABLE creature_onkill_reputation (creature_id INTEGER, patch INTEGER, RewOnKillRepFaction1 INTEGER, RewOnKillRepFaction2 INTEGER, MaxStanding1 INTEGER, IsTeamAward1 INTEGER, RewOnKillRepValue1 INTEGER, MaxStanding2 INTEGER, IsTeamAward2 INTEGER, RewOnKillRepValue2 INTEGER, TeamDependent INTEGER, PRIMARY KEY (creature_id, patch));
             INSERT INTO creature_onkill_reputation VALUES (7883,0,369,87,3,1,5,7,0,-25,0),(7883,10,369,87,5,1,25,7,0,-125,0),(7883,11,369,87,7,1,99,7,0,-99,0),(7884,0,999,0,7,0,5,0,0,0,0);
             CREATE TABLE reputation_reward_rate (faction INTEGER PRIMARY KEY, quest_rate REAL, creature_rate REAL, spell_rate REAL);
             INSERT INTO reputation_reward_rate VALUES (169,0,1.5,2),(369,1,-1,2),(87,1,1,-1),(999,1,1,1);
             CREATE TABLE reputation_spillover_template (faction INTEGER, faction1 INTEGER, rate_1 REAL, rank_1 INTEGER, faction2 INTEGER, rate_2 REAL, rank_2 INTEGER, faction3 INTEGER, rate_3 REAL, rank_3 INTEGER, faction4 INTEGER, rate_4 REAL, rank_4 INTEGER, PRIMARY KEY (faction));
             INSERT INTO reputation_spillover_template VALUES (169,369,0.5,7,87,0.25,3,0,0.0,0,0,0.0,0),(369,369,1.0,7,999,1.0,7,0,0.0,0,0,0.0,0),(998,369,1.0,7,0,0.0,0,0,0.0,0,0,0.0,0);",
        )
        .unwrap();
    locales::fixture(&connection);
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
fn portal_messages_keep_locale_slots_across_missing_translations() {
    assert_eq!(
        build_areatrigger_locales(&globals_source()).unwrap().text(),
        [
            "key=11522,message='Clé requise'",
            "key=11528,message='Ключ'"
        ]
    );
}

#[test]
fn areatrigger_teleports_preserve_the_name_and_keep_the_target() {
    assert_eq!(
        one_row(
            &build_areatrigger_teleport(&globals_source()).unwrap(),
            "game_areatrigger_teleport"
        ),
        "trigger_id=45,target_map=1,x=3.5,y=-4.25,z=5.75,o=1.5,name=' Scarlet Monastery ',condition_id=42,required_level=20,message='Bring a key.'"
    );
}

#[test]
fn on_kill_reputation_takes_the_latest_patch_and_names_the_team_award_faction() {
    assert_eq!(
        one_row(
            &build_onkill_reputation(&globals_source()).unwrap(),
            "game_creature_onkill_reputation"
        ),
        "creature_entry=7883,team_dependent=false,faction_1=369,value_1=25,max_rank_1=5,team_faction_1=169,faction_2=87,value_2=-125,max_rank_2=7,team_faction_2=0"
    );
}

#[test]
fn reputation_rates_keep_zero_and_skip_unknown_factions_and_negative_rows() {
    assert_eq!(
        one_row(
            &build_reputation_reward_rate(&globals_source()).unwrap(),
            "game_reputation_reward_rate"
        ),
        "faction=169,quest_rate=0,creature_rate=1.5,spell_rate=2"
    );
}

#[test]
fn a_reputation_spillover_template_naming_a_faction_faction_dbc_lacks_is_dropped_whole() {
    assert_eq!(
        one_row(
            &build_reputation_spillover(&globals_source()).unwrap(),
            "game_reputation_spillover"
        ),
        "faction=169,faction_1=369,rate_1=0.5,max_rank_1=7,faction_2=87,rate_2=0.25,max_rank_2=3,faction_3=0,rate_3=0,max_rank_3=0,faction_4=0,rate_4=0,max_rank_4=0"
    );
}

/// One load of every table the `globals` family builds, each with rows.
pub(crate) fn sample_loads() -> Vec<TableLoad> {
    globals_loads(&globals_source(), None).unwrap()
}

/// Exercise the real family planners without a dump or client installation. In
/// particular, a fixture's own SQLite schema must not authorize new source reads.
#[test]
fn world_builders_read_only_profiled_source_tables() -> Result<()> {
    let profile: serde_json::Value =
        serde_json::from_str(include_str!("../manifests/vmangos-4641790.json"))?;
    let db = rusqlite::Connection::open_in_memory()?;
    for (table, contract) in profile["tables"].as_object().unwrap() {
        let columns = contract["columns"]
            .as_object()
            .unwrap()
            .iter()
            .flat_map(|(kind, names)| {
                names
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(move |name| format!(r#""{}" {kind}"#, name.as_str().unwrap()))
            })
            .collect::<Vec<_>>()
            .join(",");
        db.execute(&format!(r#"CREATE TABLE "{table}" ({columns})"#), [])?;
    }
    let source = WorldSource::fixture(db);
    let mut args =
        crate::cli::world_import_args(["--dump", "empty.sqlite", "--world-profile", "full-world"]);
    for &family in FAMILIES {
        args.family = Some(family.into());
        if family == "spellmeta" {
            vmangos_spellmeta::plan_with_client(&source, None)?;
        } else {
            vmangos_family_plan(&source, &args).with_context(|| format!("planning {family}"))?;
        }
    }
    // Empty spell_template skips the per-row overlay in WorldSource.
    crate::vmangos_spell::SpellMods::load(&source)?;
    crate::vmangos_spell::read(&source)?;
    dbc::findings(&source)?;
    Ok(())
}
