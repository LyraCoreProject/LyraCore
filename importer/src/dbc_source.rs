use super::*;
use crate::dump::TableRows;
use crate::load::Row;

enum Kind {
    AreaScript(std::collections::BTreeSet<u32>),
    Unsigned,
    Signed,
    Float,
    Text,
}

fn translated(
    source: &(impl TableRows + ?Sized),
    table: &str,
    destination: &'static str,
    fields: &[(&'static str, &str, Kind)],
) -> Result<TableLoad> {
    let mut rows = Vec::new();
    for row in source.rows(table)?.iter() {
        let mut named = Row::new();
        for &(column, name, ref kind) in fields {
            named = match kind {
                Kind::AreaScript(rejected) => {
                    let id = row.number::<u32>(name)?;
                    named.with(column, if rejected.contains(&id) { 0 } else { id })
                }
                Kind::Unsigned => named.with(column, row.number::<u32>(name)?),
                Kind::Signed => named.with(column, row.number::<i32>(name)?),
                Kind::Float => named.with(column, finite(row, name)?),
                Kind::Text => named.with(column, row.text(name)?),
            };
        }
        rows.push(named);
    }
    Ok(catalogue(destination, rows))
}

fn finite(row: &crate::world_source::Row, name: &str) -> Result<f32> {
    let value: f32 = row.number(name)?;
    anyhow::ensure!(value.is_finite(), "{name}: non-finite catalogue coordinate");
    Ok(value)
}

pub(super) fn faction(source: &(impl TableRows + ?Sized)) -> Result<TableLoad> {
    use Kind::*;
    translated(
        source,
        "faction",
        "game_faction",
        &[
            ("faction_id", "id", Unsigned),
            ("reputation_index", "reputation_list_id", Signed),
            ("base_standing", "base_rep_value1", Signed),
            ("base_standing_2", "base_rep_value2", Signed),
            ("base_standing_3", "base_rep_value3", Signed),
            ("base_standing_4", "base_rep_value4", Signed),
            ("base_race_mask_1", "base_rep_race_mask1", Unsigned),
            ("base_race_mask_2", "base_rep_race_mask2", Unsigned),
            ("base_race_mask_3", "base_rep_race_mask3", Unsigned),
            ("base_race_mask_4", "base_rep_race_mask4", Unsigned),
            ("base_class_mask_1", "base_rep_class_mask1", Unsigned),
            ("base_class_mask_2", "base_rep_class_mask2", Unsigned),
            ("base_class_mask_3", "base_rep_class_mask3", Unsigned),
            ("base_class_mask_4", "base_rep_class_mask4", Unsigned),
            ("reputation_flags_1", "reputation_flags1", Unsigned),
            ("reputation_flags_2", "reputation_flags2", Unsigned),
            ("reputation_flags_3", "reputation_flags3", Unsigned),
            ("reputation_flags_4", "reputation_flags4", Unsigned),
        ],
    )
}

pub(super) fn faction_template(source: &(impl TableRows + ?Sized)) -> Result<TableLoad> {
    use Kind::*;
    translated(
        source,
        "faction_template",
        "game_faction_template",
        &[
            ("id", "id", Unsigned),
            ("faction", "faction_id", Unsigned),
            ("faction_group", "our_mask", Unsigned),
            ("friend_group", "friendly_mask", Unsigned),
            ("enemy_group", "hostile_mask", Unsigned),
            ("enemy_0", "enemy_faction1", Unsigned),
            ("enemy_1", "enemy_faction2", Unsigned),
            ("enemy_2", "enemy_faction3", Unsigned),
            ("enemy_3", "enemy_faction4", Unsigned),
            ("friend_0", "friend_faction1", Unsigned),
            ("friend_1", "friend_faction2", Unsigned),
            ("friend_2", "friend_faction3", Unsigned),
            ("friend_3", "friend_faction4", Unsigned),
            ("flags", "faction_flags", Unsigned),
        ],
    )
}

pub(super) fn area(source: &(impl TableRows + ?Sized)) -> Result<TableLoad> {
    use Kind::*;
    translated(
        source,
        "area_template",
        "game_area",
        &[
            ("id", "entry", Unsigned),
            ("map_id", "map_id", Unsigned),
            ("parent_area_id", "zone_id", Unsigned),
            ("area_bit", "explore_flag", Unsigned),
            ("flags", "flags", Unsigned),
            ("exploration_level", "area_level", Signed),
            ("faction_group", "team", Unsigned),
            ("name", "name", Text),
        ],
    )
}

pub(super) fn area_trigger(source: &(impl TableRows + ?Sized)) -> Result<TableLoad> {
    use Kind::*;
    for row in source.rows("areatrigger_template")?.iter() {
        for field in ["radius", "box_x", "box_y", "box_z"] {
            anyhow::ensure!(
                finite(row, field)? >= 0.0,
                "areatrigger_template {}: negative {field}",
                row.number::<u32>("id")?
            );
        }
    }
    translated(
        source,
        "areatrigger_template",
        "game_area_trigger",
        &[
            ("id", "id", Unsigned),
            ("map_id", "map_id", Unsigned),
            ("x", "x", Float),
            ("y", "y", Float),
            ("z", "z", Float),
            ("radius", "radius", Float),
            ("box_length", "box_x", Float),
            ("box_width", "box_y", Float),
            ("box_height", "box_z", Float),
            ("box_yaw", "box_orientation", Float),
            ("cooldown", "cooldown", Unsigned),
            ("condition_id", "condition_id", Unsigned),
            (
                "script_id",
                "script_id",
                AreaScript(source.skipped_ids("areatrigger_scripts")?),
            ),
            ("script_name", "script_name", Text),
        ],
    )
}

/// vmangos `GetWorldSafeLocFacing`: WorldSafeLocs.dbc has no orientation.
pub(super) fn safe_loc_facings(source: &(impl TableRows + ?Sized)) -> Result<BTreeMap<u32, f32>> {
    let mut facings = BTreeMap::new();
    for row in source.rows("world_safe_locs_facing")?.iter() {
        facings.insert(row.number::<u32>("id")?, finite(row, "orientation")?);
    }
    Ok(facings)
}

pub(super) fn skill_ability(source: &(impl TableRows + ?Sized)) -> Result<TableLoad> {
    use Kind::*;
    translated(
        source,
        "skill_line_ability",
        "game_skill_ability",
        &[
            ("id", "id", Unsigned),
            ("spell_id", "spell_id", Unsigned),
            ("skill_line", "skill_id", Unsigned),
            ("race_mask", "race_mask", Unsigned),
            ("class_mask", "class_mask", Unsigned),
            ("min_skill", "req_skill_value", Signed),
            ("acquire_method", "learn_on_get_skill", Signed),
            ("gray", "max_value", Signed),
            ("green", "min_value", Signed),
            ("training_points", "req_train_points", Unsigned),
        ],
    )
}

pub(super) fn taxi_nodes(source: &(impl TableRows + ?Sized)) -> Result<DbcTaxiNodes> {
    use wow_dbc::vanilla_tables::map::MapKey;
    use wow_dbc::vanilla_tables::taxi_nodes::{TaxiNodesKey, TaxiNodesRow};
    let mut rows = Vec::new();
    for row in source.rows("taxi_nodes")?.iter() {
        rows.push(TaxiNodesRow {
            id: TaxiNodesKey::new(row.number("id")?),
            map: MapKey::new(row.number("map_id")?),
            location_x: finite(row, "x")?,
            location_y: finite(row, "y")?,
            location_z: finite(row, "z")?,
            name: wow_dbc::LocalizedString {
                en_gb: row.text("name")?.into(),
                ..Default::default()
            },
            mount_creature_display_info: [
                row.number("mount_creature_id1")?,
                row.number("mount_creature_id2")?,
            ],
        });
    }
    Ok(DbcTaxiNodes { rows })
}

pub(crate) fn findings(source: &impl TableRows) -> Result<serde_json::Value> {
    let mut findings = Vec::new();
    for (table, key, code) in [
        ("areatrigger_template", "id", "dbc.trigger-script-name"),
        ("map_template", "entry", "dbc.map-script-name"),
    ] {
        let mut ids = Vec::new();
        for row in source.rows(table)?.iter() {
            let Some(name) = row
                .optional_text("script_name")?
                .filter(|name| !name.is_empty())
            else {
                continue;
            };
            let id = row.number::<u32>(key)?;
            let registered = if table == "map_template" {
                lyracore_shared::map_scripts::bound(id, name)
            } else {
                lyracore_shared::map_scripts::trigger_handler(name, id) != 0
            };
            if !registered {
                ids.push(id);
            }
        }
        if ids.is_empty() {
            continue;
        }
        findings.push(serde_json::json!({"code":code,"classification":"unsupported","occurrences":ids.len(),"source_ids":ids}));
    }
    Ok(
        serde_json::json!({"format_version":1,"source":"vmangos","family":"dbc","patch":crate::source_selection::PATCH,"client_build":crate::source_selection::CLIENT_BUILD,"findings":findings}),
    )
}

pub(crate) fn world_plan(
    source: &impl TableRows,
    data_dir: &str,
) -> Result<crate::world_import::DumpPlan> {
    let mut chain = open_chain(Path::new(data_dir))?;
    let mut loads = vec![
        faction(source)?,
        faction_template(source)?,
        area(source)?,
        area_trigger(source)?,
        skill_ability(source)?,
        crate::map_catalogue::catalogue(source, &read_table(&mut chain)?)?,
    ];
    let nodes = taxi_nodes(source)?;
    let paths = read_table(&mut chain)?;
    let points = read_table(&mut chain)?;
    let displays: CreatureDisplayInfo = read_table(&mut chain)?;
    let taxi = taxi_catalogue(
        &nodes,
        &paths,
        &points,
        source,
        &displays.rows().iter().map(|r| r.id.id).collect(),
    )?;
    for warning in taxi.warnings {
        eprintln!("{warning}");
    }
    loads.extend(
        taxi.loads
            .into_iter()
            .filter(|load| load.table == "game_taxi_node"),
    );
    Ok(crate::world_import::DumpPlan {
        stamps: vec![(
            lyracore_package_delta::DBC_FAMILY,
            crate::load::row_count(&loads),
        )],
        loads,
        world_source_manifest: Some(serde_json::to_string_pretty(&findings(source)?)?),
        ..Default::default()
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::world_source::WorldSource;

    fn fixture() -> WorldSource {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE map_template (entry INTEGER, patch INTEGER, player_limit INTEGER, reset_delay INTEGER, ghost_entrance_map INTEGER, script_name TEXT, PRIMARY KEY(entry,patch)); INSERT INTO map_template VALUES (1,10,10,7,0,'instance_example'); CREATE TABLE faction (id INTEGER, build INTEGER,reputation_list_id INTEGER,base_rep_value1 INTEGER,base_rep_value2 INTEGER,base_rep_value3 INTEGER,base_rep_value4 INTEGER,base_rep_race_mask1 INTEGER,base_rep_race_mask2 INTEGER,base_rep_race_mask3 INTEGER,base_rep_race_mask4 INTEGER,base_rep_class_mask1 INTEGER,base_rep_class_mask2 INTEGER,base_rep_class_mask3 INTEGER,base_rep_class_mask4 INTEGER,reputation_flags1 INTEGER,reputation_flags2 INTEGER,reputation_flags3 INTEGER,reputation_flags4 INTEGER,PRIMARY KEY(id,build)); INSERT INTO faction VALUES (1,5875,-1,-100,2000,-42000,0,178,40,77,0,479,1024,0,0,16,20,2,0),(1,6000,5,999,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0);
            CREATE TABLE faction_template (id INTEGER, build INTEGER, faction_id INTEGER,faction_flags INTEGER,our_mask INTEGER,friendly_mask INTEGER,hostile_mask INTEGER,enemy_faction1 INTEGER,enemy_faction2 INTEGER,enemy_faction3 INTEGER,enemy_faction4 INTEGER,friend_faction1 INTEGER,friend_faction2 INTEGER,friend_faction3 INTEGER,friend_faction4 INTEGER,PRIMARY KEY(id,build)); INSERT INTO faction_template VALUES(1,5875,1,13,2,3,4,5,6,7,8,9,10,11,12);
            CREATE TABLE area_template (entry INTEGER,map_id INTEGER,zone_id INTEGER,explore_flag INTEGER,flags INTEGER,area_level INTEGER,team INTEGER,name TEXT); INSERT INTO area_template VALUES (1,0,2,3,4,-1,6,'O''Brien');
            CREATE TABLE areatrigger_template (id INTEGER,build INTEGER,map_id INTEGER,x REAL,y REAL,z REAL,radius REAL,box_x REAL,box_y REAL,box_z REAL,box_orientation REAL,cooldown INTEGER,condition_id INTEGER,script_id INTEGER,script_name TEXT,PRIMARY KEY(id,build)); INSERT INTO areatrigger_template VALUES (1,5875,0,1,2,3,4,5,6,7,8,9,10,11,'example');
            CREATE TABLE skill_line_ability (id INTEGER,build INTEGER,spell_id INTEGER,skill_id INTEGER,race_mask INTEGER,class_mask INTEGER,req_skill_value INTEGER,learn_on_get_skill INTEGER,max_value INTEGER,min_value INTEGER,req_train_points INTEGER,PRIMARY KEY(id,build)); INSERT INTO skill_line_ability VALUES(1,5875,10,20,3,4,5,2,100,75,15);
            CREATE TABLE taxi_nodes (id INTEGER,build INTEGER,map_id INTEGER,x REAL,y REAL,z REAL,name TEXT,mount_creature_id1 INTEGER,mount_creature_id2 INTEGER,PRIMARY KEY(id,build)); INSERT INTO taxi_nodes VALUES (1,5875,0,1,2,3,'Source',100,200),(1,6000,0,9,9,9,'Future',1,2);").unwrap();
        WorldSource::fixture(connection)
    }

    #[test]
    fn snapshot_drift_clears_the_trigger_script_before_any_ai_import() {
        let source = crate::world_source::script_fixture("areatrigger_scripts",
            "INSERT INTO areatrigger_scripts(id, command) VALUES (762,999);
             CREATE TABLE areatrigger_template (id INTEGER,build INTEGER,map_id INTEGER,x REAL,y REAL,z REAL,radius REAL,box_x REAL,box_y REAL,box_z REAL,box_orientation REAL,cooldown INTEGER,condition_id INTEGER,script_id INTEGER,script_name TEXT,name TEXT,PRIMARY KEY(id,build));
             INSERT INTO areatrigger_template VALUES (1,5875,0,1,2,3,4,5,6,7,8,9,0,762,'example','');");
        let load = area_trigger(&source).unwrap();
        assert!(load.text()[0].contains("script_id=0,script_name='example'"));
        // The AI manifest still needs the original reference.
        assert_eq!(
            source.rows("areatrigger_template").unwrap()[0]
                .number::<u32>("script_id")
                .unwrap(),
            762
        );
    }

    #[test]
    fn registered_map_and_trigger_names_leave_only_unknown_bindings_in_the_report() {
        let source = fixture();
        source.fixture_connection().execute_batch("UPDATE map_template SET entry=230,script_name='instance_blackrock_depths'; UPDATE areatrigger_template SET script_name='at_ring_of_law';").unwrap();
        assert_eq!(
            findings(&source).unwrap()["findings"],
            serde_json::json!([])
        );
    }

    #[test]
    fn a_safe_location_takes_the_source_facing() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection
            .execute_batch("CREATE TABLE world_safe_locs_facing (id INTEGER PRIMARY KEY, orientation REAL); INSERT INTO world_safe_locs_facing VALUES (105, 2.72271);")
            .unwrap();
        let facings = safe_loc_facings(&WorldSource::fixture(connection)).unwrap();
        assert_eq!(facings, BTreeMap::from([(105, 2.72271)]));
    }

    #[test]
    fn named_source_fields_keep_signed_reputation_geometry_and_skill_semantics() {
        let source = fixture();
        for (load, expected) in [
            (
                faction(&source).unwrap(),
                "faction_id=1,reputation_index=-1,base_standing=-100,base_standing_2=2000,base_standing_3=-42000,base_standing_4=0,base_race_mask_1=178,base_race_mask_2=40,base_race_mask_3=77,base_race_mask_4=0,base_class_mask_1=479,base_class_mask_2=1024,base_class_mask_3=0,base_class_mask_4=0,reputation_flags_1=16,reputation_flags_2=20,reputation_flags_3=2,reputation_flags_4=0",
            ),
            (
                faction_template(&source).unwrap(),
                "id=1,faction=1,faction_group=2,friend_group=3,enemy_group=4,enemy_0=5,enemy_1=6,enemy_2=7,enemy_3=8,friend_0=9,friend_1=10,friend_2=11,friend_3=12,flags=13",
            ),
            (
                area(&source).unwrap(),
                "id=1,map_id=0,parent_area_id=2,area_bit=3,flags=4,exploration_level=-1,faction_group=6,name='O''Brien'",
            ),
            (
                area_trigger(&source).unwrap(),
                "id=1,map_id=0,x=1,y=2,z=3,radius=4,box_length=5,box_width=6,box_height=7,box_yaw=8,cooldown=9,condition_id=10,script_id=11,script_name='example'",
            ),
            (
                skill_ability(&source).unwrap(),
                "id=1,spell_id=10,skill_line=20,race_mask=3,class_mask=4,min_skill=5,acquire_method=2,gray=100,green=75,training_points=15",
            ),
        ] {
            assert_eq!(load.text(), [expected]);
        }
        let nodes = taxi_nodes(&source).unwrap();
        assert_eq!(nodes.rows()[0].name.en_gb, "Source");
        assert_eq!(nodes.rows()[0].mount_creature_display_info, [100, 200]);
        assert_eq!(nodes.rows()[0].location_x, 1.0);
        let report = findings(&source).unwrap();
        let findings = report["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 2);
        assert!(findings.iter().all(|finding| finding["occurrences"] == 1));
        assert!(!findings
            .iter()
            .any(|finding| finding["code"] == "dbc.map-ghost-entrance"));
    }

    #[test]
    fn source_taxi_mounts_resolve_creature_entries_and_keep_source_coordinates() {
        let source = fixture();
        let connection = source.fixture_connection();
        connection.execute_batch("CREATE TABLE creature_template (entry INTEGER,patch INTEGER,display_id1 INTEGER,display_id2 INTEGER,display_id3 INTEGER,display_id4 INTEGER,PRIMARY KEY(entry,patch)); INSERT INTO creature_template VALUES (100,10,0,295,0,0),(200,10,1147,0,0,0);").unwrap();
        let nodes = taxi_nodes(&source).unwrap();
        let mounts = taxi_mount_displays(&source, &HashSet::from([295, 1147])).unwrap();
        let node = &nodes.rows()[0];
        assert_eq!(node.location_x, 1.0);
        assert_eq!(mounts[&node.mount_creature_display_info[0]], 295);
        assert_eq!(mounts[&node.mount_creature_display_info[1]], 1147);
        let missing = taxi_mount_displays(&source, &HashSet::from([295])).unwrap();
        assert_eq!(missing[&200], 0);
    }

    #[test]
    fn invalid_geometry_and_missing_fields_fail_before_a_plan_is_returned() {
        let source = fixture();
        let connection = source.fixture_connection();
        connection
            .execute("UPDATE areatrigger_template SET radius=-1", [])
            .unwrap();
        assert!(area_trigger(&source)
            .unwrap_err()
            .to_string()
            .contains("negative radius"));
        connection
            .execute("ALTER TABLE area_template DROP COLUMN name", [])
            .unwrap();
        assert!(area(&source).unwrap_err().to_string().contains("name"));
    }

    /// One load of each table the `--family dbc` pass builds from the source, the map aside.
    pub(crate) fn sample_loads() -> Vec<TableLoad> {
        let source = fixture();
        vec![
            faction(&source).unwrap(),
            faction_template(&source).unwrap(),
            area(&source).unwrap(),
            area_trigger(&source).unwrap(),
            skill_ability(&source).unwrap(),
        ]
    }
}
