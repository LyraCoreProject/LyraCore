"""Audit timed, single-player reference pairs. The clock file contains send offsets only."""
import csv
import hashlib
import json
import sqlite3
import sys
import tomllib
from collections import Counter
from pathlib import Path

from amounts import amounts
from calibration import inspect
from timer_trial import effects, timeline, timers


def recording(folder, key, side, row, db):
    prefix = folder / f"{key}.{side}"
    recipe = Path(f"{prefix}.toml")
    case = tomllib.loads(recipe.read_text())
    path = Path(f"{prefix}.json")
    trace = json.loads(path.read_bytes())
    clock = json.loads(Path(f"{prefix}.clock").read_bytes())
    assert case["id"] == key == row["scenario"]
    assert list(clock) == [step["id"] for step in case["steps"]]
    facts, errors = inspect(path, recipe, row, db, trace)
    events, _ = timeline(trace, case, clock)
    times = [t for t, _, _, _ in events]
    if None in times or times != sorted(times):
        raise ValueError(f"broken receipt clock for {key} {side}")
    player = trace["header"]["character_guid"]
    created = {obj["guid"] for _, phase, op, fields in events if phase == "opening" and op == 169
               for obj in fields.get("objects", []) if obj.get("values", {}).get("field_3") == int(row["entry"])}
    if len(created) != 1:
        raise ValueError(f"expected one visible actor for {key} {side}")
    actor, = created
    reaction = next((ms for ms, _, op, f in events
                     if op == 316 and f.get("guid") == actor and f.get("reaction") == 2), None)
    attack = next((ms for ms, _, op, f in events if op == 323 and f.get("attacker") == actor
                   and f.get("victim") == player), None)
    if any(op in (794, 772) and f.get("guid") == player for _, _, op, f in events):
        errors.append("unchecked movement timeout")
    if not effects(db, case, trace):
        errors.append("guaranteed loot")
    violations, counts = amounts(db, case, trace)
    errors.extend(violations)
    checks = timers(db, case, trace, clock)
    errors.extend(result for result in checks if result != "clear")
    origin = clock["aggro"] - min(clock.values())
    return facts, errors, [
        "approach" if origin else "pull", len(times),
        reaction + origin if reaction is not None else "-",
        attack + origin if attack is not None else "-",
        ",".join(checks) or "-", counts["damage"], counts["special"],
        trace["header"]["scenario_sha256"], hashlib.sha256(path.read_bytes()).hexdigest(),
    ]


def run(folder, frame, world, output):
    db = sqlite3.connect(f"file:{world}?mode=ro&immutable=1", uri=True)
    db.row_factory = sqlite3.Row
    with frame.open() as handle:
        rows = {r["scenario"]: r for r in csv.DictReader(handle, delimiter="\t")}
    totals = Counter()
    with output.open("w") as handle:
        writer = csv.writer(handle, delimiter="\t", lineterminator="\n")
        writer.writerow(["draw", "pair", "side", "issues", "method", "timed packets",
                         "316 ms", "323 ms", "slots", "damage", "special", "recipe", "capture"])
        for path in sorted(folder.glob("census_creature_*.first.toml")):
            key = path.name.split(".")[0]
            rows_for_key = [recording(folder, key, side, rows[key], db) for side in ("first", "repeat")]
            if rows_for_key[0][0] != rows_for_key[1][0]:
                rows_for_key[0][1].append("invariant difference")
            errors = [issue for _, issues, _ in rows_for_key for issue in issues]
            verdict = "clear"
            if errors:
                verdict = "unresolved" if all(x.startswith("unchecked") for x in errors) else "rejected"
            totals[verdict] += 1
            for side, (_, issues, report) in zip(("first", "repeat"), rows_for_key):
                writer.writerow([rows[key]["order"], verdict, side, ",".join(issues) or "-", *report])
    print(dict(totals))


if __name__ == "__main__":
    run(*map(Path, sys.argv[1:]))
