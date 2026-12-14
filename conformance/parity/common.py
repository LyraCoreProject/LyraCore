import csv
import os
from pathlib import Path
import sqlite3

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SCRATCH = Path.home() / ".cache/lyracore-scratch"
VM = Path(os.getenv("VMANGOS", SCRATCH / "breadth-wave/vmangos"))
DB = Path(os.getenv("WORLD_DB", SCRATCH / "vmangos-db/sqlite/sqlite-dump/mangos.sqlite"))
FIELDS = "universe member vmangos lyra status ledger weight rationale".split()


def connect():
    db = sqlite3.connect(DB.resolve().as_uri() + "?mode=ro&immutable=1", uri=True)
    db.execute("PRAGMA query_only=ON")
    return db


def review(name):
    result = {}
    with (HERE / f"{name}-review.tsv").open() as source:
        for row in csv.DictReader(source, delimiter="\t"):
            member = row.pop("member")
            if member in result:
                raise ValueError(member)
            result[member] = row
    return result


def reviewed(rows, name):
    decisions = review(name)
    seen = set()
    for universe, member, ref, local, status, ledger, weight, note in rows:
        key = member.partition(".")[0] if universe == "world_column" else member
        if key in decisions:
            seen.add(key)
            decision = decisions[key]["decision"]
            evidence = decisions[key]["evidence"]
            if decision == "excluded":
                status, ledger = "excluded", ""
            elif decision == "implemented":
                assert status == "implemented" and not ledger, member
            elif decision.startswith("proposed:"):
                assert not ledger or ledger == decision.removeprefix("proposed:"), member
            else:
                assert not ledger or ledger == decision, member
                ledger = decision
            note += " " + evidence
        yield universe, member, ref, local, status, ledger, weight, note
    if seen != decisions.keys():
        raise ValueError(decisions.keys() - seen)


def emit(name, rows):
    with (HERE / f"{name}.tsv").open("w", newline="", encoding="utf8") as output:
        writer = csv.writer(output, delimiter="\t", lineterminator="\n")
        writer.writerow(FIELDS)
        writer.writerows(sorted(rows))
