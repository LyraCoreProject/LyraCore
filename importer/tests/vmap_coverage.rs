//! `--vmap-prepare-coverage` after a terrain activation that stopped before its coverage refresh.

use std::process::{Command, Output};

use lyracore_shared::terrain::{cell_index, cell_key};
use lyracore_shared::vmap::{encode, TriClass, VmapTri};
use lyracore_test_support::Standalone;
use serde_json::json;

const MAP: u32 = 0;
const AT: (f32, f32) = (-8900.0, -132.0);
const VMAP: u64 = 900;

fn cell() -> (u16, u16) {
    (cell_index(AT.0).unwrap(), cell_index(AT.1).unwrap())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Stages and activates terrain generation `id`: one flat cell at `height`, as the BSATN of the
/// published `game_terrain_cell` columns.
fn terrain(shard: &Standalone, id: u64, height: f32) {
    let (cell_x, cell_y) = cell();
    let mut rows = 1u32.to_le_bytes().to_vec();
    rows.extend(id.to_le_bytes());
    rows.extend(cell_key(MAP, cell_x, cell_y).to_le_bytes());
    rows.extend(145u32.to_le_bytes());
    for _ in 0..145 {
        rows.extend(height.to_le_bytes());
    }
    rows.extend(0.0f32.to_le_bytes());
    rows.push(0);
    rows.extend(0u32.to_le_bytes());
    rows.extend(0u64.to_le_bytes());
    rows.push(1); // liquid_samples = None for a scalar surface
    rows.extend(0u64.to_le_bytes()); // magma
    shard.assert_call(
        "stage_geometry_generation",
        &[
            &id.to_string(),
            "0",
            &MAP.to_string(),
            "1",
            &json!(hex(&[id as u8; 32])).to_string(),
            "\"test\"",
        ],
    );
    shard.assert_call(
        "append_terrain_cells",
        &[&id.to_string(), &json!(hex(&rows)).to_string()],
    );
    shard.assert_call("activate_geometry_generation", &[&id.to_string()]);
}

fn vmap(shard: &Standalone) {
    let (cell_x, cell_y) = cell();
    let blob = encode(&[VmapTri {
        verts: [
            [AT.0, AT.1 - 8.0, 0.0],
            [AT.0, AT.1 + 8.0, 0.0],
            [AT.0, AT.1, 40.0],
        ],
        class: TriClass::M2,
    }]);
    let mut digest = blake3::Hasher::new();
    digest.update(b"lyracore-vmap-manifest-v1");
    digest.update(&cell_key(MAP, cell_x, cell_y).to_le_bytes());
    digest.update(&0u32.to_le_bytes());
    digest.update(&(blob.len() as u32).to_le_bytes());
    digest.update(&blob);
    let id = VMAP.to_string();
    shard.assert_call(
        "stage_vmap_generation",
        &[
            &id,
            &MAP.to_string(),
            "1",
            &blob.len().to_string(),
            &json!(digest.finalize().to_hex().to_string()).to_string(),
            "\"coverage-test\"",
            "\"coverage-test\"",
        ],
    );
    let packed = format!("0,{MAP},{cell_x},{cell_y},{}", hex(&blob));
    shard.assert_call(
        "append_vmap_generation_chunks",
        &[&id, &json!(packed).to_string()],
    );
    shard.assert_call("verify_vmap_generation", &[&id]);
    shard.assert_call("activate_vmap_generation", &[&id]);
}

fn prepare_coverage(shard: &Standalone) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lyracore-importer"))
        .env("LYRACORE_SPACETIME_CONFIG_PATH", shard.cli_config_path())
        .args([
            "--vmap-prepare-coverage",
            &VMAP.to_string(),
            "--apply",
            "--server",
            shard.server(),
            "--db",
            shard.shard_name(),
        ])
        .output()
        .unwrap()
}

fn coverage(shard: &Standalone) -> (Vec<String>, Vec<String>) {
    let column = |query: String, name: &str| {
        shard
            .query_rows(&query)
            .iter()
            .map(|row| row[name].clone())
            .collect()
    };
    (
        column(
            format!("SELECT base_z FROM game_vmap_nav_coverage WHERE generation_id = {VMAP}"),
            "base_z",
        ),
        column(
            format!(
                "SELECT complete FROM game_vmap_nav_coverage_manifest WHERE generation_id = {VMAP}"
            ),
            "complete",
        ),
    )
}

fn succeeded(output: &Output) {
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn preparing_coverage_after_an_interrupted_terrain_refresh_derives_it_from_the_new_heights() {
    let mut shard = Standalone::start("importer-vmap-coverage");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    let (cell_x, cell_y) = cell();
    let navigation = json!([{
        "cell_x": cell_x,
        "cell_y": cell_y,
        "base_z": 0.0,
        "walk": vec![255; lyracore_shared::nav::WALK_BYTES],
        "obs": [],
    }]);
    shard.assert_call(
        "debug_put_navigation_cells",
        &[&MAP.to_string(), &navigation.to_string()],
    );
    terrain(&shard, 1, 10.0);
    vmap(&shard);
    succeeded(&prepare_coverage(&shard));
    assert_eq!(coverage(&shard), (vec!["10".into()], vec!["true".into()]));

    terrain(&shard, 2, 20.0);
    assert_eq!(
        coverage(&shard),
        (vec!["10".into()], vec!["false".into()]),
        "a terrain import that stopped after activation leaves stale rows and an incomplete manifest"
    );
    succeeded(&prepare_coverage(&shard));
    assert_eq!(
        coverage(&shard),
        (vec!["20".into()], vec!["true".into()]),
        "the Operator's preparation clears the stale rows before it derives and finalizes"
    );
}
