"""Sample 1 self-check of observable invariants only. This never assigns a parity score."""
import argparse
import csv
import hashlib
import json
import sqlite3
import struct
import tomllib
from collections import defaultdict
from pathlib import Path


def unpack(value):
    if isinstance(value, list):
        return [unpack(item) for item in value]
    if isinstance(value, dict):
        if value.keys() == {"type", "value"}:
            return unpack(value["value"])
        return {key: unpack(item) for key, item in value.items()}
    return value


def xp(player, level, rank, multiplier):
    # Formulas.h:36–44,59–98,134–145, outdoor solo kill, unmodified award.
    def single(n):
        return struct.unpack("<f", struct.pack("<f", n))[0]

    gray = 0 if player <= 5 else player - 5 - player // 10 if player <= 39 else player - 1 - player // 5
    if level <= gray:
        return 0
    zd = next(z for cut, z in zip((8, 10, 12, 16, 20, 30, 40, 45, 50, 55, 60, 61),
                                  (5, 6, 7, 8, 9, 11, 12, 13, 14, 15, 16, 17)) if player < cut)
    factor = (zd + level - player) / zd if level < player else 1 + .05 * min(4, level - player)
    base = single((player * 5 + 45) * single(factor))
    return round(single(base * (2 if rank in (1, 2, 3) else 1) * single(multiplier)))


def loot_bounds(db, entry, table="creature_loot_template", group=0, visited=()):
    if not entry or (table, entry) in visited:
        return
    for row in db.execute(f"SELECT * FROM {table} WHERE entry=? AND 10 BETWEEN patch_min AND patch_max", (entry,)):
        if group and row["groupid"] != group:
            continue
        minimum = row["mincountOrRef"]
        if minimum < 0:
            yield from loot_bounds(db, -minimum, "reference_loot_template", row["groupid"],
                                   (*visited, (table, entry)))
        else:
            yield row["item"], minimum, row["maxcount"]


def inspect(path, recipe, row, db, trace=None):
    if trace is None:
        trace = json.loads(path.read_bytes())
    player = trace["header"]["character_guid"]
    case = tomllib.loads(recipe.read_text())
    errors = []
    facts = []
    if trace["header"]["scenario_sha256"] != hashlib.sha256(recipe.read_bytes()).hexdigest():
        errors.append("recipe")
    steps = defaultdict(list)
    objects = {}
    for packet in trace["packets"]:
        step, op, fields = packet["checkpoint"], packet["opcode"], unpack(packet["fields"])
        steps[step].append((op, fields))
        if op == 169:
            for obj in fields.get("objects", []):
                if "guid" in obj:
                    if obj.get("kind") in (2, 3):
                        objects.setdefault(obj["guid"], {}).update(obj.get("values", {}))

    def events(name, opcode):
        return [fields for op, fields in steps[name] if op == opcode]

    for action in case["steps"]:
        name = action["id"]
        for test in action["checkpoint"].get("expect", []):
            count = 0
            for node in events(name, test["opcode"]):
                for part in test["path"]:
                    if isinstance(node, list):
                        node = node[int(part)] if int(part) < len(node) else None
                    elif isinstance(node, dict):
                        node = node.get(part)
                    else:
                        node = None
                count += node == unpack(test["value"])
            if count != test["count"]:
                errors.append(f"assert {name} {test['opcode']}")
        if row is None:
            # Compare each player request independently of the victim's roll.
            for op, f in steps[name]:
                if op in (305, 306) and f.get("caster") == player:
                    facts.append((name, op, f["spell"], f.get("cast_item") == player,
                                  f.get("targets", {}).get("flags"), f.get("duration")))
                if op == 304:
                    facts.append((name, op, f["spell"], f.get("result"), f.get("reason")))
        if name.startswith("refuse"):
            facts.append((name, [(op, f.get("spell"), f.get("result"), f.get("reason"))
                                 for op, f in steps[name] if op in (274, 304)]))
    if row is None:
        return facts, errors

    entry = int(row["entry"])
    victims = [guid for guid, values in objects.items() if values.get("field_3") == entry
               and values.get("field_2") == 9]
    if len(victims) != 1:
        return facts, errors + ["actor binding"]
    victim, = victims
    level = objects[victim]["field_34"]
    if not int(row["min_level"]) <= level <= int(row["max_level"]):
        errors.append("level")
    if "gossip" in [a["id"] for a in case["steps"]]:
        facts.append(("observation", [op for op, _ in steps["gossip"] if op in (381, 389, 392)]))
        if not any(f.get("reason") == 10 for f in events("aggro", 304)):
            errors.append("invalid target")
        return facts, errors
    allowed = {int(x) for x in row["potential_spells"].split(",") if x != "-"}
    # Creature passives can trigger a child without a spell-list or AI slot.
    # Temporary spawns have no spawn-specific addon. Creature.cpp 2886–2904
    # loads their template auras, including passives hidden from CREATE.
    # Expand only children. Eligibility, timing and targets need a proc check.
    template = db.execute("SELECT * FROM creature_template WHERE entry=? AND patch<=10 "
                          "ORDER BY patch DESC LIMIT 1", (entry,)).fetchone()
    passives = {int(x) for x in (template["auras"] or "").split()}
    pending = list(allowed | passives)
    while pending:
        parent = pending.pop()
        triggers = db.execute("SELECT effectTriggerSpell1,effectTriggerSpell2,effectTriggerSpell3 "
                              "FROM spell_template WHERE entry=? AND build<=5875 ORDER BY build DESC LIMIT 1",
                              (parent,)).fetchone()
        for child in triggers or ():
            if child > 0 and child not in allowed:
                allowed.add(child)
                pending.append(child)
    for packets in steps.values():
        for op, f in packets:
            if op == 306 and f.get("caster") == victim and f["spell"] not in allowed | {1604}:
                errors.append(f"ability {f['spell']}")
            if op == 330 and f["attacker"] == victim and f["victim"] != player:
                errors.append("swing target")
    for result in events("pressure", 304):
        if result["result"] != 0:
            hits = [f["spell"] for phase in ("aggro", "pressure") for f in events(phase, 306)
                    if f["caster"] == victim and player in f["hits"]]
            if result.get("reason") not in (35, 100) or not hits:
                errors.append("pressure refusal evidence")
    death = [op for op, _ in steps["death"] if op in (815, 501, 464)]
    want_xp = row["xp"] == "kill"
    if death != ([815, 501, 464] if want_xp else [815, 501]):
        errors.append("death sequence")
    facts.append(("death", death))
    if events("death", 501) != [{"killer": player, "victim": victim}]:
        errors.append("kill credit")
    for f in events("death", 815):
        if "victim" not in f or "spell" not in f:
            errors.append("unchecked instakill decoder")
        elif f["victim"] != victim or f["spell"] != 18761:
            errors.append("finisher")
    for f in events("death", 464):
        award = xp(case["fixtures"][0]["level"], level, template["rank"], template["xp_multiplier"])
        if f["xp"] != award:
            errors.append(f"xp {f['xp']} expected {award}")
    bounds = list(loot_bounds(db, int(row["loot"])))
    for f in events("loot", 352):
        if f["guid"] != victim:
            errors.append("loot owner")
        if not int(row["gold_min"]) <= f.get("gold", 0) <= int(row["gold_max"]):
            errors.append("money")
        for item in f.get("items", []):
            if not any(i == item["entry"] and low <= item["count"] <= high for i, low, high in bounds):
                errors.append(f"drop {item['entry']}")
    return facts, errors


def run(args):
    db = sqlite3.connect(f"file:{args.world}?mode=ro&immutable=1", uri=True)
    db.row_factory = sqlite3.Row
    with args.frame.open() as handle:
        creatures = {r["scenario"]: r for r in csv.DictReader(handle, delimiter="\t")}
    output = csv.writer(args.out.open("w"), delimiter="\t", lineterminator="\n")
    output.writerow(["sample", "draw", "first against repeat", "repeat against first"])
    for first in sorted(args.folder.glob("census_*.first.json")):
        k = first.name.split(".")[0]
        _, sample, draw, _ = k.split("_")
        if sample == "creature" and k not in creatures:
            raise ValueError(k)
        sides = [inspect(args.folder / f"{k}.{side}.json", args.folder / f"{k}.toml", creatures.get(k), db)
                 for side in ("first", "repeat")]
        outcomes = []
        for (facts, errors), (other, _) in (sides, sides[::-1]):
            verdict = errors + ([] if facts == other else ["invariant difference"])
            outcomes.append(", ".join(verdict) or "clear")
        output.writerow([sample, int(draw), *outcomes])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for parameter in ("folder", "frame", "world", "out"):
        parser.add_argument(parameter, type=Path)
    run(parser.parse_args())
