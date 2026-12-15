"""Replay the recorded sample on Argus using the census machine's private adapters."""
import argparse
import csv
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path.home() / ".cache/lyracore-scratch/census"
SAMPLE = ROOT / "objects"
TOOLS = ROOT / "pub/conformance/census"
os.chdir(ROOT)
os.environ["TMPDIR"] = str(ROOT)
sys.path[:0] = [str(SAMPLE), str(TOOLS), str(ROOT)]

import pack_check
import measure
import adapter
import limits
import replay
import report

CAPTURE = """
    if matches!(id, "census_object_259" | "census_object_21042") {
        let input = core_root().join("census-input").join(format!("{id}.toml"));
        let mut header = wire_client::trace::Header::candidate(
            &std::fs::read_to_string(input)?, "diagnostic".to_owned(), recorded_at,
        )?;
        header.character_guid = transport.character_guid();
        let trace = wire_client::trace::Trace::record(header, &observations)?;
        let out = PathBuf::from(std::env::var("OBJECT_PACKETS")?);
        std::fs::write(out.join(format!("{id}.packets.json")), serde_json::to_vec(&trace)?)?;
    }
"""


# The reference completes its cinematic before the staged login. Map 449 has
# no ADT tiles, so the returning player can only resolve its linked zone.
CHAIR_LOGIN = """
    let seed = core_root().join("census-input").join(format!("{id}.sql"));
    let statements = std::fs::read_to_string(seed)?;
    if let Some(map) = statements.lines().find_map(|line| line.strip_prefix("seat-map ")) {
        let guid = transport.character_guid();
        let bindings = transport.fixture_guids();
        shard.assert_call("debug_logout_character", &[&guid.to_string()]);
        drop(transport);
        shard.assert_sql(&format!("UPDATE game_character SET played_total_secs = 1 WHERE guid = {guid}"));
        shard.assert_sql(&format!("INSERT INTO game_character_explored (id,character_guid,area_bit,area_id,experience) VALUES (501,{guid},125,9,0)"));
        shard.assert_sql("DELETE FROM game_map WHERE id = 449");
        shard.assert_sql(map);
        transport = OperatorTransport::connect(&shard, guid, bindings)?;
        let players = shard.query_rows("SELECT cinematic_active FROM game_native_player");
        ensure!(players.len() == 1 && players[0]["cinematic_active"] == "false", "active cinematic on reconnect");
        let explored = shard.query_rows(&format!("SELECT area_bit FROM game_character_explored WHERE character_guid = {guid}"));
        ensure!(explored.len() == 1 && explored[0]["area_bit"] == "125", "unexpected pre-seat exploration {explored:?}");
    }
"""


def chair_pack(path):
    seed = path.read_text()
    if seed.splitlines().count("seat-terrain") != 1 or "(2918,449,0,989," not in seed:
        raise ValueError(f"Unexpected chair seed in {path}")
    row = (
        "seat-map INSERT INTO game_map (id,internal_name,name,map_type,linked_zone,parent,"
        "player_limit,reset_delay,ghost_entrance_map,ghost_entrance_x,ghost_entrance_y,script_name) "
        "VALUES (449,'AlliancePVPBarracks','Champions'' Hall',0,2918,0,0,0,-1,0.0,0.0,'')"
    )
    path.write_text(seed.replace("seat-terrain", row))


def inputs(run):
    for folder in ("cases", "traces"):
        (run / folder).mkdir()
    with (TOOLS / "objects/final.tsv").open() as stream:
        expected = {
            f"census_object_{row['entry']}": row
            for row in csv.DictReader(stream, delimiter="\t")
            if row["trace_sha256"] != "-"
        }
    selected = {}
    for base in (SAMPLE, SAMPLE / "alt", SAMPLE / "last"):
        report.D = base
        for trace in sorted((base / "traces").glob("census_object_*.json")):
            key = trace.stem
            ref = report.reference(key)
            if key not in expected or ref[2] != expected[key]["trace_sha256"]:
                raise ValueError(f"Trace outside sample 1 or changed since scoring: {key}")
            if ref[3:6] != (
                "d9173eca3ea08dd985c52dabbcc826898d1d0b77",
                "464179081673cfd240f7ffe7f0daf96bca0b5a70",
                "6fadf9dd692fdffccec1ad75aea15ff3e8d75b92a162f750f6affc9da6fd7d88",
            ):
                raise ValueError(f"Unexpected reference revision for {key}")
            selected[key] = base

    if expected.keys() != selected.keys():
        raise ValueError(f"Missing traces {expected.keys() - selected.keys()}")
    ready = []
    with (run / "inventory.tsv").open("w") as stream:
        writer = csv.writer(stream, delimiter="\t", lineterminator="\n")
        writer.writerow(["scenario", "source", "admission"])
        for key, base in selected.items():
            case = base / "cases" / f"{key}.toml"
            status = "ready"
            try:
                if key == "census_object_179558":
                    raise ValueError("missing event script 7496 and spawn 40135")
                measure.fixture(case)
            except ValueError as error:
                status = f"blocked {error}"
            else:
                ready.append(key)
                shutil.copy2(case, run / "cases")
                shutil.copy2(base / "traces" / f"{key}.json", run / "traces")
            writer.writerow([key, base.name, status])
    required = {key for key, row in expected.items() if row["status"] in ("pass", "mismatch")}
    if required - set(ready):
        raise ValueError(f"Missing dependencies for scored cases {required - set(ready)}")
    return ready


def stage(run, sha):
    core = run / "core"
    subprocess.run(["git", "-C", ROOT / "pub", "worktree", "add", "--detach", core, sha], check=True)
    measure.O = adapter.O = replay.D = run
    measure.CORE = sha
    replay.CORE = core
    (run / "wire").symlink_to(SAMPLE / "wire")
    keys = inputs(run)
    build = (TOOLS / "build.sh").read_text()
    transport = (SAMPLE / "transport.sh").read_text()
    key = next(line for line in transport.splitlines() if line.startswith("key="))
    build = re.sub(r"(?m)^adapter=.*$", key.replace("key=", "adapter=", 1), build)
    build = build.replace('$cache/$revision-$adapter', '$cache/$revision-object-$adapter')
    build = build.replace('  if ! mkdir "$cache/$revision.attempt"; then',
                          '  if [[ ! -s $CENSUS_WASM ]] && ! mkdir "$cache/$revision.attempt"; then')
    (run / "transport.sh").write_text(
        'export OBJECT_PACKETS="$out" CENSUS_CAPTURE="$out"\n' + build + "\n" + transport[transport.index("admit_comparison()"):]
    )
    measure.prepare(keys)
    test = core / "module/tests/conformance/tier1.rs"
    src = test.read_text()
    start = src.index('    if id == "census_object_21042" {')
    end = src.index("\n    }", start) + 6
    src = src[:start] + CAPTURE + src[end:]
    for key in keys:
        if measure.cases[int(key.split("_")[-1])]["recipe"] == "chair":
            chair_pack(core / "census-input" / f"{key}.sql")
    start = src.index('        } else if statement == "seat-terrain" {')
    end = src.index("        } else {", start)
    src = src[:start] + '        } else if statement.starts_with("seat-map ") {\n            continue;\n' + src[end:]
    verify = """
    let players = shard.query_rows("SELECT cinematic_active FROM game_native_player");
    ensure!(
        players.len() == player_count && players.iter().all(|row| row["cinematic_active"] == "false"),
        "cinematic setup failed for {id}: {players:?}"
    );
"""
    single = "    let observations = runner::run_on(golden.scenario(), &mut transport)?;"
    multi = "    let observations = runner::run_multi_on(golden.scenario(), &mut transport)?;"
    assert src.count(single) == 1 and multi in src
    setup = """
    transport.send(0xfc, &[])?;
    let player_count = 1;
""" + verify + CHAIR_LOGIN
    group = """
    let actors = transport.character_guids();
    let player_count = actors.len();
    for actor in actors.keys() {
        wire_client::runner::MultiTransport::send(&mut transport, actor, 0xfc, &[])?;
    }
""" + verify
    src = pack_check.prepare(run, sha, keys, src)
    test.write_text(src.replace(single, setup + single).replace(multi, group + multi, 1))
    remote = run / "bin/argus-tier1.remote.sh"
    subprocess.run(["bash", "-n", remote], check=True)
    assert remote.read_text().count("with-build-slot") >= 2
    print(f"{len(keys)} ready in {run}", flush=True)


def order(trace, entry):
    events = []
    for packet in trace["packets"]:
        if packet["checkpoint"] != "accept":
            continue
        if packet["opcode"] != 169:
            events.append(str(packet["opcode"]))
            continue
        for obj in packet["fields"]["objects"]["value"]:
            fields = obj["value"]
            values = {k: v["value"] for k, v in fields["values"]["value"].items()}
            guid = fields["guid"]["value"]
            if (
                guid >> 24 == ((0xf110 << 24) | entry)
                and values.get("field_19") == 0
                and values.get("field_24") == 100
            ):
                events.append("refresh")
            if values.get("field_3") == {259: 2625, 21042: 5950}[entry] and fields["kind"]["value"] in (2, 3):
                events.append("item")
            if "field_198" in values:
                events.append("quest")
    return events


def refresh_first(events):
    return (
        events.count("refresh") == events.count("item") == 1
        and events.index("refresh") < events.index("item")
    )


def summarize(run, sha):
    missing = []
    with (run / "summary.tsv").open("w") as stream:
        writer = csv.writer(stream, delimiter="\t", lineterminator="\n")
        writer.writerow(["scenario", "differences", "properties"])
        for case in sorted((run / "cases").glob("*.toml")):
            result = run / "results" / (case.stem + ".json")
            if not result.exists():
                missing.append(case.stem)
                continue
            check = run / "core/census-input" / f"{case.stem}.check"
            readback = run / "results" / f"{case.stem}.readback"
            expected = {t: len(ids) for t, (_, ids) in json.loads(check.read_bytes()).items()}
            if not readback.exists() or dict(json.loads(readback.read_bytes())) != expected:
                missing.append(readback.name)
                continue
            data = json.loads(result.read_bytes())
            row, = data["scenarios"]
            if data["core_commit"] != sha or row["scenario_sha256"] != report.digest(case) or row["id"] != case.stem:
                raise ValueError(f"Stale report {result}")
            if not row.get("comparison"):
                missing.append(case.stem)
                continue
            writer.writerow([case.stem, len(row["comparison"]["differences"]), len(row["properties"])])
    comparisons = {}
    for entry in (21042, 259):
        key = f"census_object_{entry}"
        ref = order(json.loads((run / "traces" / f"{key}.json").read_bytes()), entry)
        packets = run / "results" / f"{key}.packets.json"
        if not packets.exists():
            missing.append(packets.name)
            continue
        actual = order(json.loads(packets.read_bytes()), entry)
        if not refresh_first(ref):
            raise ValueError(f"Unrecognized reference order for {key}")
        comparisons[key] = {
            "reference": ref,
            "core": actual,
            "refresh_before_item": refresh_first(actual),
            "same_order": ref == actual,
        }
        print(key, comparisons[key])
    (run / "order.json").write_text(json.dumps(comparisons, indent=2) + "\n")
    if missing:
        raise SystemExit(f"Incomplete reports {missing}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("commit")
    parser.add_argument("--stage-only", action="store_true")
    parser.add_argument("--prepare", type=Path, help=argparse.SUPPRESS)
    args = parser.parse_args()
    limits.resources()
    if not re.fullmatch("[0-9a-f]{7,40}", args.commit):
        parser.error("Specify a Core commit hash")
    git = ["git", "-C", ROOT / "pub"]
    ref = args.commit + "^{commit}"
    if subprocess.run([*git, "cat-file", "-e", ref], stderr=subprocess.DEVNULL).returncode:
        subprocess.run([*git, "fetch", "origin", args.commit], check=True)
    sha = subprocess.check_output([*git, "rev-parse", ref], text=True).strip()
    if args.prepare:
        stage(args.prepare, sha)
        return
    with limits.lock("replay"):
        run = Path(tempfile.mkdtemp(prefix=f"diagnostic-{sha[:9]}-", dir=SAMPLE))
        print(run, flush=True)
        subprocess.run([ROOT.parent / "bin/local-heavy", sys.executable, Path(__file__).resolve(), sha, "--prepare", run], check=True)
        if args.stage_only:
            return
        os.environ.update(ARGUS_TIER1_JOBS="1", ARGUS_TIER1_TIMEOUT="4800")
        keys = sorted(case.stem for case in (run / "cases").glob("*.toml"))
        cmd = [run / "bin/argus-tier1", run / "core", run / "results", *keys]
        rc = limits.invoke(cmd, run / "run.log")
        if not (run / "results").is_dir():
            raise SystemExit(f"Argus failed before replay. See {run / 'run.log'}")
        summarize(run, sha)
        raise SystemExit(rc)


if __name__ == "__main__":
    main()
