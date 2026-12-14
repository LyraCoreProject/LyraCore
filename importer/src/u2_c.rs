use super::*;
use crate::load::Value;

#[test]
fn all_four_reservists_assist_angerforge_and_require_him_alive() {
    let source = crate::world_source::fixture_sql(
        "CREATE TABLE creature_linking (guid INTEGER, master_guid INTEGER, flag INTEGER);
         INSERT INTO creature_linking VALUES (45955,45954,1031),(45956,45954,1031),
            (45958,45954,1031),(45959,45954,1031);
         CREATE TABLE creature_linking_template (entry INTEGER, map INTEGER, master_entry INTEGER,
            flag INTEGER, search_range INTEGER);",
    );
    let spawns = [45954, 45955, 45956, 45958, 45959].map(|guid| {
        let entry = if guid == 45954 { 9033 } else { 8901 };
        (guid, entry, 0., 0., 0., 0., 0, 7200, 230)
    });
    let aggro = aggro_links(&source, &spawns).unwrap();
    let gates = spawn_links(&source, &spawns, &mut Findings::new()).unwrap();
    assert_eq!((aggro.rows.len(), gates.rows.len()), (4, 4));
    for (i, &(guid, ..)) in spawns[1..].iter().enumerate() {
        for row in [&aggro.rows[i], &gates.rows[i]] {
            assert_eq!(
                row.get("source_guid"),
                Some(&Value::Int(world_guid(8901, guid).into()))
            );
            assert_eq!(
                row.get("master_guid"),
                Some(&Value::Int(world_guid(9033, 45954).into()))
            );
        }
        let enabled = Some(&Value::Bool(true));
        assert_eq!(aggro.rows[i].get("on_master_aggro"), enabled);
        assert_eq!(aggro.rows[i].get("to_master_on_aggro"), enabled);
        assert_eq!(gates.rows[i].get("requires_ready"), enabled);
    }
}

#[test]
fn the_depths_imports_every_portrait_keeper_without_static_spawns() {
    let source = tests::template_source();
    let connection = source.fixture_connection();
    for table in ScriptTable::ALL {
        connection
            .execute_batch(&format!(
                "CREATE TABLE {} (command INTEGER,datalong INTEGER,datalong2 INTEGER);",
                table.source_table()
            ))
            .unwrap();
    }
    connection
        .execute_batch(
            "CREATE TABLE creature (guid INTEGER, patch_min INTEGER, patch_max INTEGER);",
        )
        .unwrap();
    for map in ["230", "229"] {
        let args = crate::cli::world_import_args(["--dump", "fixture.sqlite", "--map", map]);
        let entries = vmangos_creature_entries(&source, &args).unwrap();
        for keeper in [9437, 9438, 9439, 9441, 9442, 9443] {
            assert_eq!(entries.contains(&keeper), map == "230");
        }
    }
}

#[test]
fn twilight_emissaries_assist_active_leaders_without_following_retired_ones() {
    let source = crate::world_source::fixture_sql(
        "CREATE TABLE creature_groups (leader_guid INTEGER, member_guid INTEGER,
            dist REAL, angle REAL, flags INTEGER);
         INSERT INTO creature_groups VALUES (47734,47736,0,0,2),
            (47771,47772,0,0,14),(47771,47773,0,0,14);",
    );
    // At patch 10 leader 47771 is absent (patch_max 7).
    let spawns = [47734, 47736, 47772, 47773].map(|guid| {
        let entry = if guid == 47734 { 8896 } else { 8913 };
        (guid, entry, 0., 0., 0., 0., 0, 7200, 230)
    });
    let load = formations(&source, &spawns, &mut Findings::new()).unwrap();
    assert_eq!(load.rows.len(), 2);
    let emissary = &load.rows[1];
    assert_eq!(
        emissary.get("source_guid"),
        Some(&Value::Int(world_guid(8913, 47736).into()))
    );
    assert_eq!(
        emissary.get("leader_guid"),
        Some(&Value::Int(world_guid(8896, 47734).into()))
    );
    assert_eq!(emissary.get("options"), Some(&Value::Int(2)));
    assert_eq!(
        emissary.get("respawn_in_formation"),
        Some(&Value::Bool(false))
    );
}

#[test]
fn scarshield_addons_follow_both_random_spawns_and_leave_template_odds_alone() {
    let source = tests::spawn_source(
        "INSERT INTO creature (guid,id) VALUES (300451,9097),(300452,9097),(42878,9098);",
        "INSERT INTO creature_addon (guid,equipment_id) VALUES (300451,918),(300452,918);",
    );
    source
        .fixture_connection()
        .execute_batch(
            "INSERT INTO item_template (entry,inventory_type) VALUES (2711,13),(1900,13);
         INSERT INTO creature_equip_template (entry,item1,item2) VALUES (918,2711,1900);",
        )
        .unwrap();
    let mut findings = Findings::new();
    let rests = spawn_rests(
        &source,
        &HashSet::from([300451, 300452, 42878]),
        &mut findings,
    )
    .unwrap();
    let spawns = [300451, 300452, 42878].map(|guid| {
        let entry = if guid == 42878 { 9098 } else { 9097 };
        (guid, entry, 0., 0., 0., 0., 0, 7200, 229)
    });
    let mut loads = [TableLoad::new(
        "creatures",
        "game_creature_equipment",
        vec![],
    )];
    spawn_appearance::apply(
        &spawns,
        &rests,
        &SpawnAppearance {
            choices: equipment_choices(&source).unwrap(),
            models: BTreeMap::new(),
            scales: HashMap::new(),
        },
        &mut loads,
        &mut findings,
    );
    assert!(findings.is_empty());
    assert_eq!(loads[0].rows.len(), 2);
    for (row, guid) in loads[0].rows.iter().zip([300451, 300452]) {
        assert_eq!(
            row.get("id"),
            Some(&Value::Int(world_guid(9097, guid).into()))
        );
        assert_eq!(row.get("weight"), Some(&Value::Int(0)));
        assert_eq!(row.get("main_hand"), Some(&Value::Int(2711)));
        assert_eq!(row.get("off_hand"), Some(&Value::Int(1900)));
    }
}

#[test]
fn scarshield_spellbinders_assist_their_group_without_formation_motion() {
    let source = crate::world_source::fixture_sql(
        "CREATE TABLE creature_groups (leader_guid INTEGER, member_guid INTEGER,
            dist REAL, angle REAL, flags INTEGER);
         INSERT INTO creature_groups VALUES (42875,42878,0,0,2),(43462,43462,0,0,14);",
    );
    let spawns = [42875, 42878, 43462].map(|guid| {
        let entry = if guid == 42875 { 9097 } else { 9098 };
        (guid, entry, 0., 0., 0., 0., 0, 7200, 229)
    });
    let load = formations(&source, &spawns, &mut Findings::new()).unwrap();
    assert_eq!(load.rows.len(), 3);
    let member = &load.rows[1];
    assert_eq!(
        member.get("leader_guid"),
        Some(&Value::Int(world_guid(9097, 42875).into()))
    );
    assert_eq!(member.get("options"), Some(&Value::Int(2)));
    assert_eq!(load.rows[2].get("options"), Some(&Value::Int(0)));
}
