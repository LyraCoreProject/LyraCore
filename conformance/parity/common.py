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


def emit(name, rows):
    with (HERE / f"{name}.tsv").open("w", newline="", encoding="utf8") as output:
        writer = csv.writer(output, delimiter="\t", lineterminator="\n")
        writer.writerow(FIELDS)
        writer.writerows(sorted(rows))
