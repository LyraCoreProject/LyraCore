"""Stage the Tier 1 transport in a disposable unified-gameplay worktree."""
from pathlib import Path
import os
import shutil
import subprocess
import sys

from seed import statements

D = Path.home() / ".cache/lyracore-scratch/census"
CORE = D / "core"
BIN = D.parent / "bin"


def original(path):
    return subprocess.check_output(["git", "show", f"HEAD:{path}"], cwd=CORE, text=True)


def stage(ids):
    local = D / "bin"
    local.mkdir(exist_ok=True)
    shutil.copy2(BIN / "argus-tier1", local)
    remote = (BIN / "argus-tier1.remote.sh").read_text()
    start = remote.index("    elif [[ $rc -le 1 ]]")
    end = remote.index("    fi", start)
    remote = remote[:start] + remote[end:]
    remote = remote[:remote.index("  cp conformance/tier1-baseline")] + remote[remote.index('  exit "$status"'):]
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
    rust += "\ngolden_trace_tests! {\n"
    for name in ids:
        assert name.startswith("census_") and name.isidentifier()
        shutil.copy2(D / "traces" / f"{name}.json", fixture)
        shutil.copy2(D / "cases" / f"{name}.toml", fixture)
        seed = {"quest": "quest_transaction", "query": "quest", "cast": "spell_cast",
                "loot": "world_loot", "object": "gameobject", "attack": "corpse",
                "trainer": "trainer", "vendor": "transaction"}.get(name.split("_")[1], "gossip")
        if name.endswith("_delivery"):
            seed = "delivery"
            queries = statements(fixture / f"{name}.toml")
            (fixture / f"{name}.sql").write_text("\n".join(queries))
        rust += f'    fn {name}_matches_its_golden_trace() = run_scenario("{name}", seed_{seed}_world, None);\n'
    (CORE / path).write_text(rust + "}\n")
    run = original("conformance/run")
    (CORE / "conformance/run").write_text(run[:run.index('        command = ["cargo"')] +
        '        return test.returncode\n\nif __name__ == "__main__":\n    sys.exit(main())\n')


if __name__ == "__main__":
    dest, *names = sys.argv[1:]
    stage(names)
    os.execv(D / "bin/argus-tier1", ["argus-tier1", str(CORE), dest, *names])
