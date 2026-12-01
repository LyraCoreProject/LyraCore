mod support;

use std::path::Path;
use std::process::{Command, Output};

use lyracore_test_support::Standalone;
use serde_json::json;
use support::output_text;

const PACKAGE_GRANT: u64 = 13_000_001;

fn import(shard: &Standalone, source: &Path, packages: Option<&Path>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lyracore-importer"));
    command
        .env("LYRACORE_SPACETIME_CONFIG_PATH", shard.cli_config_path())
        .args([
            "--dump",
            source.to_str().unwrap(),
            "--family",
            "globals",
            "--world-profile",
            "full-world",
            "--source-sha",
            "1111111111111111111111111111111111111111",
            "--apply",
            "--server",
            shard.server(),
            "--db",
            shard.shard_name(),
        ]);
    if let Some(packages) = packages {
        command.arg("--packages").arg(packages);
    }
    command.output().unwrap()
}

fn grants(shard: &Standalone) -> Vec<String> {
    let mut grants: Vec<String> = shard
        .query_rows("SELECT id, spell_id FROM game_createinfo_spell")
        .into_iter()
        .map(|row| format!("{}:{}", row["id"], row["spell_id"]))
        .collect();
    grants.sort();
    grants
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_globals_reimport_replaces_package_grants_until_package_replay_restores_them() {
    let mut shard = Standalone::start("globals-reimport");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    let source = shard.cli_config_path().with_file_name("globals.sqlite");
    support::world_source(&source)
        .execute_batch("INSERT INTO playercreateinfo_spell (race,class,spell,build_min,build_max) VALUES (1,1,133,0,5875);")
        .unwrap();
    let artifact = json!({"version":1,"package":"grants","source_hash":"1".repeat(64),"claims":[{
        "table":"game_createinfo_spell","key":{"id":PACKAGE_GRANT},"operation":"insert",
        "fields":{"race":{"type":"u8","value":1},"class":{"type":"u8","value":1},"spell_id":{"type":"u32","value":6788}},
    }]});
    shard.assert_call(
        "apply_package_deltas",
        &[r#""globals""#, &json!(artifact.to_string()).to_string()],
    );

    let output = import(&shard, &source, None);
    assert!(output.status.success(), "{}", output_text(&output));
    assert_eq!(grants(&shard), ["1:133"]);

    let packages = source.with_file_name("packages");
    let generated = packages.join("grants/data/.generated");
    std::fs::create_dir_all(&generated).unwrap();
    std::fs::write(generated.join("globals.json"), artifact.to_string()).unwrap();
    let output = import(&shard, &source, Some(&packages));
    assert!(output.status.success(), "{}", output_text(&output));
    assert_eq!(grants(&shard), ["13000001:6788", "1:133"]);
}
