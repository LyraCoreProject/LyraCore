"""Index verified reference recordings and group Tier 1 gameplay differences."""
from collections import defaultdict
import csv
import hashlib
import json
from pathlib import Path
import re
import sys

import tomllib
from fractions import Fraction

from generate import D, HERE, db


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def table(name, columns, rows):
    with (HERE / name).open("w") as stream:
        writer = csv.writer(stream, delimiter="\t", lineterminator="\n")
        writer.writerow(columns.split())
        writer.writerows(["-" if v is None else v for v in row] for row in rows)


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
    entry = int(name.split("_")[2]) if re.fullmatch(r"census_quest_\d+_(delivery|collection|choice_[01])", name) else None
    if entry and not transaction(packets, entry):
        entry = None
    if name.startswith("census_chain_"):
        ids = name.split("_")[2:]
        if all(transaction(checkpoints(packets, q), int(q)) for q in ids):
            entry = ",".join(ids)
    return (name, digest(case), digest(path), pins["source_commit"], pins["database_commit"], pins["binary_sha256"], entry)


def checkpoints(records, q):
    prefix = f"q{q}_"
    return [dict(d, checkpoint=d["checkpoint"].removeprefix(prefix)) for d in records
            if d["checkpoint"].startswith(prefix) or not re.match(r"q[0-9]+_", d["checkpoint"])]


def transaction(packets, entry):
    def log_values(phase):
        return [obj["value"]["values"]["value"] for p in packets
                if p["checkpoint"] == phase and p["opcode"] == 169
                for obj in p["fields"]["objects"]["value"] if "values" in obj["value"]]

    def received(phase, opcode):
        return any(p["checkpoint"] == phase and p["opcode"] == opcode and
                   p["fields"]["entry"]["value"] == entry for p in packets)

    return (any(fields.get("field_198", {}).get("value") == entry for fields in log_values("accept"))
            and (received("complete", 397) or (received("complete", 395) and received("offer", 397)))
            and received("turn_in", 401)
            and any(fields.get("field_198", {}).get("value") == 0 for fields in log_values("turn_in")))


def fractional_gain(name, entry, diff):
    if (diff["checkpoint"] != "turn_in" or diff["rule"] != "exact_field"
            or diff["opcode"] != 292 or diff["field_path"] != ["standings", "0", "standing"]
            or diff["actual"]["type"] != "signed" or diff["expected"]["type"] != "signed"
            or abs(diff["actual"]["value"] - diff["expected"]["value"]) != 1):
        return False
    player = tomllib.loads((D / "cases" / f"{name}.toml").read_text())["fixtures"][0]
    packets = checkpoints(json.loads((D / "traces" / f"{name}.json").read_bytes())["packets"], entry)
    replies = [p for p in packets if p["checkpoint"] == "turn_in" and p["stream"]["kind"] == "reply"]
    packet = replies[diff["packet_index"]]
    if packet["opcode"] != 292:
        return False
    index = packet["fields"]["standings"]["value"][0]["value"]["index"]["value"]
    for slot in range(1, 6):
        row = db.execute(f"""SELECT QuestLevel, RewRepValue{slot}, COALESCE(quest_rate, 1)
            FROM (SELECT * FROM quest_template WHERE entry=? AND patch<=10 ORDER BY patch DESC LIMIT 1) q
            JOIN faction f ON f.id=q.RewRepFaction{slot}
            LEFT JOIN reputation_reward_rate r ON r.faction=f.id
            WHERE f.build=(SELECT max(build) FROM faction WHERE id=f.id AND build<=5875)
            AND f.reputation_list_id=?""", (entry, index)).fetchone()
        if row:
            level, amount, rate = row
            penalty = min(4, max(0, player["level"] - level - 5)) if level > 0 else 0
            diplomacy = 110 if player["race"] == "human" and amount > 0 else 100
            gain = Fraction(amount * diplomacy * (5 - penalty), 500) * Fraction(str(rate))
            return gain.denominator != 1
    return False


def signature(d):
    path = tuple(d["field_path"])
    if d["checkpoint"] == "opening" or d["rule"] in {"time_tolerance", "wall_clock", "packet_timing"}:
        return None
    if d["opcode"] == 395 and path in {("title",), ("text",)}:
        return None
    if d["opcode"] == 392 and path in {("title",), ("objectives",), ("details",)}:
        return None
    if d["opcode"] == 397 and path in {("text",), ("title",)}:
        return None
    if d["opcode"] == 221 and d["checkpoint"] in {"accept", "complete", "turn_in"}:
        return None
    return d["rule"], d["opcode"] or "-", ".".join(path) or "-"


def baseline_comparison(completed, traces):
    base = HERE / "baseline/44b43e962"
    with (base / "traces.tsv").open() as source:
        hashes = {r["id"]: r["trace_sha256"] for r in csv.DictReader(source, delimiter="\t")}
    same = {name for name, _, digest, *_ in traces if hashes.get(name) == digest}
    with (base / "results.tsv").open() as source:
        old = {r["scenario"]: r["verdict"] for r in csv.DictReader(source, delimiter="\t")
               if r["verdict"] in ("pass", "fail")}
    pairs = [(old[name], verdict) for name, _, verdict, *_ in completed
             if name in old and name.split("/")[0] in same]
    fixed = pairs.count(("fail", "pass"))
    lost = pairs.count(("pass", "fail"))
    before = sum(a == "pass" for a, _ in pairs)
    return (f"Of {len(old)} completed transactions in the [44b43e962 baseline](baseline/44b43e962/clusters.md), "
            f"{len(pairs)} have a verdict on the identical trace in this run. "
            f"Passes on those traces went from {before} to {before + fixed - lost}. "
            f"{fixed} changed from fail to pass and {lost} from pass to fail.")


def report(run):
    revision = (run / "revision").read_text().strip()
    traces = [reference(p.stem) for p in sorted((D / "traces").glob("census_*.json"))]
    archive, database, executable, world = [line.split()[0] for line in (HERE / "reference.sha256").read_text().splitlines()]
    if any(row[5] != archive or row[4] != "464179081673cfd240f7ffe7f0daf96bca0b5a70" for row in traces):
        raise ValueError("Trace provenance differs from the pinned archives")
    table("traces.tsv", "id scenario_sha256 trace_sha256 reference database binary_sha256 ordinary_quest database_sha256 mangosd_sha256 world_sql_sha256",
          [(*row, database, executable, world) for row in traces])
    if len({row[3:6] for row in traces}) > 1:
        raise ValueError("Reference pins changed. Refresh recordings before combining results.")
    clusters = defaultdict(set)
    results = []
    candidates = {}
    for name, case_hash, trace_hash, *_, quest in traces:
        if not quest:
            continue
        output = run / f"{name}.json"
        for entry in str(quest).split(","):
            key = name if "_choice_" in name else entry
            rank = (output.exists(), name.startswith("census_chain_"))
            if key not in candidates or candidates[key][0] < rank:
                candidates[key] = (rank, name, case_hash, entry)
    for _, name, case_hash, entry in candidates.values():
        output = run / f"{name}.json"
        case_id = f"{name}/q{entry}" if name.startswith("census_chain_") else name
        if not output.exists():
            results.append((case_id, entry, "setup_failed" if output.with_suffix(".log").exists() else "pending", 0, 0))
            continue
        data = json.loads(output.read_bytes())
        row, = data["scenarios"]
        assert data["core_commit"] == revision and row["id"] == name and row["scenario_sha256"] == case_hash
        diffs = checkpoints(row["comparison"]["differences"], entry)
        keys = {sig for d in diffs if (sig := signature(d)) and not fractional_gain(name, entry, d)}
        for violation in row.get("properties", []):
            if violation["property"] == "client_view_consistency" and violation.get("field") == 199:
                keys.add(("client_view_consistency", 169, "field_199"))
            else:
                keys.add(("property", "-", violation["property"]))
        for key in keys:
            clusters[key].add(case_id)
        results.append((case_id, entry, "fail" if keys else "pass", len(keys), len(diffs)))
    table("results.tsv", "scenario quest verdict signatures raw_differences", results)
    queue = []
    for (rule, op, field), cases in sorted(clusters.items(), key=lambda item: (-len(item[1]), str(item[0]))):
        location = {397: "complete_quest_screen", 401: "choose_reward", 382: "accept_notice",
                    358: "choose_reward", 169: "send_log_changes"}.get(op, "evaluations")
        lyra = "module/src/native/quest.rs::" + location
        vm = "src/game/Handlers/QuestHandler.cpp"
        lead = "inspect"
        if op == 169 and field == "field_199":
            lyra = "module/src/native/view.rs::quest_slot"
            vm = "src/game/Objects/Player.cpp:12870"
            lead = "Fresh projection includes item counts absent from the client quest log"
        if op == 169 and field == "objects.0.values.field_199" and rule == "extra_packet":
            lyra = "module/src/native/quest.rs::changed"
            vm = "src/game/Objects/Player.cpp:13949"
            lead = "Intermediate quest log updates when several required stacks are consumed at turn-in"
        if op == 169 and field.endswith(("field_536", "field_537", "field_538", "field_539")):
            lyra = "module/src/native/quest.rs::choose_reward"
            vm = "src/game/Objects/Player.cpp:13088"
            lead = "Core clears the backpack slot before assigning the replacement reward"
        if op == 292:
            lyra = "module/src/reputation.rs::scaled_gain"
            vm = "src/game/Objects/Player.cpp:6351 (CalculateReputationGain)"
            lead = "outside fractional rounding tolerance"
        if op == 392:
            lyra = "crates/lyracore-protocol/src/codec/quest.rs::build_quest_details_raw"
            vm = "src/game/Server/Packets/Quest.cpp:385"
            lead = "zero-filled detail emotes" if field.startswith("emotes.") else "verify follow-up reward fixtures"
        queue.append((len(cases), rule, op, field, min(cases), lyra, vm, lead))
    table("clusters.tsv", "scenarios rule opcode field example suspected_lyra reference lead", queue)
    completed = [r for r in results if r[2] in ("pass", "fail")]
    passed = sum(r[2] == "pass" for r in completed)
    n = len(completed)
    pct = f"{100*passed/n:.1f}%" if n else "unavailable"
    scope = read("scope.tsv")
    eligible = sum(r["group"] == "ordinary_candidate" for r in scope)
    coordinated = sum(r["group"] == "coordinated" for r in scope)
    distinct = len({r[1] for r in completed})
    rejected = sum(1 for row in read("delivery.tsv")
                   if (D / "recordings" / f"{row['id']}.{digest(D / 'cases' / (row['id'] + '.toml'))}").exists()
                   and not (D / "traces" / f"{row['id']}.json").exists())
    headline = f"Ordinary quest transactions {passed}/{n} passed ({pct}) across {distinct} distinct quest{"s" if distinct != 1 else ""}."
    print(headline)
    print(f"{len(results)} verified quest traces, {len(queue)} signatures", queue[:3])
    (HERE / "clusters.md").write_text(f"""# Ordinary quest transactions

**{headline}** This is the measured subset on LyraCore `{revision}`. It does not estimate all gameplay.

{baseline_comparison(completed, traces)}

| Stage | Count |
|---|---:|
| Patch 10 quest entries | {len(scope)} |
| Ordinary candidates | {eligible} |
| Raid or coordinated, separate and unmeasured | {coordinated} |
| Elite, PvP or dungeon, awaiting group review | {len(scope)-eligible-coordinated} |
| Generated collection cases | {len(read('collection.tsv'))} |
| Generated ordinary delivery and choice cases | {len(read('delivery.tsv'))+2} |
| Rejected delivery recordings at the current scenario hash | {rejected} |
| Verified ordinary transactions | {len(results)} |
| Replayed transactions | {n} |
| Failed replay setup | {sum(r[2]=='setup_failed' for r in results)} |
| Distinct failing signatures | {len(queue)} |

A one-point standing difference passes only for fractional gains under the player’s level, Diplomacy and faction rate. Raw counts retain the difference. See vMaNGOS Player.cpp line 6351 for the rounding rule. A separate rate test must check probabilities.

Each completed accept, completion and reward sequence has one vote. Two choices for the same quest count as two transactions. The only scored activity is questing, with weight 100%. No player-frequency weights are available. Quest queries, controls, refused turn-ins and setup failures earn no credit and stay outside the measured fraction.

[Failures by signature](clusters.tsv) count affected scenarios once per rule, opcode and field path. A scenario may appear in several rows. Locations are investigation leads. [Verdicts](results.tsv) retain raw difference counts. [Trace hashes](traces.tsv) include unscored controls.
""")
    return headline


if __name__ == "__main__":
    report(Path(sys.argv[1]))
