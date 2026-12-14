"""Index verified reference recordings and group Tier 1 gameplay differences."""
from collections import defaultdict
import csv
import hashlib
import json
from pathlib import Path
import re
import sys

from generate import D, HERE


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def table(name, columns, rows):
    with (HERE / name).open("w") as stream:
        writer = csv.writer(stream, delimiter="\t", lineterminator="\n")
        writer.writerow(columns.split())
        writer.writerows(rows)


def read(name):
    with (D / name).open() as source:
        return list(csv.DictReader(source, delimiter="\t"))


def reference(name):
    case = D / "cases" / f"{name}.toml"
    path = D / "traces" / f"{name}.json"
    trace = json.loads(path.read_bytes())
    header = trace["header"]
    origin = header["origin"]
    if header["scenario"] != name or header["scenario_sha256"] != digest(case) or origin["kind"] != "golden":
        raise ValueError(f"stale or wrong trace for {name}")
    pins = origin["provenance"]
    packets = trace["packets"]
    phases = {(p["checkpoint"], p["opcode"]) for p in packets}
    entry = int(name.split("_")[2]) if re.fullmatch(r"census_quest_\d+_(delivery|choice_[01])", name) else None
    if entry and not ({("accept", 169), ("complete", 397), ("turn_in", 401)} <= phases and
                      any(p["checkpoint"] == "turn_in" and p["opcode"] == 401 and
                          p["fields"]["entry"]["value"] == entry for p in packets)):
        entry = None
    return (name, digest(case), digest(path), pins["source_commit"], pins["database_commit"], pins["binary_sha256"], entry)


def signature(d):
    path = tuple(d["field_path"])
    if d["checkpoint"] == "opening" or d["rule"] in {"time_tolerance", "wall_clock", "packet_timing"}:
        return None
    if d["opcode"] == 397 and path in {("text",), ("title",)}:
        return None
    if d["opcode"] == 221 and d["checkpoint"] in {"accept", "complete", "turn_in"}:
        return None
    return d["rule"], d["opcode"] or "-", ".".join(path) or "-"


def report(run):
    revision = (run / "revision").read_text().strip()
    traces = [reference(p.stem) for p in sorted((D / "traces").glob("census_*.json"))]
    table("traces.tsv", "id scenario_sha256 trace_sha256 reference database binary_sha256 ordinary_quest", traces)
    clusters = defaultdict(set)
    results = []
    for name, case_hash, trace_hash, *_, quest in traces:
        if not quest:
            continue
        output = run / f"{name}.json"
        if not output.exists():
            results.append((name, quest, "setup_failed" if output.with_suffix(".log").exists() else "pending", 0, 0))
            continue
        data = json.loads(output.read_bytes())
        row, = data["scenarios"]
        assert data["core_commit"] == revision and row["id"] == name and row["scenario_sha256"] == case_hash
        diffs = row["comparison"]["differences"]
        keys = {sig for d in diffs if (sig := signature(d))}
        for violation in row.get("properties", []):
            keys.add(("property", "-", str(violation["property"])))
        for key in keys:
            clusters[key].add(name)
        results.append((name, quest, "fail" if keys else "pass", len(keys), len(diffs)))
    table("results.tsv", "scenario quest verdict signatures raw_differences", results)
    queue = []
    for (rule, op, field), cases in sorted(clusters.items(), key=lambda item: (-len(item[1]), str(item[0]))):
        location = {397: "complete_quest_screen", 401: "choose_reward", 382: "accept_notice",
                    358: "choose_reward", 169: "send_log_changes"}.get(op, "evaluations")
        queue.append((len(cases), rule, op, field, min(cases), "module/src/native/quest.rs::" + location,
                      "src/game/Handlers/QuestHandler.cpp"))
    table("clusters.tsv", "scenarios rule opcode field example suspected_lyra reference", queue)
    completed = [r for r in results if r[2] in ("pass", "fail")]
    passed = sum(r[2] == "pass" for r in completed)
    n = len(completed)
    pct = f"{100*passed/n:.1f}%" if n else "unavailable"
    scope = read("scope.tsv")
    eligible = sum(r["group"] == "ordinary_candidate" for r in scope)
    coordinated = sum(r["group"] == "coordinated" for r in scope)
    distinct = len({r[1] for r in completed})
    headline = f"Ordinary quest transactions {passed}/{n} passed ({pct}) across {distinct} distinct quests."
    print(headline)
    print(f"{len(results)} verified quest traces, {len(queue)} signatures", queue[:3])
    (HERE / "clusters.md").write_text(f"""# Ordinary quest transactions

**{headline}** This is the measured subset on LyraCore `{revision}`. It does not estimate all gameplay.

| Stage | Count |
|---|---:|
| Patch 10 quest entries | {len(scope)} |
| Ordinary candidates | {eligible} |
| Raid or coordinated, separate and unmeasured | {coordinated} |
| Elite, PvP or dungeon, awaiting group review | {len(scope)-eligible-coordinated} |
| Generated ordinary delivery and choice cases | {len(read('delivery.tsv'))+2} |
| Verified ordinary transactions | {len(results)} |
| Replayed transactions | {n} |
| Failed replay setup | {sum(r[2]=='setup_failed' for r in results)} |
| Distinct failing signatures | {len(queue)} |

Each completed accept, completion and reward sequence has one vote. Two choices for the same quest count as two transactions. The only scored activity is questing, with weight 100%. No player-frequency weights are available. Quest queries, controls, refused turn-ins and setup failures earn no credit and stay outside the measured fraction.

[Failures by signature](clusters.tsv) count affected scenarios once per rule, opcode and field path. A scenario may appear in several rows. Locations are investigation leads. [Verdicts](results.tsv) retain raw difference counts. [Trace hashes](traces.tsv) include unscored controls.
""")
    return headline


if __name__ == "__main__":
    report(Path(sys.argv[1]))
