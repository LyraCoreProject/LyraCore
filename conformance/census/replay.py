"""Stage the Tier 1 transport in a disposable unified-gameplay worktree."""
from pathlib import Path
import os
import shutil
import subprocess
import sys

from seed import session

D = Path.home() / ".cache/lyracore-scratch/census"
CORE = D / "core"
BIN = D.parent / "bin"


def original(path):
    return subprocess.check_output(["git", "show", f"HEAD:{path}"], cwd=CORE, text=True)


def stage(ids):
    local = D / "bin"
    local.mkdir(exist_ok=True)
    client = (BIN / "argus-tier1").read_text()
    client = client.replace("${id}_matches_its_golden_trace(", "census_matches_its_golden_trace(")
    launcher = local / "argus-tier1"
    launcher.write_text(client)
    launcher.chmod(0o700)
    remote = (BIN / "argus-tier1.remote.sh").read_text()
    start = remote.index("    elif [[ $rc -le 1 ]]")
    end = remote.index("    fi", start)
    remote = remote[:start] + remote[end:]
    remote = remote[:remote.index("  cp conformance/tier1-baseline")] + remote[remote.index('  exit "$status"'):]
    start = remote.index('  say "building the disposable Module"')
    remote = remote[:start] + Path(__file__).with_name("build.sh").read_text() + remote[remote.index("  status=0", start):]
    assert "regenerate" not in remote
    (local / "argus-tier1.remote.sh").write_text(remote)
    fixture = CORE / "census-input"
    fixture.mkdir(exist_ok=True)
    for old in fixture.glob("census_*"):
        old.unlink()
    path = "module/tests/conformance/tier1.rs"
    rust = original(path)
    needle = "let golden = catalogue::get(id)?;"
    assert needle in rust
    rust = rust.replace(needle, '''let golden = if id.starts_with("census_") {
        let input = core_root().join("census-input");
        wire_client::trace::GoldenTrace::new(
            &std::fs::read_to_string(input.join(format!("{id}.toml")))?,
            wire_client::trace::Trace::parse(&std::fs::read(input.join(format!("{id}.json")))?)?,
        )?
    } else {
        catalogue::get(id)?
    };''', 1)
    rust = rust.replace('let report = serde_json::to_string_pretty(comparison)?;',
                        'if id.starts_with("census_") { return Ok(()); }\n    let report = serde_json::to_string_pretty(comparison)?;', 1)
    rust += """
fn seed_delivery_world(shard: &Standalone, scenario: &wire_client::scenario::Scenario) -> Result<()> {
    seed_quest_transaction_world(shard, scenario)?;
    let file = core_root().join("census-input").join(format!("{}.sql", scenario.id));
    for statement in std::fs::read_to_string(file)?.lines() {
        shard.assert_sql(statement);
    }
    Ok(())
}
"""
    rust = rust.replace("shard.publish_module();", 'shard.publish_module_bytes(&std::fs::read(std::env::var("CENSUS_WASM")?)?);', 1)
    rust += """
#[test]
#[ignore = "Runs in the census lane"]
fn census_matches_its_golden_trace() -> Result<()> {
    let id = std::env::var("CENSUS_ID")?;
    let seed = if id.ends_with("_delivery") || id.ends_with("_collection") || id.starts_with("census_chain_") {
        seed_delivery_world
    } else {
        seed_quest_transaction_world
    };
    run_scenario(&id, seed, None)
}
"""
    for name in ids:
        assert name.startswith("census_") and name.isidentifier()
        shutil.copy2(D / "traces" / f"{name}.json", fixture)
        shutil.copy2(D / "cases" / f"{name}.toml", fixture)
        if name.endswith(("_delivery", "_collection")) or name.startswith("census_chain_"):
            queries = session(fixture / f"{name}.toml")
            (fixture / f"{name}.sql").write_text("\n".join(queries))
    (CORE / path).write_text(rust)
    run = original("conformance/run")
    start = run.index('                ["cargo", "test"')
    end = run.index("                cwd=root", start)
    run = run[:start] + '''                [os.environ["CENSUS_TEST"], tier1_test("census"), "--ignored", "--exact", "--test-threads=1"],
''' + run[end:]
    run = run.replace("cwd=root, env=environment", 'cwd=root / "module", env=dict(environment, CENSUS_ID=args.scenario)')
    (CORE / "conformance/run").write_text(run[:run.index('        command = ["cargo"')] +
        '        return test.returncode\n\nif __name__ == "__main__":\n    sys.exit(main())\n')


if __name__ == "__main__":
    dest, *names = sys.argv[1:]
    stage(names)
    os.execv(D / "bin/argus-tier1", ["argus-tier1", str(CORE), dest, *names])
