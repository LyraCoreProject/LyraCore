"""Packet-only pilot. Run with calibration.py on private sample 1 inputs."""
import csv
import json
import sqlite3
import sys
import tomllib
from pathlib import Path

from calibration import inspect, unpack

CADENCE = 1200  # CreatureAI.cpp UpdateSpellsList only
UPDATE = 100    # World.cpp MapUpdateInterval default
TOLERANCE = 100
SLACK = CADENCE + UPDATE + TOLERANCE


def window(anchor, lower, upper, blocking):
    early = anchor + max(0, lower - SLACK)
    late = anchor + upper + SLACK
    # A ready slot stays ready through a competing non-triggered cast.
    # Resume on the next eligible update, without a second random delay.
    for start, finish in sorted(blocking):
        if start <= late and finish >= early:
            late = max(late, finish + SLACK)
    return early, late


GATES = ("mana", "range", "target", "control", "other_casts", "other_requirements")


def check_slot(times, anchor, initial, repeat, probability, end, blocking, evidence):
    # True means proven open throughout the eligible interval. Missing keys
    # are unknown. No absence in the pilot requires such a certificate.
    gates_open = all(evidence.get(name) is True for name in GATES)
    for index, when in enumerate(times):
        low, high = initial if index == 0 else repeat
        early, late = window(anchor, low, high, blocking)
        if when < early:
            return "early"
        if when > late:
            if probability == 100 and gates_open:
                return "late"
            return "unchecked delay"
        anchor = when
    low, high = repeat if times else initial
    _, deadline = window(anchor, low, high, blocking)
    if end > deadline and probability == 100:
        return "missing" if gates_open else "unchecked gates"
    return "clear"


def mandatory_loot(db, entry, items):
    # Unconditional, ungrouped, positive-count rows only.
    required = db.execute("SELECT item,mincountOrRef FROM creature_loot_template WHERE entry=? "
                          "AND 10 BETWEEN patch_min AND patch_max AND ChanceOrQuestChance=100 "
                          "AND groupid=0 AND condition_id=0 AND mincountOrRef>0", (entry,))
    return all(items.get(item, 0) >= count for item, count in required)


def timeline(trace, case):
    starts = {"opening": 0}
    elapsed = 0
    for step in case["steps"]:
        starts[step["id"]] = elapsed
        elapsed += step["checkpoint"]["window_ms"]
    packets = []
    for packet in trace["packets"]:
        phase, ms = packet["checkpoint"], packet["received_after_ms"]
        when = None if ms is None else starts[phase] + ms
        packets.append((when, phase, packet["opcode"], unpack(packet["fields"])))
    return packets, starts.get("death", elapsed)


def timers(db, case, trace):
    events, end = timeline(trace, case)
    results = []
    for fixture in case["fixtures"]:
        if fixture["verb"] != "creature":
            continue
        entry = fixture["entry"]
        row = db.execute("SELECT s.* FROM creature_spells s JOIN creature_template c "
                         "ON c.spell_list_id=s.entry WHERE c.entry=? AND c.patch<=10 "
                         "ORDER BY c.patch DESC LIMIT 1", (entry,)).fetchone()
        if not row:
            continue
        guid = next(obj["guid"] for _, _, op, fields in events if op == 169
                    for obj in fields.get("objects", []) if obj.get("values", {}).get("field_3") == entry)
        signal = next((t for t, _, op, f in events if op == 316 and f["guid"] == guid
                       and f["reaction"] == 2), None)
        casts = []
        for index, (t, phase, op, f) in enumerate(events):
            if op != 305 or f["caster"] != guid:
                continue
            spell = f["spell"]
            finish = next((at for at, _, code, x in events[index + 1:] if code == 306
                           and x["caster"] == guid and x["spell"] == spell), None)
            if t is None and finish is not None and not any(
                    code == 482 and x.get("caster") == guid for at, _, code, x in events[index + 1:]
                    if at is None or at <= finish):
                # Untimed opening START. A possible start must fit before the first request.
                t = finish - f["duration"]
                if not -case["opening"]["window_ms"] <= t <= 0:
                    return ["unchecked opening"]
            if t is None:
                return ["unchecked opening"]
            casts.append((t, finish, spell))
        if signal is None:
            # Construct a witness only when the first observed slot is immediately ready.
            if not casts or casts[0][0] > 0 or not any(
                row[f"spellId_{i}"] == casts[0][2] and row[f"delayInitialMax_{i}"] == 0
                for i in range(1, 9)
            ):
                return ["unchecked anchor"]
            signal = casts[0][0]
        for i in range(1, 9):
            spell = row[f"spellId_{i}"]
            if not spell:
                continue
            def limits(kind):
                return tuple(1000 * row[f"delay{kind}{bound}_{i}"] for bound in ("Min", "Max"))
            starts = [t for t, _, sid in casts if sid == spell]
            busy = [(t, finish) for t, finish, sid in casts if sid != spell and finish is not None]
            # A packet-only absence beyond the deadline needs independent evidence
            # for every gate. Never assume gates open just because no denial was sent.
            results.append(check_slot(starts, signal, limits("Initial"), limits("Repeat"),
                                      row[f"probability_{i}"], end, busy, evidence={}))
    return results


def effects(db, case, trace):
    events, _ = timeline(trace, case)
    player = trace["header"]["character_guid"]
    entry = int(case["id"].split("_")[-1])
    def values(op):
        return [f for _, phase, code, f in events if code == op and phase != "opening"]
    if case["id"].startswith("census_creature"):
        for loot in values(352):
            counts = {item["entry"]: item["count"] for item in loot.get("items", [])}
            loot_id, = db.execute("SELECT loot_id FROM creature_template WHERE entry=? AND patch<=10 "
                                  "ORDER BY patch DESC LIMIT 1", (entry,)).fetchone()
            if not mandatory_loot(db, loot_id, counts):
                return False
        return True
    if entry == 20914:
        times = [(time, obj["values"]["field_47"]) for time, step, code, f in events
                 if step != "opening" and code == 169 for obj in f.get("objects", [])
                 if obj.get("guid") == player and "field_47" in obj.get("values", {})]
        return (len(times) == 2 and times[0][1] == entry and times[1][1] == 0
                and abs(times[1][0] - times[0][0] - 300000) <= 500)
    if entry == 8004:
        heals = values(336)
        return len(heals) == 1 and not heals[0]["critical"] and 170 <= heals[0]["amount"] <= 194
    if entry == 14290:
        go, = [f for f in values(306) if f["spell"] == entry]
        damage = [f for f in values(592) if f["spell"] == entry]
        return ((len(go["hits"]) == 1 and len(damage) == 1 and damage[0]["damage"] > 0)
                or (not damage and len(go["misses"]) == 1 and go["misses"][0]["reason"] == 1))
    if entry == 4987:
        return any(x["spell"] == 3409 for f in values(635) for x in f["dispelled"])
    if entry == 24696:
        pets = {o["guid"] for f in values(169) for o in f["objects"] if o.get("values", {}).get("field_3") == 15186}
        return any(e["kind"] == 97 and set(e["targets"]) == pets and pets
                   for f in values(588) for e in f["effects"])
    raise ValueError("outside the five-spell pilot")


def trial(folder, frame, world):
    db = sqlite3.connect(f"file:{world}?mode=ro&immutable=1", uri=True)
    db.row_factory = sqlite3.Row
    with frame.open() as handle:
        rows = {r["scenario"]: r for r in csv.DictReader(handle, delimiter="\t")}
    for sample in ("creature", "spell"):
        for n in range(1, 6):
            path = next(folder.glob(f"census_{sample}_{n:03}_*.first.json"))
            key = path.name.split(".")[0]
            recipe = folder / (key + ".toml")
            case = tomllib.loads(recipe.read_text())
            sides = []
            for side in ("first", "repeat"):
                src = folder / f"{key}.{side}.json"
                trace = json.loads(src.read_bytes())
                facts, errors = inspect(src, recipe, rows.get(key), db)
                errors.extend(reason for reason in timers(db, case, trace) if reason != "clear")
                if not effects(db, case, trace):
                    errors.append("effect")
                sides.append((facts, errors))
            print(key, "invariants" if sides[0][0] == sides[1][0] else "difference", sides[0][1], sides[1][1])
    return db


def controls(folder, frame, db):
    with frame.open() as handle:
        rows = {r["scenario"]: r for r in csv.DictReader(handle, delimiter="\t")}

    def reject(sample, n, op, field, actual, expected_error):
        path = next(folder.glob(f"census_{sample}_{n:03}_*.first.json"))
        key = path.name.split(".")[0]
        trace = json.loads(path.read_bytes())
        packet = next(p for p in trace["packets"] if p["opcode"] == op and
                      p["checkpoint"] != "opening" and field in p["fields"] and
                      (op != 306 or unpack(p["fields"])["caster"] != trace["header"]["character_guid"]))
        packet["fields"][field]["value"] = actual
        recipe = folder / (key + ".toml")
        facts, errors = inspect(path, recipe, rows.get(key), db, trace)
        other, _ = inspect(folder / f"{key}.repeat.json", recipe, rows.get(key), db)
        if facts != other:
            errors.append("invariant difference")
        assert any(e.startswith(expected_error) for e in errors), (field, errors)
        print("rejected", field, expected_error)

    reject("spell", 1, 304, "reason", 100, "invariant difference")
    reject("creature", 3, 306, "spell", 999999, "ability")
    reject("creature", 1, 464, "xp", 999999, "xp")
    # The guaranteed-loot fixture uses an actual row outside the ten-draw
    # sample because none of its five creatures has a direct guaranteed item.
    assert mandatory_loot(db, 60, {4656: 1}) and not mandatory_loot(db, 60, {})
    print("rejected missing guaranteed item 4656")
    row = db.execute("SELECT * FROM creature_spells WHERE entry=70370").fetchone()
    initial = (row["delayInitialMin_1"] * 1000, row["delayInitialMax_1"] * 1000)
    repeat = (row["delayRepeatMin_1"] * 1000, row["delayRepeatMax_1"] * 1000)
    probability = row["probability_1"]
    assert probability == 100
    early, late = window(0, *initial, [])
    # Synthetic fully visible interval, no blocked updates. A hidden gate
    # must give a different verdict from an open gate on the same interval.
    visible = dict.fromkeys(GATES, True)
    def verdict(times, gates=visible):
        return check_slot(times, 0, initial, repeat, probability, late + 1, [], gates)
    assert verdict([early]) == verdict([late]) == "clear"
    assert verdict([early - 1]) == "early"
    assert verdict([]) == "missing"
    for name in GATES:
        assert verdict([], {**visible, name: None}) == "unchecked gates"
    print("rejected early cast", early - 1, "and missing guaranteed cast at", late + 1)


if __name__ == "__main__":
    folder, frame, world = map(Path, sys.argv[1:])
    controls(folder, frame, trial(folder, frame, world))
