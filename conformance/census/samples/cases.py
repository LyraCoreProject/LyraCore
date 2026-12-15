"""Emit independent cases. The only game inputs are the frozen source rows."""
import csv
import json
from collections import Counter

from frames import ROOT, db, draw, spell_frame, spells, items

ACTORS = {1: ("human", "warrior"), 2: ("human", "paladin"), 3: ("nightelf", "hunter"),
          4: ("human", "rogue"), 5: ("human", "priest"), 7: ("orc", "shaman"),
          8: ("human", "mage"), 9: ("human", "warlock"), 11: ("nightelf", "druid")}
ARTISAN = {129: 10846, 164: 9785, 165: 10662, 171: 11611, 185: 18260,
           197: 12180, 202: 12656, 333: 13920}
# Build 5875 SpellDuration.dbc and SpellCastTimes.dbc, milliseconds.
DURATION = {0: 0, 4: 120000, 5: 300000, 8: 15000, 18: 20000, 21: -1,
            28: 5000, 29: 12000, 30: 1800000, 31: 8000, 42: 3600000,
            64: 40000, 85: 18000, 106: 24000, 205: 27000}
CAST = {1: 0, 4: 1000, 5: 2000, 6: 5000, 7: 10000, 14: 3000, 15: 4000,
        16: 1500, 18: 0, 33: 5125, 34: 8000, 35: 12500, 37: 25000,
        38: 45000, 39: 60000, 171: 6000}
FOCUS = {1: 1744, 623: 172911, 703: 175337, 883: 177272}
TARGET = '{ fixture = "victim" }'
SELF = '"character"'
LOGS = {169: "values", 330: "swings", 590: "periodic", 592: "damage", 336: "healing",
        316: "reaction", 588: "execute", 324: "stop", 782: "death", 221: "death"}


def step(key, request, ms, replies, checks=(), logs=(169,)):
    text = f'\n[[steps]]\nid = "{key}"\nsend = {{ opcode = "CMSG_{request.split(",")[0]}"'
    if "," in request:
        text += "," + request.split(",", 1)[1]
    text += f' }}\n[steps.checkpoint]\nwindow_ms = {ms}\nreplies = {replies}\n'
    if logs:
        streams = logs if isinstance(logs, dict) else LOGS
        text += "broadcasts = [\n" + "".join(
            f'  {{ opcode = {op}, stream = "{streams[op]}" }},\n' for op in logs) + "]\n"
    if checks:
        text += "expect = [\n" + "".join(
            f'  {{ opcode = {op}, path = {json.dumps(path.split("."))}, value = {{ type = "unsigned", value = {value} }}, count = 1 }},\n'
            for op, path, value in checks) + "]\n"
    return text


def start(name, behavior, actor, level, index):
    race, player = actor
    # Unique legal character names, with no numeric suffix.
    suffix = chr(97 + index // 26) + chr(97 + index % 26)
    return f'''schema_version = 3
id = "{name}"
behavior = "{behavior}"

[opening]
window_ms = 1000

[rules]
time_tolerance_ms = 100
wall_clock_tolerance_ms = 2000

[rules.character_scope]
name = "fixture_object_updates"
reason = "Compare every field on every object in order, allowing different packet batching."
all_objects = true
packets = []

[[fixtures]]
verb = "character"
name = "Census{suffix}"
race = "{race}"
class = "{player}"
level = {level}
at = {{ map = 1, x = 16222.1, y = 16252.1, z = 12.5872, orientation = 0.0 }}
'''


def spawn(entry, distance, kind="creature", role="victim"):
    return f'\n[[fixtures]]\nverb = "{kind}"\nid = "{role}"\nentry = {entry}\noffset = {distance}.0\n'


def learn(entry):
    return f'\n[[fixtures]]\nverb = "spell"\nspell_id = {entry}\n'


def item(entry, count):
    return f'\n[[fixtures]]\nverb = "item"\nid = "item_{entry}"\nentry = {entry}\ncount = {count}\n'


def cast(entry, target=None):
    return f"CAST_SPELL, spell_id = {entry}" + (f", target = {target}" if target else "")


def posture(state):
    return step("sit" if state else "stand", f"STANDSTATECHANGE, state = {state}",
                1000, [669], [(669, "state", state)])


def success(key, request, entry, ms, extra=()):
    return step(key, request, ms, [305, 304, 306, 313, 314, 358, 378, 815],
                [(306, "spell", entry), *extra], LOGS)


def spell_case(name, index, entry, kind, src):
    s = spells[entry]
    actor = ACTORS[src if kind == "class" else 1]
    gear = Counter()
    known = set()
    before = after = fixtures = ""
    notes = []
    duration = DURATION[s["durationIndex"]]
    window = CAST[s["castingTimeIndex"]] + max(0, duration) + 2200
    target = s["effectImplicitTargetA1"]
    if s["requiresSpellFocus"]:
        fixtures += spawn(FOCUS[s["requiresSpellFocus"]], 2, "gameobject", "focus")
    for j in range(1, 9):
        if (reagent := s[f"reagent{j}"]) > 0:
            gear[reagent] += s[f"reagentCount{j}"]
    for tool in (s["totem1"], s["totem2"]):
        if tool:
            gear[tool] += 1
    if kind == "item":
        obj = items[src]
        actor = {25974: ACTORS[4], 24352: ACTORS[3], 19699: ACTORS[3],
                 20427: ACTORS[9], 20431: ACTORS[9], 1123: ACTORS[9],
                 23248: ("tauren", "warrior"), 23246: ("undead", "warrior")}.get(entry, actor)
        fixtures += item(src, max(1, gear.pop(src, 0)))
        slot = 23 + db.execute("select count(*) from playercreateinfo_item where race=? and class=? and itemid in (select entry from item_template where inventory_type=0)",
                               ({"human": 1, "nightelf": 4, "undead": 5, "tauren": 6}[actor[0]],
                                {"warrior": 1, "hunter": 3, "rogue": 4, "warlock": 9}[actor[1]])).fetchone()[0]
        if obj["required_skill"]:
            skill = obj["required_skill"]
            if skill in ARTISAN:
                known.add(ARTISAN[skill])
            notes.append(f"verify skill {skill} >= {obj['required_skill_rank']}")
        if obj["inventory_type"] == 12:
            before += step("equip", f"AUTOEQUIP_ITEM, bag = 255, slot = {slot}", 1200,
                           [275], [(169, f"objects.0.values.field_{486 + 2 * slot}", 0)])
            slot = 12
        assert obj["spellid_1"] == entry and not obj["spellid_5"]
        use = f"USE_ITEM, bag = 255, slot = {slot}, spell_slot = "
        before += step("refuse_unused_effect", use + "4", 1000, [274], [(274, "reason", 23)])
        request = use + "0"
        if entry == 20709:
            fixtures += item(5758, 1)
            request += ', item_target = "item_5758"'
        if entry in (20427, 20431):
            known.add(691)
            gear[6265] += 1
            before += success("summon_felhunter", cast(691), 691, 12000)
        if entry == 19699:
            fixtures += spawn(2043, 8)
            notes.append("schema 3 UseItem has no unit selector")
        if target == 23:
            obj_id = {17432: 176346, 13484: 160840, 6805: 16393, 20269: 177929}[entry]
            fixtures += spawn(obj_id, 2, "gameobject", "objective")
            notes.append("schema 3 UseItem has no gameobject selector")
        if entry == 24733:
            notes.append("needs another party member, outside solo scope")
        if entry == 18234:
            before += posture(1)
        if obj["map_bound"] or obj["area_bound"]:
            notes.append("location restriction")
        if target in (5, 6, 23, 26, 57):
            notes.append("verify special target before credit")
    else:
        if kind == "profession" and ARTISAN.get(src) != entry:
            known.add(ARTISAN[src])
        known.add(entry)
        if entry == 2944:
            actor = ("undead", "priest")
        if entry == 25997:
            # Eye for an Eye is a retaliation proc. Never teach the proc directly.
            known.remove(entry)
            known.update((9799, 20271, 20289))
            fixtures += spawn(6199, 7)
        elif target == 6 or entry in (10201, 6364, 6390):
            fixtures += spawn(10400 if entry == 8131 else 1813, 12 if src == 3 else 3)
        request = cast(entry, TARGET if target == 6 else SELF if target == 21 else None)
        reject = [(304, "spell", entry), (304, "result", 2)]
        if entry in (20282, 25997):
            known.discard(entry)
            known.update((20289, 20271))
            request = cast(20271, TARGET)
            before += step("refuse_without_seal", request, 1500, [304],
                           [(304, "spell", 20271), (304, "result", 2)])
            before += success("seal", cast(20289), 20289, 1800)
            if entry == 25997:
                window = 30000
                notes.append("require incoming spell crit and Eye for an Eye retaliation")
        elif kind == "profession" and any(s[f"reagent{j}"] for j in range(1, 9)):
            after += step("refuse_spent_materials", request, 1500, [304], reject)
        elif target == 6:
            before += step("refuse_self", cast(entry, SELF), 1200, [304], reject)
        elif s["attributes"] & 0x08000000:
            setup = 1494 if src == 3 else 465
            known.add(setup)
            before += success("start_global_cooldown", cast(setup), setup, 500)
            before += step("refuse_during_cooldown", request, 1800, [304], reject)
        else:
            before += posture(1) + step("refuse_seated", request, 1000, [304], reject) + posture(0)
        if entry == 5246:
            gear[5633] = 1
            before += success("gain_rage", "USE_ITEM, bag = 255, slot = 25, spell_slot = 0",
                              6613, 1800)
        if entry == 8972:
            known.update((5487, 5229, 17061))
            before += success("bear", cast(5487), 5487, 1800)
            before += success("gain_rage", cast(5229), 5229, 6500)
            before += step("attack", f"ATTACKSWING, target = {TARGET}", 500, [323], (), LOGS)
            window = 4200
        if entry == 9752:
            known.update((768, 17061, 1082))
            before += success("cat", cast(768), 768, 8000)
            before += success("combo", cast(1082, TARGET), 1082, 2000)
            notes.append("check combo count and Rip ticks")
        if entry == 9785:
            notes.append("skill training effect, verify ordinary player initiation")
    for spell in sorted(known):
        fixtures += learn(spell)
    for material, count in gear.items():
        fixtures += item(material, count)
    checks = [(358, "entry", s["effectItemType1"])] if s["effect1"] == 24 else []
    if entry in (20282, 25997):
        checks.append((592, "spell", entry))
    body = success("cast", request, 20271 if entry in (20282, 25997) else entry,
                   min(window, 175000), checks)
    remaining = window - 175000
    part = 0
    while remaining > 0:
        part += 1
        body += step(f"expiry_{part}", "QUERY_TIME", min(175000, max(remaining, 1000)), [463], (), LOGS)
        remaining -= 175000
    return (start(name, "item_use" if kind == "item" else "spell_cast_kinds", actor, 60, index)
            + fixtures + before + body + after,
            [s["name"], kind, src, duration, window, "; ".join(notes) or "-"])


def write_cases(family, header, generate, limit=100):
    folder = ROOT / family
    (folder / "cases").mkdir(exist_ok=True)
    with (folder / "cases.tsv").open("w") as out:
        writer = csv.writer(out, delimiter="\t", lineterminator="\n")
        writer.writerow(["order", "entry", "scenario", *header.split()])
        for n, entry in enumerate(draw(family)[:limit], 1):
            name = f"census_{family[:-1]}_{n:03}_{entry}"
            text, metadata = generate(name, n, entry)
            (folder / "cases" / f"{name}.toml").write_text(text)
            writer.writerow([n, entry, name, *metadata])


if __name__ == "__main__":
    import sys
    sources = spell_frame()
    write_cases("spells", "name source source_id duration_ms observation_ms requirements",
                lambda name, n, i: spell_case(name, n, i, *sources[i]), int(sys.argv[1]))
