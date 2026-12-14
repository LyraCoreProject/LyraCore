use std::collections::{HashMap, HashSet};

use anyhow::{bail, Context, Result};
use wow_dbc::vanilla_tables::taxi_path::TaxiPath;
use wow_dbc::vanilla_tables::taxi_path_node::TaxiPathNode;
use wow_dbc::DbcTable;

use crate::dump::got;
use crate::load::{Row, TableLoad};

const MO_TRANSPORT: u32 = 15;

mod tr {
    pub const ENTRY: &str = "entry";
    pub const PERIOD: &str = "period";
}

#[derive(Debug, PartialEq)]
pub(crate) struct TransportCatalogue {
    pub(crate) load: TableLoad,
    pub(crate) warnings: Vec<String>,
}

/// Joins the world database's `transports` and their type-15 templates to imported taxi paths.
pub(crate) fn catalogue(
    data_dir: Option<&std::path::Path>,
    family: &'static str,
    paths: &TaxiPath,
    points: &TaxiPathNode,
    dump: &(impl crate::dump::TableRows + ?Sized),
) -> Result<TransportCatalogue> {
    let template_rows = crate::dump::parse_table(dump, "gameobject_template")?;
    let templates: HashMap<u32, &crate::world_source::Row> = template_rows
        .iter()
        .map(|row| Ok((row.number::<u32>(got::ENTRY)?, row)))
        .collect::<Result<_>>()?;
    let path_ids: HashSet<u32> = paths.rows().iter().map(|row| row.id.id).collect();
    let transports = crate::dump::parse_table(dump, "transports")?;
    if transports.is_empty() {
        bail!("transport dump has no transports rows");
    }
    let mut rows = Vec::new();
    let mut warnings = Vec::new();
    for transport in transports.iter() {
        let entry: u32 = transport
            .number(tr::ENTRY)
            .context("transports has an invalid entry")?;
        let period_ms: u32 = transport
            .number(tr::PERIOD)
            .with_context(|| format!("transport {entry} has an invalid period"))?;
        let Some(template) = templates.get(&entry) else {
            warnings.push(format!(
                "transports: WARN transport {entry} has no gameobject_template row; omitted"
            ));
            continue;
        };
        let number = |column: &str| -> Result<u32> {
            template
                .number(column)
                .with_context(|| format!("transport {entry} template column {column} is invalid"))
        };
        if number(got::TYPE)? != MO_TRANSPORT {
            warnings.push(format!(
                "transports: WARN transport {entry} is not an MO_TRANSPORT; omitted"
            ));
            continue;
        }
        let (path_id, speed, accel) = (
            number(got::DATA0)?,
            number(got::DATA1)?,
            number(got::DATA2)?,
        );
        let mut nodes: Vec<_> = points
            .rows()
            .iter()
            .filter(|point| point.taxi_path.id == path_id)
            .collect();
        nodes.sort_by_key(|point| point.node_index);
        if !path_ids.contains(&path_id) || nodes.len() < 3 {
            warnings.push(format!(
                "transports: WARN transport {entry} path {path_id} has no imported route; omitted"
            ));
            continue;
        }
        if speed == 0 || accel == 0 || period_ms == 0 {
            warnings.push(format!(
                "transports: WARN transport {entry} has no speed, acceleration or period; omitted"
            ));
            continue;
        }
        let map_id = nodes[0].map.id;
        let size: f32 = template
            .number(got::SIZE)
            .with_context(|| format!("transport {entry} has an invalid size"))?;
        let display = number(got::DISPLAY_ID)?;
        let mut row = Row::new()
            .with("entry", entry)
            .with("name", template.text(got::NAME)?.trim())
            .with("display_id", display)
            .with("size", size)
            .with("flags", number(got::FLAGS)?)
            .with("taxi_path_id", path_id)
            .with("move_speed", speed)
            .with("accel_rate", accel)
            .with("period_ms", period_ms)
            .with("map_id", map_id);
        if let Some(dir) = data_dir {
            if let Some(mesh) = crate::nav::mmap::deck(dir, display)? {
                row = row.with("deck_mesh", mesh);
            }
        }
        rows.push(row);
    }
    Ok(TransportCatalogue {
        load: TableLoad::new(family, "game_transport", rows),
        warnings,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use wow_dbc::vanilla_tables::map::MapKey;
    use wow_dbc::vanilla_tables::taxi_nodes::TaxiNodesKey;
    use wow_dbc::vanilla_tables::taxi_path::{TaxiPathKey, TaxiPathRow};
    use wow_dbc::vanilla_tables::taxi_path_node::{TaxiPathNodeKey, TaxiPathNodeRow};

    fn paths(ids: &[u32]) -> TaxiPath {
        TaxiPath {
            rows: ids
                .iter()
                .map(|&id| TaxiPathRow {
                    id: TaxiPathKey::new(id),
                    source_taxi_node: TaxiNodesKey::new(1),
                    destination_taxi_node: TaxiNodesKey::new(2),
                    cost: 0,
                })
                .collect(),
        }
    }

    fn points(path_id: u32, maps: &[u32]) -> Vec<TaxiPathNodeRow> {
        maps.iter()
            .enumerate()
            .map(|(index, &map)| TaxiPathNodeRow {
                id: TaxiPathNodeKey::new(path_id * 100 + index as u32),
                taxi_path: TaxiPathKey::new(path_id),
                node_index: index as i32,
                map: MapKey::new(map),
                location_x: index as f32,
                location_y: 0.0,
                location_z: 0.0,
                flags: 0,
                delay: 0,
            })
            .collect()
    }

    fn transport_source() -> crate::world_source::WorldSource {
        crate::world_source::fixture_sql("CREATE TABLE gameobject_template (
            entry INTEGER PRIMARY KEY, patch INTEGER DEFAULT 10, type INTEGER, displayId INTEGER,
            name TEXT, flags INTEGER, size REAL, data0 INTEGER, data1 INTEGER, data2 INTEGER);
            INSERT INTO gameobject_template (entry,type,displayId,name,flags,size,data0,data1,data2)
            VALUES (176244,15,3015,'Fixture boat A',40,1,293,30,1),
                   (176231,15,3015,'Fixture boat B',40,1,292,30,1),
                   (50100,3,259,'Chest',0,1,0,0,0);
            CREATE TABLE transports (entry INTEGER PRIMARY KEY, build INTEGER DEFAULT 5875, period INTEGER);
            INSERT INTO transports (entry,period) VALUES (176244,316251),(176231,329313),(50100,1000),(99999,1000);")
    }

    #[test]
    fn vmangos_transports_select_build_and_template_patch_by_name() {
        use crate::world_source::{sqlite_fixture, FixtureTable};
        use rusqlite::types::Value::{Integer as N, Text};
        let template = |patch, display| {
            [
                ("entry", N(7)),
                ("patch", N(patch)),
                ("type", N(15)),
                ("displayId", N(display)),
                ("name", Text("Boat".into())),
                ("size", N(1)),
                ("flags", N(40)),
                ("data0", N(1)),
                ("data1", N(10)),
                ("data2", N(2)),
            ]
        };
        let transport =
            |build, period| [("entry", N(7)), ("build", N(build)), ("period", N(period))];
        let source = sqlite_fixture(&[
            FixtureTable {
                name: "gameobject_template",
                columns: &[
                    ("entry", "INTEGER"),
                    ("patch", "INTEGER"),
                    ("type", "INTEGER"),
                    ("displayId", "INTEGER"),
                    ("name", "TEXT"),
                    ("size", "REAL"),
                    ("flags", "INTEGER"),
                    ("data0", "INTEGER"),
                    ("data1", "INTEGER"),
                    ("data2", "INTEGER"),
                ],
                key: &["entry", "patch"],
                rows: &[&template(0, 1), &template(10, 2)],
            },
            FixtureTable {
                name: "transports",
                columns: &[
                    ("period", "INTEGER"),
                    ("build", "INTEGER"),
                    ("entry", "INTEGER"),
                ],
                key: &["entry", "build"],
                rows: &[
                    &transport(5860, 1000),
                    &transport(5875, 2000),
                    &transport(6000, 999),
                ],
            },
        ])
        .unwrap();
        let catalogue = catalogue(
            None,
            "dbc",
            &paths(&[1]),
            &TaxiPathNode {
                rows: points(1, &[0, 1, 1]),
            },
            &source,
        )
        .unwrap();
        assert_eq!(catalogue.load.rows.len(), 1);
        assert_eq!(catalogue.load.text(), ["entry=7,name='Boat',display_id=2,size=1,flags=40,taxi_path_id=1,move_speed=10,accel_rate=2,period_ms=2000,map_id=0"]);
    }

    #[test]
    fn a_route_imports_with_its_template_period_and_first_map() {
        let mut nodes = points(293, &[1, 1, 1, 1]);
        nodes.extend(points(292, &[0, 0, 1, 1]));
        let catalogue = catalogue(
            None,
            "dbc",
            &paths(&[292, 293]),
            &TaxiPathNode { rows: nodes },
            &transport_source(),
        )
        .unwrap();
        assert_eq!(catalogue.load.rows.len(), 2);
        assert_eq!(
            (catalogue.load.family, catalogue.load.table),
            ("dbc", "game_transport")
        );
        let rows = catalogue.load.text();
        for row in [
            "entry=176244,name='Fixture boat A',display_id=3015,size=1,flags=40,taxi_path_id=293,move_speed=30,accel_rate=1,period_ms=316251,map_id=1",
            "entry=176231,name='Fixture boat B',display_id=3015,size=1,flags=40,taxi_path_id=292,move_speed=30,accel_rate=1,period_ms=329313,map_id=0",
        ] {
            assert!(rows.iter().any(|loaded| loaded == row), "{rows:?}");
        }
    }

    #[test]
    fn routes_the_runtime_cannot_run_are_omitted_with_a_warning() {
        let mut nodes = points(293, &[1, 1, 1, 1]);
        nodes.extend(points(292, &[0, 0, 1, 1]));
        let catalogue = catalogue(
            None,
            "dbc",
            &paths(&[292, 293]),
            &TaxiPathNode { rows: nodes },
            &transport_source(),
        )
        .unwrap();
        let warnings = catalogue.warnings.join("\n");
        assert!(warnings.contains("transport 50100 is not an MO_TRANSPORT"));
        assert!(warnings.contains("transport 99999 has no gameobject_template row"));
    }

    #[test]
    fn a_dump_without_transports_fails_instead_of_clearing_them() {
        let error = catalogue(
            None,
            "dbc",
            &paths(&[293]),
            &TaxiPathNode { rows: vec![] },
            &crate::world_source::fixture_sql(
                "CREATE TABLE gameobject_template (entry INTEGER PRIMARY KEY, patch INTEGER);
             CREATE TABLE transports (entry INTEGER PRIMARY KEY, build INTEGER);",
            ),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("no transports rows"), "{error}");
    }

    #[test]
    fn a_transport_without_imported_path_points_is_omitted() {
        let catalogue = catalogue(
            None,
            "dbc",
            &paths(&[293]),
            &TaxiPathNode { rows: vec![] },
            &transport_source(),
        )
        .unwrap();
        assert_eq!(catalogue.load.rows.len(), 0);
        assert!(catalogue
            .warnings
            .iter()
            .any(|warning| warning.contains("path 293 has no imported route")));
    }

    /// The transport load each family builds, from the same inputs.
    pub(crate) fn sample_loads() -> Vec<TableLoad> {
        ["dbc", "gameobjects"]
            .map(|family| {
                let mut nodes = points(293, &[1, 1, 1, 1]);
                nodes.extend(points(292, &[0, 0, 1, 1]));
                catalogue(
                    None,
                    family,
                    &paths(&[292, 293]),
                    &TaxiPathNode { rows: nodes },
                    &transport_source(),
                )
                .unwrap()
                .load
            })
            .to_vec()
    }
}
