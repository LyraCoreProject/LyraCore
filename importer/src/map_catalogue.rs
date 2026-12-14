use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use wow_dbc::vanilla_tables::map::Map;

use crate::dump::TableRows;
use crate::load::{Row, TableLoad};

pub(crate) fn archive_names(maps: &Map) -> Result<BTreeMap<u32, &str>> {
    let mut names = BTreeMap::new();
    for row in &maps.rows {
        let name = row.internal_name.as_str();
        ensure!(
            !name.is_empty()
                && name.bytes().all(|byte| byte.is_ascii_alphanumeric()
                    || matches!(byte, b'_' | b'-' | b' ' | b'\'')),
            "Map.dbc map {} has unsafe internal name {name:?}",
            row.id.id
        );
        ensure!(
            names.insert(row.id.id, name).is_none(),
            "Map.dbc repeats map {}",
            row.id.id
        );
    }
    Ok(names)
}

pub(crate) fn catalogue(source: &(impl TableRows + ?Sized), maps: &Map) -> Result<TableLoad> {
    let names = archive_names(maps)?;
    let mut values = Vec::new();
    let rows = source.rows("map_template")?;
    let selected = rows
        .iter()
        .map(|row| row.number::<u32>("entry"))
        .collect::<Result<BTreeSet<_>>>()?;
    for row in rows.iter() {
        let id = row.number::<u32>("entry")?;
        let name = names
            .get(&id)
            .with_context(|| format!("Map.dbc has no map {id}"))?;
        let x = row.number::<f32>("ghost_entrance_x")?;
        let y = row.number::<f32>("ghost_entrance_y")?;
        ensure!(
            x.is_finite() && y.is_finite(),
            "map_template {id}: non-finite ghost entrance"
        );
        let entrance = row.number::<i32>("ghost_entrance_map")?;
        if let Ok(destination) = u32::try_from(entrance) {
            // ObjectMgr::LoadMapTemplate requires a selected continent and valid map coordinates.
            ensure!(
                matches!(destination, 0 | 1) && selected.contains(&destination),
                "map_template {id}: ghost entrance map {destination} is not a selected continent"
            );
            let limit = lyracore_shared::spatial::MAP_COORD_MAX - 0.5;
            ensure!(
                x.abs() <= limit && y.abs() <= limit,
                "map_template {id}: ghost entrance outside map bounds"
            );
        }
        values.push(
            Row::new()
                .with("id", id)
                .with("internal_name", *name)
                .with("name", row.text("map_name")?)
                .with("map_type", row.number::<u32>("map_type")?)
                .with("linked_zone", row.number::<u32>("linked_zone")?)
                .with("parent", row.number::<u32>("parent")?)
                .with("player_limit", row.number::<u32>("player_limit")?)
                .with("reset_delay", row.number::<u32>("reset_delay")?)
                .with("ghost_entrance_map", entrance)
                .with("ghost_entrance_x", x)
                .with("ghost_entrance_y", y)
                .with("script_name", row.text("script_name")?),
        );
    }
    Ok(crate::dbc::catalogue("game_map", values))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::world_source::WorldSource;
    use wow_dbc::vanilla_tables::map::{MapKey, MapRow};

    fn source() -> WorldSource {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE map_template (entry INTEGER, patch INTEGER, parent INTEGER, map_type INTEGER, linked_zone INTEGER, player_limit INTEGER, reset_delay INTEGER, ghost_entrance_map INTEGER, ghost_entrance_x REAL, ghost_entrance_y REAL, map_name TEXT, script_name TEXT, PRIMARY KEY(entry,patch)); INSERT INTO map_template VALUES (36,0,0,1,7,40,0,0,-10,20,'Old','old'),(36,10,1,2,8,10,7,-1,-11,21,'Source','instance_deadmines'),(36,11,2,3,9,5,8,1,-12,22,'Future','future');").unwrap();
        WorldSource::fixture(connection)
    }

    fn maps() -> Map {
        Map {
            rows: vec![MapRow {
                id: MapKey::new(36),
                internal_name: "DeadminesInstance".into(),
                instance_type: wow_world_base::vanilla::InstanceType::Normal,
                battleground: false,
                map_name: Default::default(),
                min_level: 0,
                max_level: 0,
                max_players: 99,
                unknown: [0; 3],
                area_table: Default::default(),
                map_description_horde: Default::default(),
                map_description_alliance: Default::default(),
                loading_screen: Default::default(),
                raid_offset: 0,
                unknown_2: [0; 2],
            }],
        }
    }

    #[test]
    fn gameplay_uses_selected_source_row_and_archive_name_uses_only_client_id() {
        let load = catalogue(&source(), &maps()).unwrap();
        assert_eq!(
            load.text(),
            ["id=36,internal_name='DeadminesInstance',name='Source',map_type=2,linked_zone=8,parent=1,player_limit=10,reset_delay=7,ghost_entrance_map=-1,ghost_entrance_x=-11,ghost_entrance_y=21,script_name='instance_deadmines'"]
        );
    }

    #[test]
    fn map_script_follows_the_selected_patch() {
        let source = source();
        source
            .fixture_connection()
            .execute_batch("UPDATE map_template SET script_name='' WHERE patch=10")
            .unwrap();
        assert!(catalogue(&source, &maps()).unwrap().text()[0].ends_with("script_name=''"));
    }

    #[test]
    fn ghost_entrances_require_a_selected_continent_and_valid_coordinates() {
        let source = source();
        let db = source.fixture_connection();
        let mut maps = maps();
        let mut continent = maps.rows[0].clone();
        continent.id = MapKey::new(0);
        continent.internal_name = "Azeroth".into();
        maps.rows.push(continent);
        db.execute_batch("UPDATE map_template SET ghost_entrance_map=0 WHERE patch=10;")
            .unwrap();
        assert!(catalogue(&source, &maps)
            .unwrap_err()
            .to_string()
            .contains("not a selected continent"));
        db.execute_batch("INSERT INTO map_template VALUES (0,0,0,0,0,0,0,-1,0,0,'Azeroth','');")
            .unwrap();
        assert!(catalogue(&source, &maps)
            .unwrap()
            .text()
            .iter()
            .any(|row| row
                .ends_with("ghost_entrance_map=0,ghost_entrance_x=-11,ghost_entrance_y=21,script_name='instance_deadmines'")));
        db.execute_batch("UPDATE map_template SET ghost_entrance_y=-17067 WHERE patch=10;")
            .unwrap();
        assert!(catalogue(&source, &maps)
            .unwrap_err()
            .to_string()
            .contains("outside map bounds"));
        db.execute_batch(
            "UPDATE map_template SET ghost_entrance_map=36, ghost_entrance_y=0 WHERE patch=10;",
        )
        .unwrap();
        assert!(catalogue(&source, &maps)
            .unwrap_err()
            .to_string()
            .contains("not a selected continent"));
    }

    #[test]
    fn missing_or_unsafe_archive_name_refuses_the_map_plan() {
        assert!(catalogue(&source(), &Map { rows: vec![] })
            .unwrap_err()
            .to_string()
            .contains("no map 36"));
        let mut maps = maps();
        maps.rows[0].internal_name = "../Other".into();
        assert!(catalogue(&source(), &maps)
            .unwrap_err()
            .to_string()
            .contains("unsafe internal name"));
    }

    #[test]
    #[ignore = "requires LYRACORE_VMANGOS_SQLITE and LYRACORE_CLIENT_DATA"]
    fn source_maps_keep_client_archive_lookup() {
        use std::path::Path;
        let client = std::env::var("LYRACORE_CLIENT_DATA").unwrap();
        let sqlite = std::env::var("LYRACORE_VMANGOS_SQLITE").unwrap();
        let source = WorldSource::open(Path::new(&sqlite)).unwrap();
        let mut dbc = crate::dbc::open_chain(Path::new(&client)).unwrap();
        let maps: Map = crate::dbc::read_table(&mut dbc).unwrap();
        let names = archive_names(&maps).unwrap();
        let count = catalogue(&source, &maps).unwrap().rows.len();
        let mut geometry = crate::collision::open_geometry_chain(Path::new(&client)).unwrap();
        let mut checked = 0;
        for row in source.rows("map_template").unwrap().iter() {
            let id = row.number::<u32>("entry").unwrap();
            let name = names[&id];
            let wdt = format!("World\\Maps\\{name}\\{name}.wdt");
            geometry
                .read_file(&wdt)
                .unwrap_or_else(|error| panic!("map {id}: {wdt}: {error}"));
            let tiles = crate::terrain::map_tiles(&mut geometry, name)
                .unwrap()
                .unwrap();
            if let Some(tile) = tiles.iter().position(|present| *present) {
                let adt = format!(
                    "World\\Maps\\{name}\\{name}_{}_{}.adt",
                    tile % 64,
                    tile / 64
                );
                geometry
                    .read_file(&adt)
                    .unwrap_or_else(|error| panic!("map {id}: {adt}: {error}"));
            }
            checked += 1;
        }
        assert_eq!(checked, count);
    }

    pub(crate) fn sample_loads() -> Vec<crate::load::TableLoad> {
        vec![catalogue(&source(), &maps()).unwrap()]
    }
}
