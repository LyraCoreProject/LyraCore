"""Build frames from the pinned source dump and both scenario directories."""
import hashlib
import os
import sqlite3
import tomllib
from collections import Counter, defaultdict
from pathlib import Path

from draw import ROOT, draw

DB = Path(os.environ["WORLD_DB"])
assert hashlib.file_digest(DB.open("rb"), "sha256").hexdigest() == "a8ce8ecc8e9c9d00dfe23321d0763cf8aee19677c836f1e1b9acc15fb1fbd5c9"
db = sqlite3.connect(DB.resolve().as_uri() + "?mode=ro&immutable=1", uri=True)
db.row_factory = sqlite3.Row
db.execute("pragma temp_store=memory")


def latest(table, version="patch", pin=10, key="entry"):
    return {r[key]: r for r in db.execute(
        f"select * from {table} where {version} <= ? order by {version}", (pin,))}


spells = latest("spell_template", "build", 5875)
items = latest("item_template")
creatures = latest("creature_template")
classes = {1: (26, 256, 257), 2: (184, 267, 594), 3: (50, 51, 163),
           4: (38, 39, 253), 5: (56, 78, 613), 7: (373, 374, 375),
           8: (6, 8, 237), 9: (354, 355, 593), 11: (134, 573, 574)}
profession = {129, 164, 165, 171, 182, 185, 186, 197, 202, 333, 356, 393}


def used(paths):
    out = {"creatures": set(), "spells": set()}

    def visit(node):
        if isinstance(node, list):
            for child in node:
                visit(child)
        elif isinstance(node, dict):
            if node.get("verb") in ("creature", "creature_corpse", "pet") or (
                    "guid" in node and node.get("gameobject") is False):
                out["creatures"].add(node["entry"])
            if node.get("verb") == "item" and node["entry"] in items:
                out["spells"].update(items[node["entry"]][f"spellid_{i}"] for i in range(1, 6))
            for key in ("spell_id", "spell", "creature_entry", "target_entry"):
                if isinstance(node.get(key), int):
                    out["spells" if key.startswith("spell") else "creatures"].add(node[key])
            if node.get("path", [])[-1:] in (["spell"], ["spell_id"]):
                out["spells"].add(node["value"].get("value"))
            for child in node.values():
                visit(child)

    for folder in paths:
        files = sorted(Path(folder).glob("*.toml"))
        assert files
        for file in files:
            visit(tomllib.loads(file.read_text()))
    return out


def sourced_items():
    result = set()
    for table, in db.execute("select name from sqlite_master where type='table' and name like '%_loot_template'"):
        result.update(r[0] for r in db.execute(
            f"select item from {table} where 10 between patch_min and patch_max and mincountOrRef>=0"))
    for table in ("npc_vendor", "npc_vendor_template", "playercreateinfo_item"):
        result.update(r[0] for r in db.execute(f"select {'itemid' if table == 'playercreateinfo_item' else 'item'} from {table}"))
    for quest in latest("quest_template").values():
        result.update(quest[k] for k in quest.keys() if k.startswith(("RewItemId", "RewChoiceItemId", "SrcItemId")))
    for s in spells.values():
        result.update(s[f"effectItemType{i}"] for i in range(1, 4) if s[f"effect{i}"] == 24)
    return result


def spell_frame():
    sources = {}
    available = sourced_items()
    for entry, item in sorted(items.items(), reverse=True):
        if entry not in available or item["required_level"] > 60 or item["quality"] >= 7:
            continue
        for i in range(1, 6):
            if item[f"spelltrigger_{i}"] == 0 and item[f"spellid_{i}"] > 0:
                sources[item[f"spellid_{i}"]] = ("item", entry)
                break  # the player initiates the first use effect
    for row in db.execute("select * from skill_line_ability where build=5875 order by id"):
        skill, entry = row["skill_id"], row["spell_id"]
        if skill in profession:
            sources[entry] = ("profession", skill)
        for player, lines in classes.items():
            if skill in lines:
                sources[entry] = ("class", player)
    disabled = {r[0] for r in db.execute("select entry from spell_disabled")}
    for entry, (kind, _) in list(sources.items()):
        s = spells.get(entry)
        if (not s or entry in disabled or s["attributes"] & 64 or not s["effect1"]
                or s["baseLevel"] > 60 or s["spellLevel"] > 60
                or (kind != "item" and (s["attributes"] & 128 or s["effect1"] in (36, 118)))
                or any(word in s["name"].lower() for word in ("(dnd)", "(test)", "deprecated", "obsolete"))):
            del sources[entry]
    return sources


def save(family, frame, seen, counts):
    folder = ROOT / family
    eligible = set(frame) - seen
    excluded = set(frame) & seen
    for name, ids in (("eligible", eligible), ("excluded", excluded)):
        (folder / f"{name}.txt").write_text("".join(f"{i}\n" for i in sorted(ids)))
    sample = draw(family)
    (folder / f"{family}.txt").write_text("".join(f"{i}\n" for i in sample))
    counts.update(frame=len(frame), prior_scenario=len(excluded), eligible=len(eligible))
    (folder / "counts.tsv").write_text("stage\tcount\n" + "".join(f"{k}\t{v}\n" for k, v in counts.items()))
    print(family, counts)


if __name__ == "__main__":
    import sys
    seen = used(sys.argv[1:])
    frame = spell_frame()
    save("spells", frame, seen["spells"], Counter(k for k, _ in frame.values()))
