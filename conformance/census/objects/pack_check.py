"""Complete the object packs and check their primary keys before login."""
import csv
import json
import os
from pathlib import Path
import re
import runpy
import sqlite3
import subprocess
from collections import defaultdict

REVISION = "8ef0ada06f9a75c75dbc4b532f94111e0a4403db"
PACKS = "conformance/census/samples/results/packs"


def tools(run):
    for name in ("dependencies.py", "readback.inc"):
        data = subprocess.check_output(["git", "show", f"{REVISION}:{PACKS}/{name}"],
                                       cwd=Path(__file__).parent)
        (run / name).write_bytes(data)
    return runpy.run_path(str(run / "dependencies.py"))


class ImportRows:
    def __init__(self, directory, sha):
        if (directory / "revision").read_text().strip() != sha:
            raise ValueError(f"Wrong importer revision in {directory}, expected {sha}")
        self.db = sqlite3.connect(f"{(directory / 'plan.db').as_uri()}?mode=ro&immutable=1", uri=True)
        self.indices = set()
        # The shared plan stores nested loot outside the SQLite index.
        self.loot = defaultdict(list)
        with (directory / "loot/game_item_loot.jsonl").open() as stream:
            for line in stream:
                row = json.loads(line)
                self.loot[row["lootable_entry"]].append(row)
        if not self.loot:
            raise ValueError("Empty item loot export")

    def lookup(self, table, column, value):
        if (table, column) == ("item_loot", "lootable_entry"):
            return self.loot.get(value, ())
        if (table, column) not in self.indices:
            query = "SELECT 1 FROM data WHERE t=? AND k=? LIMIT 1"
            if not self.db.execute(query, (table, column)).fetchone():
                raise ValueError(f"Missing importer index for {table}.{column}")
            self.indices.add((table, column))
        query = "SELECT body FROM data WHERE t=? AND k=? AND v=? ORDER BY i"
        return [json.loads(body) for body, in self.db.execute(query, (table, column, value))]


def staged_rows(text, keys):
    rows = defaultdict(dict)
    for line in text.splitlines():
        match = re.fullmatch(r"INSERT INTO game_(\w+) \(([^)]+)\) VALUES \((.*)\)", line)
        if not match or match[1] not in keys:
            continue
        table = match[1]
        values = next(csv.reader([match[3]], quotechar="'", skipinitialspace=True))
        row = dict(zip(match[2].split(","), values, strict=True))
        row = {k.strip(): int(v) if v.lstrip("-").isdigit() else v for k, v in row.items()}
        rows[table][row[keys[table]]] = row
    return rows


def literal(value):
    if isinstance(value, str):
        return "'" + value.replace("'", "''") + "'"
    if isinstance(value, (bool, int, float)):
        return str(value).lower()
    raise ValueError(f"Unsupported importer value {value!r}")


def complete(path, references, source, api):
    keys = dict(api["KEY"], spell_area="id")
    text = path.read_text()
    rows = staged_rows(text, keys)
    additions = []

    def keep(table, row):
        key = keys[table]
        pk = row[key]
        if pk in rows[table]:
            # Preserve the adapter's scripted effects while restoring World metadata.
            for column in {"spell": ("first_unit_target",),
                           "item_template": ("random_property", "bonding")}.get(table, ()):
                if column in row:
                    additions.append(f"UPDATE game_{table} SET {column} = {row[column]} WHERE {key} = {pk}")
            return
        rows[table][pk] = row
        values = ",".join(map(literal, row.values()))
        additions.extend([f"DELETE FROM game_{table} WHERE {key} = {pk}",
                          f"INSERT INTO game_{table} ({','.join(row)}) VALUES ({values})"])

    spells = set(rows["spell"])
    # SilithusFlagClick triggers CARRY in scripted_effect.rs, outside the effect rows.
    if 29518 in spells:
        spells.add(29519)
    drops = [row for table in ("gameobject_loot", "creature_loot", "item_loot")
             for row in rows[table].values()]
    gaps = api["expand"](source.lookup, keep, spells=spells, items=list(rows["item_template"]),
                         loot=drops, references=references)
    for spell in rows["spell"]:
        for row in source.lookup("spell_area", "spell_id", spell):
            keep("spell_area", row)
    check = path.with_suffix(".check")
    api["write_check"](check, {table: data.values() for table, data in rows.items()})
    if rows["spell_area"]:
        checks = json.loads(check.read_text())
        checks["spell_area"] = ["id", sorted(rows["spell_area"])]
        check.write_text(json.dumps(checks, sort_keys=True))
    path.write_text(text.rstrip() + "\n" + "\n".join(additions) + "\n")
    return gaps


def prepare(run, sha, keys, src):
    default = run.parents[2] / "census2/diagnostic" / sha / "exporter"
    directory = Path(os.environ.get("CENSUS_PLAN", default)).resolve()
    source = ImportRows(directory, sha)
    api = tools(run)
    gaps = {}
    for key in keys:
        seed = run / "core/census-input" / f"{key}.sql"
        missing = complete(seed, [run / "traces" / f"{key}.json"], source, api)
        if missing:
            gaps[key] = missing
    (run / "importer-gaps.json").write_text(json.dumps(gaps, indent=2) + "\n")
    end = src.index("\n    Ok(())\n}", src.index("fn seed_census_world("))
    return src[:end] + "\n" + (run / "readback.inc").read_text() + src[end:]
