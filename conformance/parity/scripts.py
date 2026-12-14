from collections import Counter, defaultdict
from contextlib import closing
import re
import sys
import tomllib

from common import ROOT, VM, connect, emit

sys.path.insert(0, str(ROOT / "conformance"))
from source_coverage import TABLES, registrations, uncomment

AI = "importer/src/eventai_vmangos.rs"
RELAY = "importer/src/eventai_vmangos_scripts.rs"
CONDITION = "crates/lyracore-shared/src/condition.rs"
SLOTS = "crates/lyracore-shared/src/creature_spell_list.rs"
CAST = "module/src/creatures/cycle/spell_list.rs"
COMMANDS = "src/game/Maps/ScriptCommands.h"
CREATURE = "creature_world_behavior"
SCRIPT = "creature_script_behavior"


def definitions(path, enum):
    source = uncomment((VM / path).read_text())
    start = source.index(f"enum {enum}\n")
    body = source[start:source.index("};", start)]
    result = {}
    for match in re.finditer(r"^\s*(\w+)\s*=\s*(-?\w+)", body, re.M):
        number = int(match[2], 0)
        line = source.count("\n", 0, start + match.start(1)) + 1
        result[number] = match[1], f"{path}:{line}"
    return result


def arms(path, start):
    lines = (ROOT / path).read_text().splitlines()
    first = next(i for i, line in enumerate(lines) if start in line)
    indent = len(lines[first]) - len(lines[first].lstrip())
    found = {}
    for i, line in enumerate(lines[first + 1:], first + 2):
        if line == " " * indent + "}":
            break
        match = re.match(r" " * (indent + 4) + r"(\d+(?:\.\.=\d+)?(?: \| \d+(?:\.\.=\d+)?)*)\b", line)
        if match:
            for pattern in match[1].split(" | "):
                ends = [int(n) for n in pattern.split("..=")]
                for n in range(ends[0], ends[-1] + 1):
                    found.setdefault(n, f"{path}:{i}")
        if line.strip().startswith("_ =>") and line.index("_") == indent + 4:
            break
    return found


def counts(db, table, field, where="1"):
    return Counter(dict(db.execute(f"SELECT {field}, count(*) FROM {table} WHERE {where} GROUP BY 1")))


def command_rows(db):
    loader = (VM / "src/game/ScriptMgr.cpp").read_text()
    tables = re.findall(r'LoadScripts\(\w+, "(\w+)"\)', uncomment(loader))
    relay = (ROOT / "crates/lyracore-shared/src/eventai.rs").read_text()
    delayed = set(re.findall(r'=> "(\w+_scripts)"', relay))
    assert len(tables) == 11 and len(delayed) == 8
    actions = arms(AI, "match c.kind {")
    actions.update({n: f"{AI}:{line}" for n, line in {
        3: 1347, 12: 1366, 13: 1366, 35: 1433, 37: 1033, 39: 1035,
        68: 1035, 71: 1357, 72: 1419, 73: 1373, 75: 1419, 80: 1369,
        81: 1369, 82: 1369, 85: 1350, 87: 1366, 89: 1382,
    }.items()})
    instructions = arms(RELAY, "let instruction = match c.kind {")
    instructions[37] = f"{RELAY}:668"
    counts_by_table = {t: counts(db, t, "command") for t in tables}
    kinds = definitions(COMMANDS, "eScriptCommand")
    for table, usage in counts_by_table.items():
        assert usage.keys() <= kinds.keys(), table
    for number, (name, ref) in kinds.items():
        total = sum(usage[number] for usage in counts_by_table.values())
        direct = counts_by_table["creature_ai_scripts"][number]
        relay_rows = sum(counts_by_table[t][number] for t in delayed)
        sites = [m[number] for m in (actions, instructions) if number in m]
        status = "partial" if sites else "missing"
        if number == 9999:
            status = "excluded"
        detail = (f"{total} rows. EventAI {direct} ({'arm' if number in actions else 'no arm'}), "
                  f"Relay {relay_rows} ({'arm' if number in instructions else 'no arm'}), "
                  f"other tables {total - direct - relay_rows}.")
        if status == "excluded":
            detail = "Loader sentinel for disabled commands."
        elif sites:
            detail += " An arm can still refuse parameters or the enclosing script."
        else:
            detail += " Neither compiler translates this command."
        yield ("script_command", f"{number} {name}", ref,
               ", ".join(sites) or f"{AI}:1689, {RELAY}:982",
               status, SCRIPT, max(total, 1), detail)


def event_rows(db):
    triggers = arms(AI, "let trigger = match self.kind {")
    events = definitions("src/game/AI/CreatureEventAI.h", "EventAI_Type")
    usage = counts(db, "creature_ai_events", "event_type")
    assert usage.keys() <= events.keys() and events.keys() - triggers.keys() == {19, 20}
    for number, (name, ref) in events.items():
        detail = f"{usage[number]} events. The importer translates this trigger kind."
        status = "implemented"
        if number in (19, 20):
            ref += ", src/game/AI/CreatureEventAIMgr.cpp:218-221"
            status, detail = "excluded", "The reference loader skips this event."
        elif number == 29:
            status, detail = "partial", f"{usage[number]} events. Only waypoint and point motion compile."
        yield ("eventai_event", f"{number} {name}", ref, triggers.get(number, f"{AI}:2068"),
               status, SCRIPT, max(1, usage[number]), detail)

    targets = {n: f"{AI}:{line}" for n, line in {
        0: 1978, 1: 1979, 2: 1980, 4: 1981, 5: 1982, 7: 1983, 10: 1413,
        11: 1413, 12: 1010, 13: 1369, 14: 1382, 22: 1457, 23: 1457,
        24: 1413, 25: 1436, 28: 1952,
    }.items()}
    targets[9] = f"{RELAY}:360"
    usage = counts(db, "creature_ai_scripts", "target_type")
    selectors = definitions(COMMANDS, "ScriptTarget")
    assert usage.keys() <= selectors.keys()
    for number, (name, ref) in selectors.items():
        status = "partial" if number in targets else "missing"
        detail = "Direct EventAI accepts selected commands or parameters." if number in targets else (
            "No direct EventAI translation found. Delayed scripts and Spell Lists use other selectors.")
        yield ("eventai_target", f"{number} {name}", ref, targets.get(number, f"{AI}:1984, {RELAY}:464"),
               status, SCRIPT, max(usage[number], 1), f"{usage[number]} action rows. {detail}")


def condition_rows(db):
    lines = (ROOT / CONDITION).read_text().splitlines()
    kinds = {int(code): kind for code, kind in re.findall(
        r"\((-?\d+), ConditionKind::(\w+)\)", "\n".join(lines))}
    usage = counts(db, "conditions", "type", "condition_entry <> 0")
    conditions = definitions("src/game/Conditions.h", "ConditionType")
    assert usage.keys() <= conditions.keys()
    for number, (name, ref) in conditions.items():
        site = "importer/src/conditions.rs:38"
        if number != 24:
            kind = kinds[number]
            line = next(i for i, text in enumerate(lines, 1) if 683 <= i <= 1010
                        and re.search(rf"\b(?:ConditionKind|K)::{kind}\b", text))
            site = f"{CONDITION}:{line}"
        status = "partial" if number in (18, 31, 34) else "implemented"
        detail = {
            18: "Instance criteria depend on the encounter.",
            24: "The importer resolves this type against patch 10.",
            31: "Only fields 46 and 147 pass validation.",
            34: "Instance data depends on modeled writes.",
        }.get(number, "The evaluator handles this type when callers supply the facts.")
        yield ("condition", f"{number} {name}", ref, site, status, SCRIPT,
               max(usage[number], 1), f"{usage[number]} conditions. {detail}")


def slot_rows(db):
    slots = [row for i in range(1, 9) for row in db.execute(
        f"SELECT entry, castTarget_{i}, castFlags_{i}, scriptId_{i} "
        f"FROM creature_spells WHERE spellId_{i} <> 0")]
    targets = Counter(t for _, t, _, _ in slots)
    selectors = definitions(COMMANDS, "ScriptTarget")
    assert targets.keys() <= selectors.keys()
    sites = arms(SLOTS, "match cast_target {")
    source = (ROOT / SLOTS).read_text().splitlines()
    runtime = (ROOT / CAST).read_text().splitlines()
    for number, (name, ref) in selectors.items():
        line = int(sites[number].split(":")[1])
        kind = re.search(r"Self::(\w+)", source[line - 1])[1]
        handler = next(i for i, text in enumerate(runtime, 1) if f"SlotTarget::{kind}" in text)
        status = "partial" if number == 12 else "implemented"
        detail = "Instance selection needs a known key and a unique creature." if number == 12 else (
            "GameObjects cannot receive a slot cast." if kind == "NotAUnit" else f"SlotTarget::{kind}.")
        yield ("spell_list_target", f"{number} {name}", ref, f"{sites[number]}, {CAST}:{handler}",
               status, CREATURE, max(targets[number], 1), f"{targets[number]} slots. {detail}")
    for bit, (name, ref) in definitions(COMMANDS, "CastFlags").items():
        count = sum(bool(flags & bit) for _, _, flags, _ in slots)
        path = CAST if bit in (1, 2, 8) else "module/src/creatures/cycle/ctx.rs"
        line = next(i for i, text in enumerate((ROOT / path).read_text().splitlines(), 1)
                    if f"cast_flag::{name[3:]}" in text and i > 300)
        yield ("spell_list_flag", name, ref, f"{path}:{line}", "implemented",
               CREATURE, max(count, 1), f"{count} slots set this bit. Counts overlap.")
    for script, count in counts(db, "creature_spells_scripts", "id").items():
        lists = sorted(entry for entry, _, _, s in slots if s == script)
        site = "importer/src/world_import_creatures.rs:1459, crates/lyracore-shared/src/eventai.rs:29"
        detail = "The importer retains the ID. The Relay compiler omits this table."
        status = "missing"
        if script == 26381:
            site = "module/src/creatures/cycle/spell_list/named/aq_trash.rs:238-280"
            status, detail = "partial", "A native Burrow handler resets threat and schedules an attack."
        yield ("spell_list_script", str(script), "src/game/AI/CreatureAI.cpp:167", site, status,
               CREATURE, max(1, len(lists)), f"Command count {count} on lists {lists}. {detail}")


BINDINGS = {
    "creature_template": ("creature", CREATURE, "creatures.script full-world",
                          "importer/src/world_import_creatures.rs:497"),
    "gameobject_template": ("gameobject", "gameobject_world", "gameobjects.script",
                            "importer/src/world_import.rs:3085"),
    "areatrigger_template": ("areatrigger", "map_and_trigger_rules", "dbc.trigger-script-name",
                             "module/src/areatrigger/named.rs:309"),
    "map_template": ("instance", "map_and_trigger_rules", "dbc.map-script-name",
                     "importer/src/dbc_source.rs:204"),
    "spell_template": ("spell", "spell_cast_kinds", "spells.script",
                       "importer/src/vmangos_spell.rs:438-463"),
    "scripted_event_id": ("event", "instance_encounter_state", "gahzranka_resets_until_he_dies",
                          "module/src/spell/send_event.rs:63"),
}


def binding_ids(db):
    bound = defaultdict(list)
    for table, (key, version) in TABLES.items():
        query = f"SELECT script_name, {key} FROM {table}"
        if version:
            limit = 5875 if version == "build" else 10
            query += (f" JOIN (SELECT {key}, max({version}) AS {version} FROM {table}"
                      f" WHERE {version} <= {limit} GROUP BY {key}) USING ({key}, {version})")
        for name, entry in db.execute(query + f" WHERE script_name <> '' ORDER BY {key}"):
            bound[table, name].append(entry)
    return bound


def script_sites():
    files = {str(p.relative_to(VM)): p.read_text(errors="replace")
             for p in (VM / "src/scripts").rglob("*.cpp")}
    sites = {}
    hooks = Counter()
    for name, path, line in registrations(files):
        source = uncomment(files[path])
        start = source.index(f'"{name}"', sum(map(len, source.splitlines(True)[:line-1])))
        block = source[start:source.index("->RegisterSelf", start)]
        callbacks = re.findall(r"->(\w+)\s*=", block)
        hooks.update(callbacks)
        assert name not in sites
        sites[name] = f"{path}:{line}", ",".join(callbacks)
    sources = [uncomment(text) for text in files.values()]
    assert len(sites) == sum(text.count("->RegisterSelf(") for text in sources)
    assert hooks["GetAI"] == sum(len(re.findall(r"->GetAI\s*=", text)) for text in sources)
    return sites


def native_sites(db):
    literals, actors, triggers, maps, spells = {}, {}, {}, {}, {}
    for directory in ("module/src", "importer/src"):
        for path in sorted((ROOT / directory).rglob("*.rs")):
            rel = str(path.relative_to(ROOT))
            if re.search(r"(/|_)tests?(/|_|\.)|harness", rel):
                continue
            source = uncomment(path.read_text())
            source = re.sub(
                r"#\[cfg\(test\)\]\s*(?:mod \w+|pub\(crate\) use [\w:]+);",
                lambda m: "\n" * m[0].count("\n"), source)
            source = source.split("#[cfg(test)]")[0]
            subject = ""
            for i, line in enumerate(source.splitlines(), 1):
                site = f"{rel}:{i}"
                if "match " in line:
                    subject = line.split("match ")[-1].strip(" ({")
                pattern = re.match(r"\s*\(?(\d+(?: \| \d+)*)(?:,| if | =>)", line)
                if rel.startswith("module/src/spell/"):
                    if pattern and subject.startswith(("spell", "hdr.spell_id", "aura.spell_id", "e.spell_id")):
                        for spell in pattern[1].split(" | "):
                            spells.setdefault(int(spell), site)
                    for spell in re.findall(r"\bspell_id [!=]= (\d+)\b", line):
                        spells.setdefault(int(spell), site)
                for literal in re.findall(r'"(\w+)"', line):
                    literals.setdefault(literal, site)
                if rel.startswith(("module/src/creatures/", "module/src/encounter/")):
                    for entry in re.findall(r"(?:\bentry == |\b(?:ENTRY|BOSS|CHROMAGGUS): u32 = )(\d+)\b", line):
                        actors.setdefault(int(entry), site)
                    if pattern and (subject == "entry" or subject.endswith(".entry")):
                        for entry in pattern[1].split(" | "):
                            actors.setdefault(int(entry), site)
                if rel in ("module/src/areatrigger/named.rs", "module/src/areatrigger.rs"):
                    for entry in re.findall(r"\b\d{3,4}\b", line):
                        triggers.setdefault(int(entry), site)
                if rel.startswith(("module/src/encounter", "module/src/instance/molten_core.rs",
                                   "module/src/creatures/blackwing.rs", "module/src/creatures/onyxia.rs")):
                    match = re.search(r"\bconst \w+: u32 = (\d+);", line)
                    if match and ("MAP:" in line or rel.endswith("/encounter/dungeons.rs")):
                        maps.setdefault(int(match[1]), site)
    triggers.update({1786: "module/src/areatrigger/named.rs:327",
                     2046: "module/src/areatrigger/named.rs:336"})
    maps.update({129: "module/src/encounter/dungeons/razorfen.rs:156", 509: "module/src/encounter.rs:113"})
    spells.update({18562: "module/src/spell/cast/druid.rs:8", 22568: "module/src/spell/cast/druid.rs:15"})
    overrides = "importer/src/spell_overrides.rs"
    names = {m[1]: f"{overrides}:{i}" for i, text in enumerate((ROOT / overrides).read_text().splitlines(), 1)
             if (m := re.search(r'(?:name: |script\(|healthstone\()"([^"]+)"', text))}
    query = ("SELECT entry, name FROM spell_template JOIN "
             "(SELECT entry, max(build) AS build FROM spell_template WHERE build <= 5875 GROUP BY entry) "
             "USING (entry, build) WHERE script_name <> ''")
    for entry, name in db.execute(query):
        if name in names:
            spells.setdefault(entry, names[name])
    return literals, {"creature": actors, "spell": spells, "areatrigger": triggers, "instance": maps,
                      "event": {9104: "module/src/spell/send_event.rs:60"}}


def cpp_rows(db):
    sites = script_sites()
    ledger = {}
    owners = defaultdict(list)
    named_gaps = defaultdict(list)
    for path in sorted((ROOT / "conformance/features").glob("*/*.toml")):
        text = path.read_text()
        record = tomllib.loads(text)
        if "requests" not in record:
            continue
        owner = record["id"]
        ledger[owner] = text
        for gap in record.get("known_gaps", []):
            words = set(re.findall(r"\b\w+\b", gap["description"] + " " + gap["evidence"]))
            for word in words & sites.keys():
                if owner not in named_gaps[word]:
                    named_gaps[word].append(owner)
        for word in set(re.findall(r"\b\w+\b", text)) & sites.keys():
            owners[word].append(owner)
    literals, by_id = native_sites(db)
    bound = binding_ids(db)
    for (table, name), ids in bound.items():
        kind, family, anchor, fallback = BINDINGS[table]
        ref, hooks = sites[name]
        matches = named_gaps[name] or owners[name]
        if kind == "event" and not matches:
            assert name == "event_summon_gahzranka" and ids == [9104]
        assert matches or anchor in ledger[family]
        owner = family if not matches or family in matches else matches[0]
        detail = f"{hooks}. {table} {','.join(map(str, ids))}. "
        if named_gaps[name]:
            detail += "Named in a Ledger gap. "
        elif not matches:
            detail += f"Ledger via {anchor}. "
        else:
            detail += "Named in the Behavior. "
        native = by_id.get(kind, {})
        hit = next((i for i in ids if i in native), None)
        if hit is not None:
            site, status = native[hit], "partial"
            if site.startswith("importer/src/spell_overrides.rs"):
                detail += f"Spell {hit} has a name override. Check callback equivalence."
            else:
                detail += f"Native ID match {hit}. Check callback equivalence."
        elif name in literals:
            site, status = literals[name], "partial"
            detail += "Exact Rust literal. Check callback equivalence."
        else:
            site, status = fallback, "missing"
            detail += "No matching dispatch found. An alternate native path may exist."
        yield (f"cpp_{kind}", name, ref, site, status, owner, len(ids), detail)
    for name in sites.keys() - {name for _, name in bound}:
        ref, hooks = sites[name]
        yield ("cpp_unbound", name, ref + ", src/game/ScriptMgr.cpp:2797",
               "conformance/source_coverage.py:14-21", "excluded", next(iter(owners[name]), ""), 1,
               f"{hooks}. No binding in the six selected tables.")


if __name__ == "__main__":
    with closing(connect()) as db:
        emit("scripts", [row for family in (command_rows, event_rows, condition_rows, slot_rows, cpp_rows)
                         for row in family(db)])
