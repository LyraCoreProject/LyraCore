mod support;

use lyracore_shared::terrain::cell_key;
use lyracore_shared::vmap::{encode, TriClass, VmapTri};
use support::Standalone;

const MAP: u32 = 0;
const CELL: u16 = 511;
const FIRST: u64 = 7_001;
const SECOND: u64 = 7_002;

const GENERATION_TABLES: [&str; 5] = [
    "game_vmap_generation_chunk",
    "game_vmap_generation_receipt",
    "game_vmap_indoor_cell",
    "game_vmap_nav_coverage",
    "game_vmap_nav_coverage_manifest",
];

fn indoor_wall_at(x: f32) -> Vec<u8> {
    encode(&[VmapTri {
        verts: [[x, 5.0, -5.0], [x, 15.0, -5.0], [x, 10.0, 10.0]],
        class: TriClass::Wmo {
            group_id: 1,
            mogp_flags: 0,
        },
    }])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn import_generation(shard: &Standalone, generation_id: u64, blob: &[u8]) {
    let key = cell_key(MAP, CELL, CELL);
    let mut manifest = blake3::Hasher::new();
    manifest.update(b"lyracore-vmap-manifest-v1");
    manifest.update(&key.to_le_bytes());
    manifest.update(&0u32.to_le_bytes());
    manifest.update(&(blob.len() as u32).to_le_bytes());
    manifest.update(blob);
    let id = generation_id.to_string();
    shard.assert_call(
        "stage_vmap_generation",
        &[
            &id,
            &MAP.to_string(),
            "1",
            &blob.len().to_string(),
            &manifest.finalize().to_hex(),
            "fixture-client",
            &format!("fixture-selection-{generation_id}"),
        ],
    );
    shard.assert_call(
        "append_vmap_generation_chunks",
        &[&id, &format!("0,{MAP},{CELL},{CELL},{}", hex(blob))],
    );
    shard.assert_call("verify_vmap_generation", &[&id]);
    shard.assert_call(
        "prepare_vmap_nav_coverage",
        &[&id, &format!(r#"[{{"cell_x":{CELL},"cell_y":{CELL}}}]"#)],
    );
    shard.assert_call("finalize_vmap_nav_coverage", &[&id]);
    shard.assert_call("activate_vmap_generation", &[&id]);
}

fn rows_of(shard: &Standalone, generation_id: u64) -> Vec<(&'static str, usize)> {
    GENERATION_TABLES
        .iter()
        .map(|table| {
            let rows = shard.query_rows(&format!(
                "SELECT * FROM {table} WHERE generation_id = {generation_id}"
            ));
            (*table, rows.len())
        })
        .collect()
}

fn generation_state(shard: &Standalone, generation_id: u64) -> Option<String> {
    shard
        .query_rows(&format!(
            "SELECT state FROM game_vmap_generation WHERE id = {generation_id}"
        ))
        .first()
        .map(|row| row["state"].clone())
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_superseded_generation_is_removed_by_discard_and_queries_answer_from_its_successor() {
    let mut shard = Standalone::start("vmap-generation-removal");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);

    import_generation(&shard, FIRST, &indoor_wall_at(10.0));
    assert!(
        rows_of(&shard, FIRST).iter().all(|(_, rows)| *rows > 0),
        "the first generation must hold a row in every vmap table: {:?}",
        rows_of(&shard, FIRST)
    );
    import_generation(&shard, SECOND, &indoor_wall_at(12.0));
    assert_eq!(generation_state(&shard, FIRST).as_deref(), Some("3"));

    shard.assert_call("discard_vmap_generation", &[&FIRST.to_string()]);
    assert_eq!(generation_state(&shard, FIRST), None);
    assert_eq!(
        rows_of(&shard, FIRST),
        GENERATION_TABLES.map(|table| (table, 0)).to_vec()
    );
    assert!(rows_of(&shard, SECOND).iter().all(|(_, rows)| *rows > 0));
    shard.assert_call("discard_vmap_generation", &[&FIRST.to_string()]);

    shard.assert_call("debug_vmap_ray", &["0", "8", "10", "1", "16", "10", "1"]);
    let logs = shard.module_logs(200);
    let logs = String::from_utf8_lossy(&logs.stdout);
    let ray = logs
        .lines()
        .rfind(|line| line.contains("vmap ray (8.0,10.0,1.0)"))
        .expect("the ray probe logs its hits");
    assert!(
        ray.contains("collision=Some([12.0, 10.0, 1.0])"),
        "the ray must stop at the second generation's wall: {ray}"
    );
}
