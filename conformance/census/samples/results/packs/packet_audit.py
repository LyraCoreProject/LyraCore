"""Run observable predicates on both retained reference traces, without rerolling."""
import csv
import json
import sqlite3
import sys
import tomllib
from collections import Counter
from pathlib import Path

from amounts import amounts
from calibration import inspect
from timer_trial import effects, timers


def audit(folder, frame, world, output):
    db = sqlite3.connect(f"file:{world}?mode=ro&immutable=1", uri=True)
    db.row_factory = sqlite3.Row
    with frame.open() as handle:
        rows = {r["scenario"]: r for r in csv.DictReader(handle, delimiter="\t")}
    with output.open("w") as handle:
        writer = csv.writer(handle, delimiter="\t", lineterminator="\n")
        writer.writerow(["scenario", "result", "first", "repeat", "slot checks"])
        for sample, expected in (("creature", 100), ("spell", 98)):
            totals = Counter()
            counts = Counter()
            for path in sorted(folder.glob(f"census_{sample}_*.first.json")):
                key = path.name.split(".")[0]
                draw = int(key.split("_")[2])
                recipe = folder / (key + ".toml")
                case = tomllib.loads(recipe.read_text())
                sides, slots = [], []
                for side in ("first", "repeat"):
                    src = folder / f"{key}.{side}.json"
                    trace = json.loads(src.read_bytes())
                    facts, errors = inspect(src, recipe, rows.get(key), db, trace)
                    violations, seen = amounts(db, case, trace)
                    errors.extend(violations)
                    counts.update(seen)
                    try:
                        checks = timers(db, case, trace)
                        slots.append(len(checks))
                        errors.extend(reason for reason in checks if reason != "clear")
                        if sample == "creature" or draw <= 5:
                            if not effects(db, case, trace):
                                errors.append("effect")
                    except (KeyError, StopIteration, TypeError, ValueError) as err:
                        errors.append("unchecked " + type(err).__name__)
                    if sample == "spell" and draw == 32:
                        errors.append("unchecked party")
                    sides.append((facts, errors))
                if sides[0][0] != sides[1][0]:
                    sides[0][1].append("invariant difference")
                overall = [reason for _, issues in sides for reason in issues]
                result = "clear"
                if overall:
                    result = "unresolved" if all(s.startswith("unchecked") for s in overall) else "rejected"
                totals[result] += 1
                writer.writerow([key, result, *(",".join(issues) or "-" for _, issues in sides), sum(slots)])
            print(sample, totals, counts)
            assert totals.total() == expected


if __name__ == "__main__":
    audit(*map(Path, sys.argv[1:]))
