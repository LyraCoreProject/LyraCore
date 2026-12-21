use super::*;
use crate::standalone_support;
use crate::world_source::{sqlite_fixture, FixtureTable};
use rusqlite::types::Value::{Integer as N, Text};

#[expect(
    clippy::too_many_lines,
    reason = "Keep the related fixture tables together in a single source snapshot"
)]
fn gameobject_source() -> WorldSource {
    let template_columns = &[
        ("entry", "INTEGER"),
        ("patch", "INTEGER"),
        ("type", "INTEGER"),
        ("displayId", "INTEGER"),
        ("flags", "INTEGER DEFAULT 0"),
        ("faction", "INTEGER DEFAULT 0"),
        ("name", "TEXT"),
        ("icon", "TEXT"),
        ("data23", "INTEGER DEFAULT 0"),
        ("data0", "INTEGER"),
        ("data1", "INTEGER"),
        ("data2", "INTEGER"),
        ("data3", "INTEGER"),
        ("data4", "INTEGER DEFAULT 0"),
        ("data5", "INTEGER"),
        ("data7", "INTEGER DEFAULT 0"),
        ("data8", "INTEGER DEFAULT 0"),
        ("data9", "INTEGER DEFAULT 0"),
        ("data10", "INTEGER DEFAULT 0"),
        ("data17", "INTEGER DEFAULT 0"),
        ("data11", "INTEGER DEFAULT 0"),
        ("data12", "INTEGER DEFAULT 0"),
        ("data6", "INTEGER"),
        ("size", "REAL"),
        ("script_name", "TEXT"),
        ("mingold", "INTEGER"),
        ("maxgold", "INTEGER"),
    ];
    let template = |entry, patch, kind, name: &str| {
        let ritual = kind == 18;
        [
            ("entry", N(entry)),
            ("patch", N(patch)),
            ("type", N(kind)),
            ("displayId", N(1)),
            ("name", Text(name.into())),
            ("data0", N(if ritual { 3 } else { 0 })),
            (
                "data1",
                N(if entry == 5090042 {
                    5090042
                } else if kind == 10 {
                    -1
                } else if ritual {
                    7720
                } else {
                    0
                }),
            ),
            ("data2", N(if ritual { 698 } else { 0 })),
            ("data3", N(0)),
            ("data5", N(0)),
            ("data6", N(i64::from(ritual))),
            ("size", N(1)),
            ("script_name", Text(String::new())),
            ("mingold", N(if entry == 5090042 { 40 } else { 0 })),
            ("maxgold", N(if entry == 5090042 { 40 } else { 0 })),
        ]
    };
    let spawn_columns = &[
        ("guid", "INTEGER"),
        ("id", "INTEGER"),
        ("map", "INTEGER"),
        ("position_x", "REAL"),
        ("position_y", "REAL"),
        ("position_z", "REAL"),
        ("orientation", "REAL"),
        ("rotation0", "REAL"),
        ("rotation1", "REAL"),
        ("rotation2", "REAL"),
        ("rotation3", "REAL"),
        ("state", "INTEGER"),
        ("spawn_flags", "INTEGER"),
        ("patch_min", "INTEGER"),
        ("patch_max", "INTEGER"),
        ("visibility_mod", "REAL"),
        ("spawntimesecsmin", "INTEGER"),
        ("spawntimesecsmax", "INTEGER"),
        ("animprogress", "INTEGER"),
    ];
    let spawn = |guid, entry, state, flags, patch_max| {
        [
            ("guid", N(guid)),
            ("id", N(entry)),
            ("map", N(0)),
            ("position_x", N(0)),
            ("position_y", N(0)),
            ("position_z", N(0)),
            ("orientation", N(0)),
            ("rotation0", N(0)),
            ("rotation1", N(0)),
            ("rotation2", N(0)),
            ("rotation3", N(0)),
            ("state", N(state)),
            ("spawn_flags", N(flags)),
            ("patch_min", N(0)),
            ("patch_max", N(patch_max)),
            ("visibility_mod", N(0)),
            ("spawntimesecsmin", N(300)),
            ("spawntimesecsmax", N(300)),
            ("animprogress", N(100)),
        ]
    };
    sqlite_fixture(&[
        FixtureTable {
            name: "pool_template",
            columns: &[
                ("entry", "INTEGER"),
                ("max_limit", "INTEGER"),
                ("flags", "INTEGER"),
                ("patch_min", "INTEGER"),
                ("patch_max", "INTEGER"),
            ],
            key: &["entry", "patch_min", "patch_max"],
            rows: &[],
        },
        FixtureTable {
            name: "pool_pool",
            columns: &[
                ("pool_id", "INTEGER"),
                ("mother_pool", "INTEGER"),
                ("chance", "REAL"),
                ("flags", "INTEGER"),
            ],
            key: &["pool_id"],
            rows: &[],
        },
        FixtureTable {
            name: "pool_gameobject",
            columns: &[
                ("guid", "INTEGER"),
                ("pool_entry", "INTEGER"),
                ("chance", "REAL"),
                ("flags", "INTEGER"),
                ("patch_min", "INTEGER"),
                ("patch_max", "INTEGER"),
            ],
            key: &["guid"],
            rows: &[],
        },
        FixtureTable {
            name: "pool_gameobject_template",
            columns: &[
                ("id", "INTEGER"),
                ("pool_entry", "INTEGER"),
                ("chance", "REAL"),
                ("flags", "INTEGER"),
                ("patch_min", "INTEGER"),
                ("patch_max", "INTEGER"),
            ],
            key: &["id"],
            rows: &[],
        },
        FixtureTable {
            name: "gameobject_display_info_addon",
            columns: &[
                ("display_id", "INTEGER"),
                ("min_x", "REAL"),
                ("min_y", "REAL"),
                ("min_z", "REAL"),
                ("max_x", "REAL"),
                ("max_y", "REAL"),
                ("max_z", "REAL"),
            ],
            key: &["display_id"],
            rows: &[],
        },
        FixtureTable {
            name: "gameobject_template",
            columns: template_columns,
            key: &["entry", "patch"],
            rows: &[
                &template(7, 0, 0, "Old door"),
                &template(7, 10, 0, "Door"),
                &template(8, 10, 25, "Fishing hole"),
                &template(1731, 10, 3, "Copper node"),
                &template(5090042, 10, 3, "Fixture mug"),
                &template(5090043, 10, 10, "Fixture goober"),
                &template(36727, 0, 18, "Summoning Portal"),
            ],
        },
        FixtureTable {
            name: "gameobject_requirement",
            columns: &[
                ("guid", "INTEGER"),
                ("reqType", "INTEGER"),
                ("reqGuid", "INTEGER"),
            ],
            key: &["guid"],
            rows: &[],
        },
        FixtureTable {
            name: "gameobject",
            columns: spawn_columns,
            key: &["guid"],
            rows: &[
                &spawn(1, 7, 1, 0, 10),
                &spawn(2, 7, 0, 0, 10),
                &spawn(3, 7, 1, 2, 10),
                &spawn(4, 7, 1, 0, 9),
                &spawn(5, 8, 1, 0, 10),
                &spawn(6, 1731, 1, 0, 10),
                &spawn(7, 7, 2, 0, 10),
                &spawn(5090040, 5090042, 0, 0, 10),
            ],
        },
    ])
    .unwrap()
}

fn gameobject_plan(source: &WorldSource) -> DumpPlan {
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "gameobjects",
        "--world-profile",
        "full-world",
    ]);
    build_vmangos_plan(source, &args).unwrap()
}

#[test]
fn use_requirements_include_disabled_placements_for_script_loads() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "CREATE TABLE creature (guid INTEGER PRIMARY KEY, id INTEGER, patch_min INTEGER, patch_max INTEGER);
         INSERT INTO creature VALUES (52161,10381,0,10);
         INSERT INTO gameobject_requirement VALUES (1,0,52161),(2,1,5),(3,1,2)",
    );
    assert_eq!(
        inserted_rows(&gameobject_plan(&source), "game_gameobject_requirement"),
        format!(
            "({},{}),({},{}),({},{})",
            go_guid(1),
            world_guid(10381, 52161),
            go_guid(2),
            go_guid(5),
            go_guid(3),
            go_guid(2)
        )
    );
}

#[test]
fn vmangos_gameobjects_select_versions_and_keep_disabled_spawns_hidden() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject_template SET data0=38,data1=1502 WHERE entry=1731;
         UPDATE gameobject_template SET data0=4,data1=17440,data2=2,data3=6 WHERE entry=8",
    );

    let plan = gameobject_plan(&source);
    let rows: Vec<_> = plan
        .placements
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .map(placement)
        .collect();
    assert_eq!(rows.len(), 7);
    let guid = |db_guid| i128::from(go_guid(db_guid));
    assert_eq!(rows[0], [guid(1), 7, 0, 0, 300, 300]);
    assert_eq!(rows[1], [guid(2), 7, 0, 1, 300, 300]);
    assert_eq!(rows[2], [guid(3), 7, 0, 0, 300, 300]);
    assert_eq!(
        inserted_rows(&plan, "game_gameobject_summoned_spawn"),
        format!("({},true)", go_guid(3))
    );
    assert_eq!(rows[3], [guid(5), 8, 0, 0, 300, 300]);
    assert_eq!(rows[4], [guid(6), 1731, 0, 0, 300, 300]);
    assert_eq!(rows[5], [guid(7), 7, 0, 2, 300, 300]);
    let sql = loaded_tuples(&plan);
    assert!(!sql.contains("Old door"));
    assert!(sql.contains("(8,25,1,'Fishing hole',4,17440,0,300,"));
    assert!(sql.contains("(5090043,10,1,'Fixture goober',0,0,0,0,0,0,1,0,0,0,0,0,0,0,0,0)"));
    assert!(sql.contains("(1731,3,1,'Copper node',0,1502,0,300,0,38,1,0,0,0,0,0,0,0,0,0)"));
    assert!(sql.contains("(5090042,3,1,'Fixture mug',0,5090042,0,300,0,0,1,40,40,0,0,0,0,0,0,0)"));
}

#[test]
fn gameobject_queries_keep_icons_and_signed_words_before_gameplay_packing() {
    let source = gameobject_source();
    edit_gameobject_source(&source,
        "UPDATE gameobject_template SET icon='Interact',faction=85,data3=1,data4=2,data5=4,data23=-1 WHERE entry=1731;
         UPDATE gameobject_template SET type=7,data1=3 WHERE entry=7");
    let plan = gameobject_plan(&source);
    let queries = plan
        .loads
        .iter()
        .find(|load| load.table == "game_gameobject_query")
        .unwrap();
    let query = |entry| {
        queries
            .rows
            .iter()
            .find(|row| row.get("entry") == Some(&Value::Int(entry)))
            .unwrap()
    };
    assert_eq!(
        query(1731).get("icon"),
        Some(&Value::Text("Interact".into()))
    );
    assert_eq!(query(1731).get("faction"), Some(&Value::Int(85)));
    let mut words = vec![0; 24];
    words[3..6].copy_from_slice(&[1, 2, 4]);
    words[23] = -1;
    assert_eq!(query(1731).get("data"), Some(&Value::I32s(words)));
    assert_eq!(query(7).get("data"), Some(&Value::I32s(vec![0; 24])));
    assert_eq!(query(7).get("icon"), Some(&Value::Text(String::new())));
}

#[test]
fn text_and_aura_generator_queries_keep_their_source_words() {
    let source = gameobject_source();
    edit_gameobject_source(&source,
        "UPDATE gameobject_template SET type=9,data0=21,data1=7,data2=3 WHERE entry=7;
         UPDATE gameobject_template SET type=30,data1=25,data2=42,data3=12,data4=43,data5=13,data6=1 WHERE entry=5090043");
    let plan = gameobject_plan(&source);
    let queries = plan
        .loads
        .iter()
        .find(|load| load.table == "game_gameobject_query")
        .unwrap();
    for (entry, expected) in [
        (7, &[21, 7, 3][..]),
        (5090043, &[0, 25, 42, 12, 43, 13, 1][..]),
    ] {
        let row = queries
            .rows
            .iter()
            .find(|row| row.get("entry") == Some(&Value::Int(entry)))
            .unwrap();
        let mut words = vec![0; 24];
        words[..expected.len()].copy_from_slice(expected);
        assert_eq!(row.get("data"), Some(&Value::I32s(words)));
    }
}

#[test]
fn silithyst_dust_bags_wait_for_the_collector_to_reveal_them() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject_template SET entry=181962,type=5 WHERE entry=5090043;
         UPDATE gameobject SET id=181962,guid=9496 WHERE guid=3",
    );
    let plan = gameobject_plan(&source);
    assert!(static_guids(&plan).contains(&go_guid(9496)));
    assert_eq!(
        inserted_rows(&plan, "game_gameobject_summoned_spawn"),
        format!("({},true)", go_guid(9496))
    );
}

#[test]
fn disabled_goobers_wait_for_load_and_negative_spawns_wait_for_summon() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject SET id=5090043 WHERE guid=3;
         UPDATE gameobject SET spawntimesecsmin=-300,spawntimesecsmax=-300 WHERE guid=1",
    );
    let plan = gameobject_plan(&source);
    assert!(static_guids(&plan).contains(&go_guid(3)));
    assert_eq!(
        inserted_rows(&plan, "game_gameobject_summoned_spawn"),
        format!("({},false),({},true)", go_guid(1), go_guid(3))
    );
}

#[test]
fn activation_keeps_fixed_point_time_separate_from_locks_and_goober_scripts() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject_template SET data0=1,data1=42,data2=65537 WHERE entry=7;
         UPDATE gameobject_template SET data2=77,data3=131072,data4=1,data5=1 WHERE entry=5090043",
    );
    let sql = loaded_tuples(&gameobject_plan(&source));
    assert!(sql.contains("(7,0,1,'Door',65537,8,0,0,0,42,"));
    assert!(sql.contains("(5090043,10,1,'Fixture goober',131072,7,0,0,0,0,"));
    assert!(sql.contains("(5090043,77,0,0,false,'',0,0,false,0)"));
}

#[test]
fn named_object_uses_keep_the_script_and_chest_trap_entry() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject_template SET script_name='go_warpwood_pod', data7=11 WHERE entry=5090042;
         UPDATE gameobject_template SET script_name='go_silithyste', data7=23 WHERE entry=5090043",
    );
    let rows = inserted_rows(&gameobject_plan(&source), "game_gameobject_script_start");
    assert!(rows.contains("(5090042,0,0,0,false,'go_warpwood_pod',11,0,false,0)"));
    assert!(rows.contains("(5090043,0,0,0,false,'go_silithyste',0,0,false,23)"));
}

#[test]
fn entry_callbacks_leave_reassigned_object_scripts_in_the_manifest() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject_template SET entry=176346, script_name='go_stratholme_postbox' WHERE entry=5090043;
         UPDATE gameobject_template SET entry=176348, script_name='go_stratholme_postbox' WHERE entry=36727;",
    );
    let plan = gameobject_plan(&source);
    let manifest: serde_json::Value =
        serde_json::from_str(&plan.world_source_manifest.unwrap()).unwrap();
    let finding = manifest["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["code"] == "gameobjects.script")
        .unwrap();
    assert_eq!(finding["occurrences"], 1);
}

#[test]
fn implemented_object_scripts_leave_only_unknown_names_in_the_manifest() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject_template SET script_name = CASE
        WHEN entry=7 AND patch=0 THEN 'go_herod_lever'
        WHEN entry=7 THEN 'go_door_lever_dm'
        WHEN entry=8 THEN 'go_unknown'
        WHEN entry=1731 THEN 'go_resonite_cask'
        WHEN entry=5090042 THEN 'go_shallow_grave'
        WHEN entry=5090043 THEN 'go_lards_picnic_basket'
        WHEN entry=36727 THEN 'go_inconspicuous_landmark' END",
    );
    let plan = gameobject_plan(&source);
    let manifest: serde_json::Value =
        serde_json::from_str(&plan.world_source_manifest.unwrap()).unwrap();
    let finding = manifest["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["code"] == "gameobjects.script")
        .unwrap();
    assert_eq!(finding["occurrences"], 1);
}

#[test]
fn linked_traps_use_the_column_for_each_source_type() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject_template SET type=1,data3=11 WHERE entry=7;
         UPDATE gameobject_template SET type=8,data2=12 WHERE entry=5090042;
         UPDATE gameobject_template SET data12=13 WHERE entry=5090043;
         UPDATE gameobject_template SET data7=14 WHERE entry=1731;
         UPDATE gameobject_template SET type=6,displayId=3071,data3=99,data4=1,data5=4 WHERE entry=36727",
    );
    let plan = gameobject_plan(&source);
    let rows = inserted_rows(&plan, "game_gameobject_script_start");
    assert!(rows.contains("(7,0,0,0,false,'',11,0,false,0)"));
    assert!(rows.contains("(5090042,0,0,0,false,'',12,0,false,0)"));
    assert!(rows.contains("(5090043,0,0,0,false,'',13,0,false,0)"));
    assert!(rows.contains("(1731,0,0,0,false,'',14,0,false,0)"));
    assert!(loaded_tuples(&plan).contains("(36727,6,3071,'Summoning Portal',1,4,"));
    assert!(inserted_rows(&plan, "game_gameobject_trap").contains("(36727,99,4)"));
}

#[test]
fn use_spells_keep_goober_events_and_spellcaster_charges_separate() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject_template SET data2=77,data10=123 WHERE entry=5090043;
         UPDATE gameobject_template SET type=22,data0=456,data1=3,data2=1,data10=999 WHERE entry=7",
    );
    let plan = gameobject_plan(&source);
    let rows = inserted_rows(&plan, "game_gameobject_script_start");
    assert!(rows.contains("(5090043,77,0,0,false,'',0,123,false,0)"));
    assert!(rows.contains("(7,0,0,0,false,'',0,0,true,0)"));
    assert!(loaded_tuples(&plan).contains("(7,22,1,'Door',456,3,"));
}

#[test]
fn capture_point_keeps_all_eight_event_slots_separate_from_other_uses() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject_template SET type=29,data4=10,data5=11,data6=12,data7=13,
         data8=14,data9=15,data10=16,data11=17 WHERE entry=7",
    );
    let plan = gameobject_plan(&source);
    assert_eq!(
        inserted_rows(&plan, "game_gameobject_capture_point"),
        "(7,10,11,12,13,14,15,16,17)"
    );
}

#[test]
fn camera_events_survive_with_and_without_a_cinematic() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject_template SET type=13,data0=42,data1=55,data2=90 WHERE entry=7;
         UPDATE gameobject_template SET type=13,data1=0,data2=91 WHERE entry=5090042",
    );
    let sql = loaded_tuples(&gameobject_plan(&source));
    assert!(sql.contains("(7,13,1,'Door',0,55,0,0,0,42,"));
    assert!(sql.contains("(7,90,0,0,false,'',0,0,false,0)"));
    assert!(sql.contains("(5090042,91,0,0,false,'',0,0,false,0)"));
}

#[test]
fn chest_level_and_mounted_permissions_use_type_specific_columns() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject_template SET data6=38,data9=35 WHERE entry=5090042;
         UPDATE gameobject_template SET data17=1 WHERE entry=5090043;
         UPDATE gameobject_template SET type=2,data8=1 WHERE entry=7;
         UPDATE gameobject_template SET type=22,data2=0,data3=1 WHERE entry=36727",
    );
    let sql = loaded_tuples(&gameobject_plan(&source));
    assert!(sql.contains("(5090042,38,0,35,false,'',0,0,false,0)"));
    for entry in [7, 36727, 5090043] {
        assert!(sql.contains(&format!("({entry},0,0,0,true,'',0,0,false,0)")));
    }
}

#[test]
fn auction_house_guard_post_and_mini_game_keep_their_query_fields() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject_template SET type=20,data0=42 WHERE entry=7;
         UPDATE gameobject_template SET type=21,data0=123,data1=4 WHERE entry=5090042;
         UPDATE gameobject_template SET type=27,data0=1 WHERE entry=5090043",
    );
    let sql = loaded_tuples(&gameobject_plan(&source));
    assert!(sql.contains("(7,20,1,'Door',42,0,"));
    assert!(sql.contains("(5090042,21,1,'Fixture mug',123,4,"));
    assert!(sql.contains("(5090043,27,1,'Fixture goober',1,0,"));
}

#[test]
fn chairs_keep_slots_and_size_and_default_invalid_heights_to_low() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject_template SET type=7,data0=5,data1=2,size=1.5 WHERE entry=7;
         UPDATE gameobject_template SET type=7,data0=1,data1=3 WHERE entry=5090042",
    );
    let sql = loaded_tuples(&gameobject_plan(&source));
    assert!(sql.contains("(7,7,1,'Door',5,2,0,0,0,0,1.5,"));
    assert!(sql.contains("(5090042,7,1,'Fixture mug',1,0,0,0,0,0,1,"));
}

fn chest_template_row(source: &WorldSource) -> String {
    let scope =
        WorldImportScope::canonical(WorldImportProfile::parse("full-world").unwrap()).unwrap();
    let spawns = collect_gameobject_spawns(source, &scope).unwrap();
    gameobject_template_rows(source, &spawns, &Default::default())
        .unwrap()
        .templates
        .iter()
        .map(Row::values_text)
        .find(|row| row.starts_with("(5090042,"))
        .unwrap()
}

fn edit_gameobject_source(source: &WorldSource, sql: &str) {
    let connection = source.fixture_connection();
    connection.pragma_update(None, "query_only", false).unwrap();
    connection.execute_batch(sql).unwrap();
    connection.pragma_update(None, "query_only", true).unwrap();
}

#[test]
fn templates_take_unscaled_local_bounds_by_display_id() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject_template SET size = 2, flags = 4 WHERE entry = 5090042;
         INSERT INTO gameobject_display_info_addon VALUES (1,-1.5,-2,-3,4,5,6.25)",
    );

    assert_eq!(
        chest_template_row(&source),
        "(5090042,3,1,'Fixture mug',0,5090042,0,300,0,0,2,40,40,4,-1.5,-2,-3,4,5,6.25)"
    );
}

#[test]
fn a_chest_template_takes_the_smallest_positive_spawn_time_of_its_entry() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "INSERT INTO gameobject (guid,id,map,position_x,position_y,position_z,orientation,rotation0,rotation1,rotation2,rotation3,state,spawn_flags,patch_min,patch_max,visibility_mod,spawntimesecsmin,spawntimesecsmax,animprogress)
         SELECT 5090041,id,map,position_x,position_y,position_z,orientation,rotation0,rotation1,rotation2,rotation3,state,spawn_flags,patch_min,patch_max,visibility_mod,120,120,animprogress FROM gameobject WHERE guid = 5090040;
         INSERT INTO gameobject (guid,id,map,position_x,position_y,position_z,orientation,rotation0,rotation1,rotation2,rotation3,state,spawn_flags,patch_min,patch_max,visibility_mod,spawntimesecsmin,spawntimesecsmax,animprogress)
         SELECT 5090039,id,map,position_x,position_y,position_z,orientation,rotation0,rotation1,rotation2,rotation3,state,spawn_flags,patch_min,patch_max,visibility_mod,-1,-1,animprogress FROM gameobject WHERE guid = 5090040",
    );

    assert_eq!(
        chest_template_row(&source),
        "(5090042,3,1,'Fixture mug',0,5090042,0,120,0,0,1,40,40,0,0,0,0,0,0,0)"
    );
}

/// A placement row's guid, template, map, state and respawn range.
fn placement(row: &Row) -> [i128; 6] {
    [
        "guid",
        "template_entry",
        "map_id",
        "state",
        "respawn_min_secs",
        "respawn_max_secs",
    ]
    .map(|column| match row.get(column) {
        Some(Value::Int(n)) => *n,
        other => panic!("{column} holds {other:?}"),
    })
}

fn respawn_range(source: &WorldSource, db_guid: u32) -> [i128; 2] {
    let scope =
        WorldImportScope::canonical(WorldImportProfile::parse("full-world").unwrap()).unwrap();
    let row = collect_gameobject_spawns(source, &scope)
        .unwrap()
        .placements
        .iter()
        .map(|placement| placement.load_row())
        .map(|row| placement(&row))
        .find(|row| row[0] == i128::from(go_guid(db_guid)))
        .unwrap();
    [row[4], row[5]]
}

#[test]
fn each_chest_spawn_carries_its_own_respawn_range() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "INSERT INTO gameobject (guid,id,map,position_x,position_y,position_z,orientation,rotation0,rotation1,rotation2,rotation3,state,spawn_flags,patch_min,patch_max,visibility_mod,spawntimesecsmin,spawntimesecsmax,animprogress)
         SELECT 5090041,id,map,position_x,position_y,position_z,orientation,rotation0,rotation1,rotation2,rotation3,state,spawn_flags,patch_min,patch_max,visibility_mod,120,600,animprogress FROM gameobject WHERE guid = 5090040;
         INSERT INTO gameobject (guid,id,map,position_x,position_y,position_z,orientation,rotation0,rotation1,rotation2,rotation3,state,spawn_flags,patch_min,patch_max,visibility_mod,spawntimesecsmin,spawntimesecsmax,animprogress)
         SELECT 5090039,id,map,position_x,position_y,position_z,orientation,rotation0,rotation1,rotation2,rotation3,state,spawn_flags,patch_min,patch_max,visibility_mod,-1,-1,animprogress FROM gameobject WHERE guid = 5090040",
    );

    assert_eq!(respawn_range(&source, 5090040), [300, 300]);
    assert_eq!(respawn_range(&source, 5090041), [120, 600]);
    assert_eq!(
        respawn_range(&source, 5090039),
        [0, 0],
        "a summoned spawn has no range of its own"
    );
}

#[test]
fn a_spawn_respawn_range_keeps_its_maximum_at_or_above_its_minimum() {
    assert_eq!(spawn_respawn_range(300, 300), (300, 300));
    assert_eq!(spawn_respawn_range(600, 120), (600, 600));
    assert_eq!(spawn_respawn_range(0, 900), (0, 900));
    assert_eq!(spawn_respawn_range(0, 0), (0, 0));
    assert_eq!(spawn_respawn_range(-300, 300), (0, 0));
    assert_eq!(
        spawn_respawn_range(1, i64::from(u32::MAX) + 1),
        (1, u32::MAX)
    );
}

#[test]
fn a_chest_template_with_no_positive_spawn_time_never_respawns() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject SET spawntimesecsmin = -1, spawntimesecsmax = -1 WHERE guid = 5090040",
    );

    assert_eq!(
        chest_template_row(&source),
        "(5090042,3,1,'Fixture mug',0,5090042,0,0,0,0,1,40,40,0,0,0,0,0,0,0)"
    );
}

#[test]
fn a_summoning_ritual_template_imports_its_participants_spells_and_grouping() {
    let plan = gameobject_plan(&gameobject_source());
    assert!(inserted_rows(&plan, "game_gameobject_template")
        .contains("(36727,18,1,'Summoning Portal',0,0,0,0,0,0,1,0,0,0,0,0,0,0,0,0)"));
    assert_eq!(
        crate::load::loaded_text(&plan.loads, "game_gameobject_ritual"),
        ["entry=36727,required_participants=3,spell_id=7720,anim_spell_id=698,persistent=false,casters_grouped=true"]
    );
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn imported_open_chest_can_be_looted() {
    let plan = gameobject_plan(&gameobject_source());
    let mut shard = standalone_support::Standalone::start("vmangos-open-chest");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_teleport", &["1", "0", "0", "0", "0", "0"]);
    crate::load::load_into(&shard, &plan.loads);
    crate::load::load_into(&shard, plan.placements.as_slice());
    shard.assert_sql("INSERT INTO game_gameobject_loot (id,loot_id,item_entry,chance_bp,count,group_id,quest_only,min_count) VALUES (5090040,5090042,25,10000,1,0,false,0)");
    let guid = go_guid(5090040).to_string();
    shard.assert_call(
        "gw_use_gameobject",
        &[&standalone_support::actor("1"), &guid],
    );
    let loot = shard.query_rows(&format!(
        "SELECT item_entry,count FROM game_corpse_loot WHERE corpse_guid = {guid}"
    ));
    assert_eq!(loot.len(), 1);
    assert_eq!(loot[0]["item_entry"], "25");
    assert_eq!(loot[0]["count"], "1");
}

#[test]
fn malformed_gameobject_numbers_do_not_create_an_unusable_spawn() {
    for (sql, column) in [
        (
            "UPDATE gameobject_template SET displayId = 4294967296 WHERE entry = 5090042",
            "displayId",
        ),
        (
            "UPDATE gameobject_template SET data23 = 4294967296 WHERE entry = 1731",
            "data23",
        ),
        (
            "UPDATE gameobject SET guid = -1 WHERE guid = 5090040",
            "guid",
        ),
    ] {
        let source = gameobject_source();
        let connection = source.fixture_connection();
        connection.pragma_update(None, "query_only", false).unwrap();
        connection.execute_batch(sql).unwrap();
        connection.pragma_update(None, "query_only", true).unwrap();
        let scope =
            WorldImportScope::canonical(WorldImportProfile::parse("full-world").unwrap()).unwrap();
        let error = collect_gameobject_spawns(&source, &scope).err().unwrap();
        assert!(error.to_string().contains(column), "{error}");
    }
}

const POOLED_CHESTS: [u32; 6] = [
    5_090_050, 5_090_051, 5_090_052, 5_090_053, 5_090_054, 5_090_055,
];

/// Copies of the fixture chest at x = its guid, with a respawn range and a rotation of their own.
fn pooled_chest_source(pool_sql: &str) -> WorldSource {
    let source = gameobject_source();
    let copies = POOLED_CHESTS
        .iter()
        .map(|guid| {
            format!(
                "INSERT INTO gameobject (guid,id,map,position_x,position_y,position_z,orientation,rotation0,rotation1,rotation2,rotation3,state,spawn_flags,patch_min,patch_max,visibility_mod,spawntimesecsmin,spawntimesecsmax,animprogress)
                 SELECT {guid},id,map,{guid},position_y,position_z,orientation,rotation0,rotation1,rotation2,0.5,state,spawn_flags,patch_min,patch_max,visibility_mod,120,600,animprogress FROM gameobject WHERE guid = 5090040"
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    edit_gameobject_source(&source, &format!("{copies};{pool_sql}"));
    source
}

fn pool_member_row(guid: u32, pool: u32, weight: u32) -> String {
    format!(
        "({},{pool},5090042,0,{guid},0,0,0,{weight},0,0,0,0.5,120,600,100)",
        (1u64 << 40) | u64::from(guid)
    )
}

/// The rows the plan loads into `table`, as one SQL `VALUES` list renders them.
fn inserted_rows(plan: &DumpPlan, table: &str) -> String {
    plan.loads
        .iter()
        .filter(|load| load.table == table)
        .flat_map(|load| load.rows.iter().map(Row::values_text))
        .collect::<Vec<_>>()
        .join(",")
}

/// Every row the plan loads, as SQL `VALUES` tuples.
fn loaded_tuples(plan: &DumpPlan) -> String {
    plan.loads
        .iter()
        .flat_map(|load| load.rows.iter().map(Row::values_text))
        .collect::<Vec<_>>()
        .join(",")
}

fn static_guids(plan: &DumpPlan) -> Vec<u64> {
    plan.placements
        .iter()
        .flat_map(|load| &load.rows)
        .map(|row| u64::try_from(placement(row)[0]).unwrap())
        .collect()
}

#[test]
fn a_limit_one_pool_gives_chanced_members_their_share_and_splits_the_rest_equally() {
    assert_eq!(
        gameobject_pools::pool_weights(1, &[6_000, 0, 0]),
        [12_000, 4_000, 4_000],
        "60 percent, then 20 and 20"
    );
    assert_eq!(gameobject_pools::pool_weights(1, &[10_000, 0]), [10_000, 0]);
    assert_eq!(gameobject_pools::pool_weights(1, &[0, 0, 0]), [1, 1, 1]);
}

#[test]
fn chances_past_a_whole_roll_leave_the_later_member_only_what_remains() {
    assert_eq!(
        gameobject_pools::pool_weights(1, &[9_500, 9_500]),
        [9_500, 500]
    );
}

#[test]
fn a_pool_with_a_limit_above_one_ignores_chances() {
    assert_eq!(gameobject_pools::pool_weights(2, &[6_000, 0]), [1, 1]);
    assert_eq!(
        gameobject_pools::pool_weights(3, &[2_500, 2_500, 0]),
        [1, 1, 1]
    );
}

#[test]
fn static_and_pooled_spawns_keep_their_own_animation_progress() {
    let source = pooled_chest_source(
        "INSERT INTO pool_template VALUES (900,1,0,0,10);
         INSERT INTO pool_gameobject VALUES (5090050,900,0,0,0,10);
         UPDATE gameobject SET animprogress = 0 WHERE guid = 5090040;
         UPDATE gameobject SET animprogress = 321 WHERE guid = 5090050",
    );
    let plan = gameobject_plan(&source);
    let chest = plan
        .placements
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .find(|row| placement(row)[0] == i128::from(go_guid(5_090_040)))
        .unwrap();
    assert!(matches!(
        chest.get("animation_progress"),
        Some(Value::Int(0))
    ));
    let members = plan
        .loads
        .iter()
        .find(|load| load.table == "game_gameobject_pool_member")
        .unwrap();
    assert!(matches!(
        members.rows[0].get("animation_progress"),
        Some(Value::Int(321))
    ));
    assert!(!plan
        .world_source_manifest
        .unwrap()
        .contains("gameobjects.animation"));
}

#[test]
fn pooled_placements_import_as_pool_members_instead_of_static_spawns() {
    let source = pooled_chest_source(
        "INSERT INTO pool_template VALUES (900,1,0,0,10);
         INSERT INTO pool_gameobject VALUES (5090050,900,60,0,0,10),(5090051,900,0,0,0,10),(5090052,900,0,0,0,10)",
    );
    edit_gameobject_source(
        &source,
        "CREATE TABLE gameobject_scripts (id INTEGER);
        INSERT INTO gameobject_scripts VALUES (5090050),(5090050),(5090040),(99999999)",
    );
    let scope =
        WorldImportScope::canonical(WorldImportProfile::parse("full-world").unwrap()).unwrap();
    let spawns = collect_gameobject_spawns(&source, &scope).unwrap();
    let mut roots = gameobject_script_roots(&source, &spawns).unwrap();
    roots.sort_unstable();
    assert_eq!(
        roots,
        [
            (ScriptTable::GameObject, 5_090_040),
            (ScriptTable::GameObject, 5_090_050)
        ]
    );
    let plan = gameobject_plan(&source);

    assert_eq!(
        inserted_rows(&plan, "game_gameobject_pool"),
        "(900,1,false)"
    );
    assert_eq!(
        inserted_rows(&plan, "game_gameobject_pool_member"),
        [
            pool_member_row(5_090_050, 900, 12_000),
            pool_member_row(5_090_051, 900, 4_000),
            pool_member_row(5_090_052, 900, 4_000),
        ]
        .join(",")
    );
    assert_eq!(
        inserted_rows(&plan, "game_gameobject_pool_link"),
        "(900,0,0,0,0,0)"
    );
    let statics = static_guids(&plan);
    assert!(statics.contains(&go_guid(5_090_040)));
    for guid in [5_090_050, 5_090_051, 5_090_052] {
        assert!(
            !statics.contains(&go_guid(guid)),
            "pooled {guid} is no static spawn"
        );
    }
    assert!(
        statics.contains(&go_guid(5_090_053)),
        "an unpooled copy stays static"
    );
    assert_eq!(plan.pool_roll_batches, ["900"]);
}

#[test]
fn a_top_level_pool_whose_chances_miss_a_whole_roll_never_spawns() {
    let source = pooled_chest_source(
        "INSERT INTO pool_template VALUES (940,1,0,0,10);
         INSERT INTO pool_gameobject VALUES (5090050,940,60,0,0,10),(5090051,940,30,0,0,10)",
    );
    let plan = gameobject_plan(&source);

    assert_eq!(inserted_rows(&plan, "game_gameobject_pool_member"), "");
    assert!(plan.pool_roll_batches.is_empty());
    let statics = static_guids(&plan);
    assert!(!statics.contains(&go_guid(5_090_050)));
    assert!(!statics.contains(&go_guid(5_090_051)));
}

#[test]
fn a_slice_of_only_pooled_placements_still_sends_the_batch_that_clears_old_objects() {
    let source = pooled_chest_source(
        "DELETE FROM gameobject WHERE id != 5090042;
         INSERT INTO pool_template VALUES (930,2,0,0,10);
         INSERT INTO pool_gameobject_template VALUES (5090042,930,0,0,0,10)",
    );
    let plan = gameobject_plan(&source);

    assert!(plan.placements.unwrap().rows.is_empty());
}

#[test]
fn a_pooled_placement_that_does_not_start_ready_is_refused() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "INSERT INTO pool_template VALUES (950,1,0,0,10);
         INSERT INTO pool_gameobject VALUES (2,950,0,0,0,10)",
    );
    let args = crate::cli::world_import_args([
        "--dump",
        "fixture.sqlite",
        "--family",
        "gameobjects",
        "--world-profile",
        "full-world",
    ]);

    let error = build_vmangos_plan(&source, &args).err().unwrap();

    assert!(error.to_string().contains("gameobject 2"), "{error}");
}

#[test]
fn pool_rolls_are_grouped_so_one_call_brings_up_at_most_250_objects() {
    assert_eq!(
        gameobject_pools::group_rolls([(1, 100), (2, 100), (3, 100), (4, 300), (5, 10)]),
        ["1;2", "3", "4", "5"]
    );
}

#[test]
fn a_nested_pool_imports_its_child_pools_with_their_weights_and_the_roots_map() {
    let source = pooled_chest_source(
        "INSERT INTO pool_template VALUES (910,1,0,0,10),(911,1,0,0,10),(912,2,0,0,10);
         INSERT INTO pool_pool VALUES (911,910,30,0),(912,910,0,0);
         INSERT INTO pool_gameobject VALUES (5090053,911,0,0,0,10),(5090054,912,0,0,0,10),(5090055,912,0,0,0,10)",
    );
    let plan = gameobject_plan(&source);

    assert_eq!(
        inserted_rows(&plan, "game_gameobject_pool"),
        "(910,1,false),(911,1,false),(912,2,false)"
    );
    assert_eq!(
        inserted_rows(&plan, "game_gameobject_pool_link"),
        "(910,0,0,0,0,0),(911,910,3000,0,3000,0),(912,910,7000,0,0,0)"
    );
    assert_eq!(
        inserted_rows(&plan, "game_gameobject_pool_member"),
        [
            pool_member_row(5_090_053, 911, 1),
            pool_member_row(5_090_054, 912, 1),
            pool_member_row(5_090_055, 912, 1),
        ]
        .join(",")
    );
}

#[test]
fn nested_pools_keep_empty_children_and_unclaimed_chance() {
    let source = pooled_chest_source(
        "INSERT INTO pool_template VALUES (910,1,0,0,10),(911,1,0,0,10),(912,2,0,0,10);
         INSERT INTO pool_pool VALUES (911,910,30,0),(912,910,0,0);
         INSERT INTO pool_gameobject VALUES (5090053,911,80,0,0,10)",
    );
    let plan = gameobject_plan(&source);
    assert_eq!(
        inserted_rows(&plan, "game_gameobject_pool_link"),
        "(910,0,0,0,0,0),(911,910,3000,0,3000,2000),(912,910,7000,0,0,0)"
    );
}

#[test]
fn a_placement_under_a_mother_pool_without_a_template_never_spawns() {
    let source = pooled_chest_source(
        "INSERT INTO pool_template VALUES (920,1,0,0,10);
         INSERT INTO pool_pool VALUES (920,921,0,0);
         INSERT INTO pool_gameobject VALUES (5090050,920,0,0,0,10)",
    );
    let plan = gameobject_plan(&source);

    assert_eq!(inserted_rows(&plan, "game_gameobject_pool_member"), "");
    assert!(!static_guids(&plan).contains(&go_guid(5_090_050)));
}

#[test]
fn a_template_pool_takes_every_placement_of_its_entry() {
    let source = pooled_chest_source(
        "INSERT INTO pool_template VALUES (930,2,0,0,10);
         INSERT INTO pool_gameobject_template VALUES (5090042,930,0,0,0,10)",
    );
    let plan = gameobject_plan(&source);

    let members = inserted_rows(&plan, "game_gameobject_pool_member");
    assert_eq!(members.matches("),(").count() + 1, 1 + POOLED_CHESTS.len());
    let statics = static_guids(&plan);
    assert!(!statics.contains(&go_guid(5_090_040)));
    assert!(statics.contains(&go_guid(1)), "the door is in no pool");
}

#[test]
fn a_gameobject_reimport_reloads_each_pool_table_and_a_rerun_plans_the_same_rows() {
    let source = pooled_chest_source(
        "INSERT INTO pool_template VALUES (900,1,0,0,10);
         INSERT INTO pool_gameobject VALUES (5090050,900,0,0,0,10)",
    );
    let plan = gameobject_plan(&source);

    let tables: Vec<_> = plan
        .loads
        .iter()
        .map(|load| (load.family, load.table))
        .filter(|(_, table)| table.starts_with("game_gameobject_pool"))
        .collect();
    assert_eq!(
        tables,
        [
            ("gameobjects", "game_gameobject_pool"),
            ("gameobjects", "game_gameobject_pool_member"),
            ("gameobjects", "game_gameobject_pool_link"),
        ]
    );
    assert_eq!(
        gameobject_plan(&source).loads,
        plan.loads,
        "a re-run plans the same rows"
    );
}

/// One load of every table the `gameobjects` family builds from its fixtures, nested pools, a
/// trap and a meeting stone included.
pub(crate) fn sample_loads() -> Vec<TableLoad> {
    let source = pooled_chest_source(
        "INSERT INTO pool_template VALUES (910,1,0,0,10),(911,1,0,0,10),(912,2,0,0,10);
         INSERT INTO pool_pool VALUES (911,910,30,0),(912,910,0,0);
         INSERT INTO pool_gameobject VALUES (5090053,911,0,0,0,10),(5090054,912,0,0,0,10),(5090055,912,0,0,0,10)",
    );
    edit_gameobject_source(
        &source,
        "INSERT INTO gameobject_template (entry,patch,type,displayId,name,data0,data1,data2,data3,data5,data6,size,script_name,mingold,maxgold)
         VALUES (5090060,0,6,1,'Fixture trap',0,0,0,1234,5,0,1,'',0,0),
                (5090061,0,23,1,'Fixture stone',15,25,1581,0,0,0,1,'',0,0),
                (5090063,0,29,1,'Fixture capture point',0,0,0,0,42,0,1,'',0,0),
                (5090062,0,10,1,'Fixture goober',0,0,77,0,0,0,1,'',0,0);
         INSERT INTO gameobject (guid,id,map,position_x,position_y,position_z,orientation,rotation0,rotation1,rotation2,rotation3,state,spawn_flags,patch_min,patch_max,visibility_mod,spawntimesecsmin,spawntimesecsmax,animprogress)
         VALUES (5090060,5090060,0,0,0,0,0,0,0,0,0,1,0,0,10,0,300,300,100),
                (5090061,5090061,0,0,0,0,0,0,0,0,0,1,0,0,10,0,300,300,100),
                (5090062,5090062,0,0,0,0,0,0,0,0,0,1,0,0,10,0,-60,-60,100)",
    );
    edit_gameobject_source(
        &source,
        "INSERT INTO gameobject_requirement VALUES (5090060,1,5090061);
         UPDATE gameobject SET visibility_mod=350 WHERE guid=5090060;
        UPDATE gameobject_template SET data9=1, faction=14 WHERE entry=5090060",
    );
    let plan = gameobject_plan(&source);
    plan.loads.into_iter().chain(plan.placements).collect()
}

#[test]
fn plaguewood_banner_retains_its_capture_radius() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject_template SET entry=182098,type=29,data0=47 WHERE entry=7;
         UPDATE gameobject SET id=182098 WHERE id=7",
    );
    let plan = gameobject_plan(&source);
    assert!(inserted_rows(&plan, "game_gameobject_template").contains("(182098,29,1,'Door',47,0,"));
}

#[test]
fn visibility_rules_use_the_types_server_only_word_and_the_traps_faction() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject_template SET type=5,data2=1 WHERE entry=7;
         UPDATE gameobject_template SET type=6,data8=1 WHERE entry=8;
         UPDATE gameobject_template SET type=8,data3=1 WHERE entry=1731;
         UPDATE gameobject_template SET type=30,data6=1 WHERE entry=5090042;
         UPDATE gameobject_template SET type=6,data9=1,faction=85 WHERE entry=5090043;
         UPDATE gameobject_template SET data9=1 WHERE entry=36727",
    );
    assert_eq!(
        inserted_rows(&gameobject_plan(&source), "game_gameobject_visibility"),
        "(7,true,0),(8,true,0),(1731,true,0),(5090042,true,0),(5090043,false,85)"
    );
}

#[test]
fn visibility_distance_follows_each_static_or_pooled_placement() {
    let source = pooled_chest_source(
        "INSERT INTO pool_template VALUES (900,1,0,0,10);
         INSERT INTO pool_gameobject VALUES (5090050,900,0,0,0,10);
         UPDATE gameobject SET visibility_mod=150 WHERE guid IN (3,5090040);
         UPDATE gameobject SET visibility_mod=350 WHERE guid=5090050",
    );
    let plan = gameobject_plan(&source);
    assert_eq!(
        inserted_rows(&plan, "game_gameobject_sight"),
        format!(
            "({},0,150),({},0,150),({},0,350)",
            go_guid(3),
            go_guid(5_090_040),
            gameobject_pools::point_guid(5_090_050)
        )
    );
    assert!(!plan
        .world_source_manifest
        .unwrap()
        .contains("gameobjects.visibility"));
}

#[test]
fn active_fishing_schools_can_start_in_a_script_world_pool() {
    let source = pooled_chest_source(
        "INSERT INTO pool_template VALUES (900,1,0,0,10);
         INSERT INTO pool_gameobject VALUES (5090050,900,0,0,0,10);
         UPDATE gameobject_template SET type=25 WHERE entry=5090042;
         UPDATE gameobject SET state=0 WHERE guid=5090050",
    );
    let plan = gameobject_plan(&source);
    assert!(plan
        .loads
        .iter()
        .any(|load| load.table == "game_gameobject_pool_member" && load.rows.len() == 1));
}

#[test]
fn named_lifecycle_scripts_do_not_count_as_unsupported() {
    let source = gameobject_source();
    for name in [
        "go_unforged_seal",
        "go_forged_seal",
        "go_putrid_shroom",
        "go_containment_coffer",
        "go_firework_rocket",
        "go_lunar_festival_firecracker",
        "go_bay_of_storms",
        "go_bells",
        "go_transpolyporter",
        "go_arathi_cannon_fire",
        "scourge_invasion_go_necropolis",
        "go_cheer_speaker",
        "go_elemental_invasion_rift_air",
    ] {
        edit_gameobject_source(
            &source,
            &format!("UPDATE gameobject_template SET script_name='{name}'"),
        );
        assert!(
            !gameobject_plan(&source)
                .world_source_manifest
                .unwrap()
                .contains("gameobjects.script"),
            "{name}"
        );
    }
}

#[test]
fn static_and_pooled_objects_retain_active_and_respawn_flags() {
    let source = pooled_chest_source(
        "INSERT INTO pool_template VALUES (900,1,0,0,10);
         INSERT INTO pool_gameobject VALUES (5090050,900,0,0,0,10);
         UPDATE gameobject SET spawn_flags=1 WHERE guid=1;
         UPDATE gameobject SET spawn_flags=12 WHERE guid=5090050",
    );
    let plan = gameobject_plan(&source);
    let first = &plan.placements.as_ref().unwrap().rows[0];
    assert_eq!(first.get("spawn_flags"), Some(&Value::Int(1)));
    let members = plan
        .loads
        .iter()
        .find(|l| l.table == "game_gameobject_pool_member")
        .unwrap();
    assert_eq!(members.rows[0].get("spawn_flags"), Some(&Value::Int(12)));
    assert!(!plan
        .world_source_manifest
        .unwrap()
        .contains("gameobjects.spawn-flags"));
}

#[test]
fn questgiver_opening_keeps_the_data_zero_lock() {
    let source = gameobject_source();
    edit_gameobject_source(
        &source,
        "UPDATE gameobject_template SET type=2,data0=42 WHERE entry=7",
    );
    assert!(loaded_tuples(&gameobject_plan(&source)).contains("(7,2,1,'Door',0,0,0,0,0,42,"));
}
