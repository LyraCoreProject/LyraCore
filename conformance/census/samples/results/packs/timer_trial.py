"""Packet-only pilot. Run with calibration.py on private sample 1 inputs."""
import csv
import json
import math
import sqlite3
import sys
import tomllib
from pathlib import Path

from calibration import inspect, unpack

CADENCE = 1200  # CreatureAI.cpp UpdateSpellsList only
UPDATE = 100    # World.cpp MapUpdateInterval default
TOLERANCE = 100
SLACK = CADENCE + UPDATE + TOLERANCE


def creature_case(case):
    # Both census prefixes end in the population, draw number and entry.
    return case["id"].rsplit("_", 2)[0].endswith("_creature")


def window(anchor, lower, upper, blocking):
    early = anchor + max(0, lower - SLACK)
    late = anchor + upper + SLACK
    # A ready slot stays ready through a competing non-triggered cast.
    # Resume on the next eligible update, without a second random delay.
    for start, finish in sorted(blocking):
        if start <= late and finish >= early and finish > anchor:
            late = max(late, finish + SLACK)
    return early, late


GATES = ("mana", "range", "target", "control", "other_casts", "other_requirements")


def check_slot(times, anchor, initial, repeat, probability, end, blocking, evidence):
    # True means proven open throughout the eligible interval. Missing keys
    # are unknown. No absence in the pilot requires such a certificate.
    gates_open = all(evidence.get(name) is True for name in GATES)
    for index, when in enumerate(times):
        low, high = initial if index == 0 else repeat
        early, late = window(anchor, low, high, [(a, b) for a, b in blocking if a < when])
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


def timeline(trace, case, clock=None):
    starts = {"opening": 0}
    elapsed = 0
    for step in case["steps"]:
        starts[step["id"]] = elapsed
        elapsed += step["checkpoint"]["window_ms"]
    if clock:
        origin = clock.get("aggro", min(clock.values()))
        starts.update({name: ms - origin for name, ms in clock.items()})
        starts["opening"] = -origin
    packets = []
    for packet in trace["packets"]:
        phase, ms = packet["checkpoint"], packet["received_after_ms"]
        when = None if ms is None else starts[phase] + ms
        packets.append((when, phase, packet["opcode"], unpack(packet["fields"])))
    if clock:
        last = case["steps"][-1]
        elapsed = starts[last["id"]] + last["checkpoint"]["window_ms"]
    return packets, starts.get("death", elapsed)


def close_for_throw(case, clock, events, guid, end):
    """Bound the whole remaining path, including an idle spline begun at login."""
    moves = [step for step in case["steps"] if "movement" in step["send"]]
    if not moves:
        return None
    final = moves[-1]
    point = final["send"]["movement"]
    since = clock[final["id"]] - clock.get("aggro", min(clock.values()))
    segments = [(ms, f) for ms, _, op, f in events if op == 221 and f.get("guid") == guid and ms < end]
    if not segments or segments[0][0] > since:
        return None
    # In these flat, unmounted fixtures both combat reaches are at least
    # 1.5 yards. Range 54's five-yard minimum uses distance minus both.
    def inside(pos):
        return math.dist([point[k] for k in "xyz"], [pos[k] for k in "xyz"]) < 8

    for i, (start, f) in enumerate(segments):
        if i + 1 < len(segments) and segments[i + 1][0] < since:
            continue
        if not inside(f["position"]):
            return None
        if f["kind"] != 1 and (f.get("offsets") != [] or not inside(f["destination"])):
            return None
    # Every point on a straight segment between two points in a ball
    # stays inside. Confirm arrival by at least one actual melee swing.
    if any(ms >= since and op == 330 and f["attacker"] == guid and not f.get("spell")
           for ms, _, op, f in events):
        return since
    return None


def timers(db, case, trace, clock=None):
    events, end = timeline(trace, case, clock)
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
        updates = [(t, phase, obj.get("values", {})) for t, phase, op, f in events if op == 169
                   for obj in f.get("objects", []) if obj.get("guid") == guid]
        engaged = any(phase == "opening" and v.get("field_46", 0) & 0x80000
                      for _, phase, v in updates)
        bracket = 0
        if clock:
            if not any(phase == "opening" for _, phase, _ in updates):
                return ["unchecked visibility"]
            start = min(clock.values()) - clock.get("aggro", min(clock.values()))
            if engaged or (signal is not None and signal < start):
                return ["unchecked pre-pull"]
            if signal is None:
                signal = next((t for t, _, op, f in events if op == 323
                               and f["attacker"] == guid and
                               f.get("victim") == trace["header"]["character_guid"]), None)
                if signal is None:
                    signal = next((t for t, _, v in updates if t >= start and
                                   v.get("field_46", 0) & 0x80000), None)
                if signal is None or signal < start:
                    return ["unchecked acquisition"]
                # Fallback bracket, from first possible contact through combat
                # evidence. Only usable with a single initial timer.
                if sum(bool(row[f"spellId_{i}"]) for i in range(1, 9)) != 1:
                    return ["unchecked shared anchor"]
                bracket = signal - start + TOLERANCE
                signal = start
        elif engaged:
            # The first visible reaction can be a later target switch.
            signal = None
        casts = []
        for index, (t, phase, op, f) in enumerate(events):
            if op != 305 or f["caster"] != guid or (t is not None and t >= end):
                continue
            spell = f["spell"]
            finish = next((at for at, _, code, x in events[index + 1:] if code == 306
                           and x["caster"] == guid and x["spell"] == spell), None)
            if t is None and finish is not None and not any(
                    code == 482 and x.get("caster") == guid for at, _, code, x in events[index + 1:]
                    if at is None or at <= finish):
                # Untimed opening START. A possible start must fit before the first request.
                t = finish - f["duration"]
                if not -case["opening"]["window_ms"] - TOLERANCE <= t <= 0:
                    return ["unchecked opening"]
            if t is None:
                return ["unchecked opening"]
            # SpellDuration.dbc row 105, Rain of Fire. Attribute 0x04
            # keeps the caster occupied after GO unless interrupted.
            channel = db.execute("SELECT attributesEx, durationIndex FROM spell_template "
                                 "WHERE entry=? AND build<=5875 ORDER BY build DESC LIMIT 1",
                                 (spell,)).fetchone()
            if finish is not None and channel and channel[0] & 4 and channel[1] == 105:
                finish += 9000
            casts.append((t, finish, spell))
        censored = signal is None and engaged and casts and casts[0][0] >= 0
        if censored:
            # The opening is left-censored. Evaluate repeats, never reject an
            # initial cast relative to a later reaction. No unique first deadline.
            results.append("unchecked initial")
            signal = casts[0][0]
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
            flags = row[f"castFlags_{i}"]
            # Same spell in complementary slots. A single cast consumes only
            # one slot. In the stationary melee fixture the melee slot alone
            # can explain the casts when a melee swing confirms contact.
            twins = [row[f"castFlags_{j}"] for j in range(1, 9) if row[f"spellId_{j}"] == spell]
            if len(twins) > 1:
                melee = any(op == 330 and f["attacker"] == guid for _, _, op, f in events)
                if not (melee and any(x & 64 for x in twins) and any(x & 128 for x in twins)):
                    results.append("unchecked duplicate slots")
                    continue
                if flags & 128:
                    continue
            target = row[f"castTarget_{i}"]
            if not starts and target == 5 and creature_case(case):
                # Solo, no pet, only the top threat exists.
                continue
            if not starts and target == 17:
                hp = [v["field_22"] for t, _, v in updates
                      if (t is None or t < end) and "field_22" in v]
                if hp and min(hp) >= 100 - (row[f"targetParam2_{i}"] or 50):
                    continue
            # A normal slot is also occupied by its own previous cast.
            busy = [] if flags & 3 else [(t, finish) for t, finish, sid in casts if finish is not None]
            if clock and spell == 17052:
                # 20511 is the primary-target stun applied by 5246. Require
                # both aura and flag, and observe both clearing on that NPC.
                stunned = None
                for t, _, values in updates:
                    if values.get("field_46", 0) & 0x40000 and values.get("field_79") == 20511:
                        stunned = t
                    elif (stunned is not None and "field_46" in values
                          and not values["field_46"] & 0x40000 and values.get("field_79") == 0):
                        if any(stunned + TOLERANCE < t0 < t - TOLERANCE for t0 in starts):
                            results.append("cast during stun")
                        busy.append((stunned, t))
                        stunned = None
            if clock and spell == 10277:
                closed = close_for_throw(case, clock, events, guid, end)
                if closed is not None:
                    if any(t > closed + UPDATE + TOLERANCE for t in starts):
                        results.append("too close")
                        continue
                    busy.append((closed, end))
            if clock and "approach1" not in clock and target == 1:
                spell_range = db.execute("SELECT rangeIndex FROM spell_template WHERE entry=? "
                                         "AND build<=5875 ORDER BY build DESC LIMIT 1", (spell,)).fetchone()
                if spell_range and spell_range[0] == 2:
                    # Standard-reach stationary player and humanoid, one
                    # straight approach. Spell.cpp:6878-6902 and Unit.cpp:10374.
                    at = case["fixtures"][0]["at"]
                    for ms, _, op, f in events:
                        if op != 221 or f.get("guid") != guid or f.get("offsets") != []:
                            continue
                        if "destination" not in f or ms < signal:
                            continue
                        def distance(point):
                            return math.hypot(point["x"] - at["x"], point["y"] - at["y"])
                        a, b = distance(f["position"]), distance(f["destination"])
                        reach = 1.5 * 2 + 1.33333337 + 1
                        if a > reach > b:
                            busy.append((ms, ms + math.ceil(f["duration"] * (a - reach) / (a - b))))
                            break
            # A packet-only absence beyond the deadline needs independent evidence
            # for every gate. Never assume gates open just because no denial was sent.
            if censored and not starts:
                continue
            anchor = starts[0] if censored else signal
            initial = (0, 0) if censored else limits("Initial")
            initial = (initial[0], initial[1] + bracket)
            results.append(check_slot(starts, anchor, initial, limits("Repeat"),
                                      row[f"probability_{i}"], end, busy, evidence={}))
    return results


def effects(db, case, trace):
    events, _ = timeline(trace, case)
    player = trace["header"]["character_guid"]
    entry = int(case["id"].split("_")[-1])
    def values(op):
        return [f for _, phase, code, f in events if code == op and phase != "opening"]
    if creature_case(case):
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
        return len(heals) == 1 and not heals[0]["critical"] and 170 <= heals[0]["amount"] <= 195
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
        if op in (592, 336):
            from amounts import amounts
            errors.extend(amounts(db, tomllib.loads(recipe.read_text()), trace)[0])
        other, _ = inspect(folder / f"{key}.repeat.json", recipe, rows.get(key), db)
        if facts != other:
            errors.append("invariant difference")
        assert any(e.startswith(expected_error) for e in errors), (field, errors)
        print("rejected", field, expected_error)

    reject("spell", 1, 304, "reason", 100, "invariant difference")
    reject("creature", 3, 306, "spell", 999999, "ability")
    reject("creature", 1, 464, "xp", 999999, "xp")
    reject("creature", 1, 592, "damage", 999999, "damage")
    reject("spell", 2, 336, "amount", 196, "heal")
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
