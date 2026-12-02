use anyhow::{bail, Result};
use lyracore_shared::vmap::{encode, TriClass, VmapTri};
use std::path::Path;
use wow_dbc::vanilla_tables::game_object_display_info::{
    GameObjectDisplayInfo, GameObjectDisplayInfoKey,
};
use wow_dbc::Indexable;

use crate::dump::{got, parse_table};
use crate::load::{Row, TableLoad};
use crate::nav::Tri;
use crate::world_import::{GO_BUTTON, GO_DOOR};

// Shuffle Y-up placement coordinates to Z-up world axes before rotation and scale.
fn shuffle(v: [f32; 3]) -> [f32; 3] {
    [-v[2], -v[0], v[1]]
}

fn shuffle_tri(t: Tri) -> Tri {
    [shuffle(t[0]), shuffle(t[1]), shuffle(t[2])]
}

fn bounding_radius(tris: &[Tri]) -> f32 {
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for t in tris {
        for v in t {
            for k in 0..3 {
                lo[k] = lo[k].min(v[k]);
                hi[k] = hi[k].max(v[k]);
            }
        }
    }
    let center = [
        (lo[0] + hi[0]) / 2.0,
        (lo[1] + hi[1]) / 2.0,
        (lo[2] + hi[2]) / 2.0,
    ];
    tris.iter()
        .flat_map(|t| t.iter())
        .map(|v| {
            let d = [v[0] - center[0], v[1] - center[1], v[2] - center[2]];
            (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
        })
        .fold(0.0f32, f32::max)
}

const MAX_ROW_TRI_BYTES: usize = 20_000;

// M2 is a codec placeholder here; each GameObject row decides ray participation.
fn encode_capped(entry: u64, model_name: &str, tris: &[Tri]) -> Result<Vec<u8>> {
    let packed: Vec<VmapTri> = tris
        .iter()
        .map(|&verts| VmapTri {
            verts,
            class: TriClass::M2,
        })
        .collect();
    let blob = encode(&packed);
    if blob.len() > MAX_ROW_TRI_BYTES {
        bail!(
            "go-models: entry {entry} model {model_name} packs to {} bytes, over MAX_ROW_TRI_BYTES \
             ({MAX_ROW_TRI_BYTES}) — door meshes should be tiny; this looks wrong, not shardable",
            blob.len()
        );
    }
    Ok(blob)
}

struct DoorTemplate {
    entry: u64,
    display_id: u32,
    size: f32,
}

fn door_templates(
    dump: &(impl crate::dump::TableRows + ?Sized),
) -> anyhow::Result<Vec<DoorTemplate>> {
    parse_table(dump, "gameobject_template")?
        .iter()
        .map(|row| -> anyhow::Result<_> {
            let entry: u64 = row.number(got::ENTRY)?;
            let raw_type: u32 = row.number(got::TYPE)?;
            let Some(stored_type) = crate::world_import::classify_go_type(entry, raw_type) else {
                return Ok(None);
            };
            if stored_type != GO_DOOR && stored_type != GO_BUTTON {
                return Ok(None);
            }
            Ok(Some(DoorTemplate {
                entry,
                display_id: row.number(got::DISPLAY_ID)?,
                size: row.number(got::SIZE)?,
            }))
        })
        .filter_map(Result::transpose)
        .collect::<anyhow::Result<_>>()
}

/// The `game_go_model` row of each door and button template whose model resolves.
pub(crate) fn model_rows(
    data_dir: &Path,
    dump: &(impl crate::dump::TableRows + ?Sized),
) -> Result<Vec<Row>> {
    let templates = door_templates(dump)?;
    if templates.is_empty() {
        eprintln!("go-models: no DOOR/BUTTON gameobject_template rows in this dump");
        return Ok(Vec::new());
    }

    let mut dbc_chain = crate::dbc::open_chain(data_dir)?;
    let display_info: GameObjectDisplayInfo = crate::dbc::read_table(&mut dbc_chain)?;
    let mut geo_chain = crate::collision::open_geometry_chain(data_dir)?;

    let mut rows: Vec<Row> = Vec::new();
    let (mut skipped_missing_display, mut skipped_wmo, mut skipped_empty) = (0u32, 0u32, 0u32);
    for t in &templates {
        let Some(display) = display_info.get(GameObjectDisplayInfoKey::new(t.display_id)) else {
            eprintln!(
                "go-models: WARN entry {} display {} not found, skipping",
                t.entry, t.display_id
            );
            skipped_missing_display += 1;
            continue;
        };
        let model_name = display.model_name.as_str();
        if model_name.to_ascii_lowercase().ends_with(".wmo") {
            eprintln!(
                "go-models: WARN entry {} display {} resolves to a WMO ({model_name}), skipping \
                 (M2-only slice — WMO door parsing is out of scope)",
                t.entry, t.display_id
            );
            skipped_wmo += 1;
            continue;
        }
        let local_tris = crate::nav::m2_tris(&mut geo_chain, model_name)?;
        if local_tris.is_empty() {
            eprintln!(
                "go-models: WARN entry {} model {model_name} produced zero bounding tris, skipping",
                t.entry
            );
            skipped_empty += 1;
            continue;
        }
        let shuffled: Vec<Tri> = local_tris.into_iter().map(shuffle_tri).collect();
        let radius = bounding_radius(&shuffled);
        let blob = encode_capped(t.entry, model_name, &shuffled)?;
        eprintln!(
            "go-models: entry {} model {model_name}, {} tri(s), radius {radius:.2}",
            t.entry,
            shuffled.len()
        );
        rows.push(
            Row::new()
                .with("entry", t.entry)
                .with("scale", t.size)
                .with("radius", radius)
                .with("blob", blob),
        );
    }

    eprintln!(
        "go-models: {}/{} DOOR/BUTTON template(s) resolved ({skipped_missing_display} missing \
         display, {skipped_wmo} WMO skipped, {skipped_empty} empty mesh)",
        rows.len(),
        templates.len()
    );

    Ok(rows)
}

pub(crate) fn run(
    data_dir: &str,
    dump_path: &str,
    apply: bool,
    shard: &crate::shard::Shard,
) -> Result<()> {
    let data_dir = Path::new(data_dir);
    let dump = crate::world_source::WorldSource::open(Path::new(dump_path))?;
    let rows = model_rows(data_dir, &dump)?;
    if rows.is_empty() && door_templates(&dump)?.is_empty() {
        return Ok(());
    }

    if !apply {
        println!(
            "-- DRY RUN: would import {} game_go_model row(s)",
            rows.len()
        );
        return Ok(());
    }
    if rows.is_empty() {
        bail!("go-models: nothing resolved to import — check the warnings above");
    }

    let count = rows.len();
    let batches = shard.prepare_loads(&[model_load(rows)])?;
    shard.load(&batches)?;
    println!(
        "go-models: applied {count} row(s) across {} batch(es).",
        batches.len()
    );
    Ok(())
}

fn model_load(rows: Vec<Row>) -> TableLoad {
    TableLoad::new(
        lyracore_package_delta::GO_MODEL_FAMILY,
        "game_go_model",
        rows,
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn sample_loads() -> Vec<TableLoad> {
        let blob = encode_capped(1, "door.m2", &cube(1.0, 0.0)).unwrap();
        vec![model_load(vec![Row::new()
            .with("entry", 5_090_042u32)
            .with("scale", 1.0f32)
            .with("radius", 1.5f32)
            .with("blob", blob)])]
    }

    fn cube(half: f32, z: f32) -> Vec<Tri> {
        vec![
            [[-half, -half, z], [half, -half, z], [-half, half, z]],
            [[half, -half, z], [half, half, z], [-half, half, z]],
        ]
    }

    #[test]
    fn vmangos_door_models_use_selected_template_versions() {
        use crate::world_source::{sqlite_fixture, FixtureTable};
        use rusqlite::types::Value::Integer as N;
        let row = |patch, display| {
            [
                ("entry", N(7)),
                ("patch", N(patch)),
                ("type", N(0)),
                ("displayId", N(display)),
                ("size", N(1)),
            ]
        };
        let source = sqlite_fixture(&[FixtureTable {
            name: "gameobject_template",
            columns: &[
                ("size", "REAL"),
                ("displayId", "INTEGER"),
                ("type", "INTEGER"),
                ("patch", "INTEGER"),
                ("entry", "INTEGER"),
            ],
            key: &["entry", "patch"],
            rows: &[&row(0, 1), &row(10, 2), &row(11, 3)],
        }])
        .unwrap();
        let templates = door_templates(&source).unwrap();
        assert_eq!(templates.len(), 1);
        assert_eq!(templates[0].entry, 7);
        assert_eq!(templates[0].display_id, 2);
        assert_eq!(templates[0].size, 1.0);
    }

    #[test]
    fn shuffle_applies_the_mddf_axis_convention() {
        assert_eq!(shuffle([1.0, 2.0, 3.0]), [-3.0, -1.0, 2.0]);
        assert_eq!(shuffle([0.0, 0.0, 0.0]), [0.0, 0.0, 0.0]);
    }

    #[test]
    fn bounding_radius_reaches_the_farthest_vertex_from_the_box_centre() {
        let square: Vec<Tri> = cube(2.0, 5.0).into_iter().map(shuffle_tri).collect();
        assert!((bounding_radius(&square) - 8f32.sqrt()).abs() < 1e-6);
        let right_triangle = shuffle_tri([[0.0, 0.0, 0.0], [6.0, 0.0, 0.0], [0.0, 0.0, 8.0]]);
        assert_eq!(bounding_radius(&[right_triangle]), 5.0);
    }

    #[test]
    fn encode_capped_round_trips_through_the_vmap_codec() {
        let tris = cube(1.0, 0.0);
        let blob = encode_capped(1, "test.m2", &tris).unwrap();
        let decoded = lyracore_shared::vmap::decode(&blob).expect("round trip");
        assert_eq!(decoded.len(), tris.len());
        for (d, t) in decoded.iter().zip(&tris) {
            assert_eq!(d.verts, *t);
        }
    }

    #[test]
    fn encode_capped_errors_instead_of_sharding_an_oversized_mesh() {
        let per_tri = lyracore_shared::vmap::TRI_BYTES;
        let n = MAX_ROW_TRI_BYTES / per_tri + 10;
        let tris: Vec<Tri> = (0..n).map(|i| cube(1.0, i as f32)[0]).collect();
        let err = encode_capped(42, "oversized.m2", &tris).unwrap_err();
        assert!(
            err.to_string().contains("MAX_ROW_TRI_BYTES"),
            "error should name the cap, not silently shard: {err}"
        );
    }

    #[test]
    fn encode_capped_accepts_a_typical_tiny_door_mesh() {
        let tris = cube(1.0, 0.0);
        assert!(encode_capped(1, "door.m2", &tris).is_ok());
    }
}
