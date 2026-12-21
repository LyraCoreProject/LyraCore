use anyhow::{bail, Result};
use lyracore_shared::vmap::{encode, TriClass, VmapTri, HEADER_BYTES, TRI_BYTES};
use std::path::Path;
use wow_dbc::vanilla_tables::game_object_display_info::{
    GameObjectDisplayInfo, GameObjectDisplayInfoKey,
};
use wow_dbc::Indexable;

use crate::dump::{got, parse_table};
use crate::load::{Row, TableLoad};
use crate::nav::Tri;
use crate::world_import::{GO_BUTTON, GO_CHEST, GO_DOOR, GO_GOOBER};

// The model row carries the box-centred radius. The runtime independently
// bounds vertices about the placement origin before applying object scale.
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
    let bytes = HEADER_BYTES + tris.len() * TRI_BYTES;
    if bytes > MAX_ROW_TRI_BYTES {
        bail!(
            "entry {entry} model {model_name} packs to {bytes} bytes, over MAX_ROW_TRI_BYTES ({MAX_ROW_TRI_BYTES})"
        );
    }
    let packed: Vec<VmapTri> = tris
        .iter()
        // GameObjectModel::initialize uses model-local XYZ, then yaw and
        // scale. The MDDF placement transform belongs to static scenery.
        // VMO keeps the M2 vertices and reverses the triangle winding.
        .map(|&[a, b, c]| VmapTri {
            verts: [a, c, b],
            class: TriClass::M2,
        })
        .collect();
    Ok(encode(&packed))
}

struct CollisionTemplate {
    entry: u64,
    display_id: u32,
    size: f32,
}

fn collision_templates(
    dump: &(impl crate::dump::TableRows + ?Sized),
) -> anyhow::Result<Vec<CollisionTemplate>> {
    parse_table(dump, "gameobject_template")?
        .iter()
        .map(|row| -> anyhow::Result<_> {
            let entry: u64 = row.number(got::ENTRY)?;
            let raw_type: u32 = row.number(got::TYPE)?;
            let Ok(stored_type) = u8::try_from(raw_type) else {
                return Ok(None);
            };
            if !matches!(stored_type, GO_DOOR | GO_BUTTON | GO_CHEST | GO_GOOBER) {
                return Ok(None);
            }
            Ok(Some(CollisionTemplate {
                entry,
                display_id: row.number(got::DISPLAY_ID)?,
                size: row.number(got::SIZE)?,
            }))
        })
        .filter_map(Result::transpose)
        .collect::<anyhow::Result<_>>()
}

#[derive(Default)]
struct ModelRows {
    rows: Vec<Row>,
    empty: usize,
    oversized: usize,
    unreadable: usize,
}

impl ModelRows {
    fn add(&mut self, t: &CollisionTemplate, model_name: &str, mesh: Result<Vec<Tri>>) {
        let tris = match mesh {
            Ok(tris) if tris.is_empty() => {
                self.empty += 1;
                eprintln!(
                    "go-models: WARN entry {} model {model_name} produced zero bounding tris, skipping",
                    t.entry
                );
                return;
            }
            Ok(tris) => tris,
            Err(error) => {
                self.unreadable += 1;
                eprintln!(
                    "go-models: WARN entry {} display {} model {model_name} unreadable or malformed, skipping: {error:#}",
                    t.entry, t.display_id
                );
                return;
            }
        };
        let blob = match encode_capped(t.entry, model_name, &tris) {
            Ok(blob) => blob,
            Err(error) => {
                self.oversized += 1;
                eprintln!("go-models: WARN display {} skipped: {error}", t.display_id);
                return;
            }
        };
        let radius = bounding_radius(&tris);
        eprintln!(
            "go-models: entry {} model {model_name}, {} tri(s), radius {radius:.2}",
            t.entry,
            tris.len()
        );
        self.rows.push(
            Row::new()
                .with("entry", t.entry)
                .with("scale", t.size)
                .with("radius", radius)
                .with("blob", blob),
        );
    }

    fn finish(self) -> Result<Vec<Row>> {
        // Empty meshes and models over the row limit cannot supply a collider.
        // Count only usable rows and failed reads before replacing the whole table.
        const MAX_UNREADABLE_PERCENT: usize = 3;
        let eligible = self.rows.len() + self.unreadable;
        if self.unreadable * 100 > eligible * MAX_UNREADABLE_PERCENT {
            bail!(
                "go-models: {} of {eligible} eligible models are unreadable or malformed (more than {MAX_UNREADABLE_PERCENT}%). The client archives are probably damaged. Use an intact client copy.",
                self.unreadable
            );
        }
        Ok(self.rows)
    }
}

/// The `game_go_model` row of each door, button, chest and goober template whose model resolves.
pub(crate) fn model_rows(
    data_dir: &Path,
    dump: &(impl crate::dump::TableRows + ?Sized),
) -> Result<Vec<Row>> {
    let templates = collision_templates(dump)?;
    if templates.is_empty() {
        eprintln!("go-models: no DOOR/BUTTON/CHEST/GOOBER gameobject_template rows in this dump");
        return Ok(Vec::new());
    }

    let mut dbc_chain = crate::dbc::open_chain(data_dir)?;
    let display_info: GameObjectDisplayInfo = crate::dbc::read_table(&mut dbc_chain)?;
    let mut geo_chain = crate::collision::open_geometry_chain(data_dir)?;

    let mut models = ModelRows::default();
    let (mut skipped_missing_display, mut skipped_wmo) = (0u32, 0u32);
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
                 (M2-only slice — WMO parsing is out of scope)",
                t.entry, t.display_id
            );
            skipped_wmo += 1;
            continue;
        }
        let mesh = crate::nav::m2_tris(&mut geo_chain, model_name);
        models.add(t, model_name, mesh);
    }

    eprintln!(
        "go-models: {}/{} DOOR/BUTTON/CHEST/GOOBER template(s) resolved ({skipped_missing_display} missing \
         display, {skipped_wmo} WMO skipped, {} oversized, {} empty, {} unreadable or malformed)",
        models.rows.len(),
        templates.len(),
        models.oversized,
        models.empty,
        models.unreadable,
    );
    models.finish()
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
    if rows.is_empty() && collision_templates(&dump)?.is_empty() {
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
        let templates = collision_templates(&source).unwrap();
        assert_eq!(templates.len(), 1);
        assert_eq!(templates[0].entry, 7);
        assert_eq!(templates[0].display_id, 2);
        assert_eq!(templates[0].size, 1.0);
    }

    #[test]
    fn chest_and_goober_models_join_doors_and_buttons_but_fishing_holes_do_not() {
        use crate::world_source::{sqlite_fixture, FixtureTable};
        use rusqlite::types::Value::Integer as N;
        let row = |kind| {
            [
                ("entry", N(100 + kind)),
                ("patch", N(10)),
                ("type", N(kind)),
                ("displayId", N(5)),
                ("size", N(1)),
            ]
        };
        let source = sqlite_fixture(&[FixtureTable {
            name: "gameobject_template",
            columns: &[
                ("entry", "INTEGER"),
                ("patch", "INTEGER"),
                ("type", "INTEGER"),
                ("displayId", "INTEGER"),
                ("size", "REAL"),
            ],
            key: &["entry", "patch"],
            rows: &[&row(0), &row(1), &row(3), &row(10), &row(25)],
        }])
        .unwrap();
        let entries: Vec<_> = collision_templates(&source)
            .unwrap()
            .into_iter()
            .map(|t| t.entry)
            .collect();
        assert_eq!(entries, [100, 101, 103, 110]);
    }

    #[test]
    fn bounding_radius_reaches_the_farthest_vertex_from_the_box_centre() {
        assert!((bounding_radius(&cube(2.0, 5.0)) - 8f32.sqrt()).abs() < 1e-6);
        let right_triangle = [[0.0, 0.0, 0.0], [6.0, 0.0, 0.0], [0.0, 0.0, 8.0]];
        assert_eq!(bounding_radius(&[right_triangle]), 5.0);
    }

    #[test]
    fn dynamic_m2_preserves_local_xyz_and_uses_vmo_winding() {
        use lyracore_shared::vmap::{decode, segment_tri_hit, supports_walking};
        let face = [[0.25, -0.3, 0.0], [0.25, 0.3, 0.0], [0.25, 0.0, 2.4]];
        let floor = [[0., 0., 2.], [1., 0., 2.], [0., 1., 2.]];
        let blob = encode_capped(1, "test.m2", &[face, floor]).unwrap();
        let decoded = decode(&blob).unwrap();
        assert_eq!(decoded.len(), 2);
        for (tri, [a, b, c]) in decoded.iter().zip([face, floor]) {
            assert_eq!(tri.verts, [a, c, b]);
        }
        let hit = segment_tri_hit([-1., 0., 1.], [1., 0., 1.], decoded[0].verts).unwrap();
        assert!((hit - 0.625).abs() < 0.00001);
        for normal in [[0., 0., 1.], [0., 0., -1.]] {
            assert!(supports_walking(normal, [0., 0., 1.]));
        }
    }

    #[test]
    fn one_oversized_or_unreadable_mesh_does_not_discard_other_models() {
        let template = CollisionTemplate {
            entry: 42,
            display_id: 7,
            size: 1.0,
        };
        let large = vec![cube(1.0, 0.0)[0]; 622];
        assert_eq!(HEADER_BYTES + large.len() * TRI_BYTES, 27_995);
        let mut models = ModelRows::default();
        models.add(&template, "large.m2", Ok(large));
        models.add(&template, "empty.m2", Ok(vec![]));
        models.add(&template, "bad.m2", Err(anyhow::anyhow!("bad mesh")));
        models.add(&template, "door.m2", Ok(cube(1.0, 0.0)));
        assert_eq!(models.oversized, 1);
        assert_eq!(models.empty, 1);
        assert_eq!(models.unreadable, 1);
        assert_eq!(models.rows.len(), 1);
    }

    #[test]
    fn collision_import_accepts_three_percent_unreadable_models() {
        let models = ModelRows {
            rows: vec![Row::new(); 97],
            unreadable: 3,
            oversized: 2,
            empty: 463,
        };
        assert_eq!(models.finish().unwrap().len(), 97);
    }

    #[test]
    fn collision_import_rejects_more_than_three_percent_even_with_many_empty_meshes() {
        let models = ModelRows {
            rows: vec![Row::new(); 96],
            unreadable: 3,
            oversized: 2,
            empty: 463,
        };
        let error = models.finish().unwrap_err().to_string();
        assert!(error.contains("3 of 99 eligible models"), "{error}");
        assert!(error.contains("probably damaged"), "{error}");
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
