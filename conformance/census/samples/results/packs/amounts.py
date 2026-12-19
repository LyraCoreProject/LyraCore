"""Source dice for sample 1's direct spells. No inferred server RNG."""
import math
import struct
from collections import Counter

from calibration import unpack


def f32(number):
    return struct.unpack("<f", struct.pack("<f", number))[0]


def dice(row, level, index):
    # SpellCaster.cpp:1154-1190. No talent, combo or equipment bonus here.
    suffix = str(index)
    if row["maxLevel"] and level > row["maxLevel"]:
        level = row["maxLevel"]
    else:
        level = max(row["baseLevel"], level)
    delta = level - row["spellLevel"]
    base = f32(row["effectBasePoints" + suffix] +
               f32(delta * f32(row["effectRealPointsPerLevel" + suffix])))
    lower = row["effectBaseDice" + suffix]
    upper = int(f32(row["effectDieSides" + suffix] +
                    f32(delta * f32(row["effectDicePerLevel" + suffix]))))
    if upper in (0, 1):
        upper = lower
    return {f32(base + roll) for roll in range(min(lower, upper), max(lower, upper) + 1)}


def amounts(db, case, trace):
    player = trace["header"]["character_guid"]
    levels = {player: case["fixtures"][0]["level"]}
    errors, counts = [], Counter()
    shadowhorn = False
    buffet = Counter()
    # The triggered Flash of Light carries a custom base value. Bind one
    # parent launch to its own target, never infer a rank from the heal.
    auras = {}
    flash = {}
    for p in trace["packets"]:
        op = p["opcode"]
        if op == 169:
            for obj in unpack(p["fields"]).get("objects", []):
                if obj.get("guid") == player:
                    for key, value in obj.get("values", {}).items():
                        if key.startswith("field_") and 47 <= int(key[6:]) < 95:
                            auras[key] = value
                if "field_34" in obj.get("values", {}):
                    levels[obj["guid"]] = obj["values"]["field_34"]
        if op == 306:
            cast = unpack(p["fields"])
            if cast.get("caster") == player:
                # SpellEffects.cpp:4485–4501, d9173eca. Snapshot the
                # librams at launch before the triggered spell runs.
                if cast["spell"] in (19750, 19939, 19940, 19941, 19942, 19943):
                    bonus = 53 * (28853 in auras.values()) + 83 * (28851 in auras.values())
                    flash = {target: (cast["spell"], bonus) for target in cast["hits"]}
                elif cast["spell"] != 19993:
                    flash.clear()
            if cast.get("spell") == 6922 and player in cast.get("hits", []):
                shadowhorn = True
        if op not in (336, 592):
            continue
        f = unpack(p["fields"])
        level = levels.get(f.get("caster"))
        if not level:
            counts["unbound"] += 1
            continue
        sid = f["spell"]
        row = db.execute("SELECT * FROM spell_template WHERE entry=? AND build<=5875 "
                         "ORDER BY build DESC LIMIT 1", (sid,)).fetchone()
        healing = op == 336
        index = next((i for i in range(1, 4) if row[f"effect{i}"] == (10 if healing else 2)), None)
        if sid == 7651:  # periodic leech, same unmodified tick in this fixture
            index = 1
        if index is None or (f["caster"] != player and row["school"] == 0):
            counts["special"] += 1
            continue
        if healing and sid == 19993:
            if f["caster"] != player or f["target"] not in flash:
                counts["unbound"] += 1
                continue
            parent, bonus = flash.pop(f["target"])
            rank = db.execute("SELECT * FROM spell_template WHERE entry=? AND build<=5875 "
                              "ORDER BY build DESC LIMIT 1", (parent,)).fetchone()
            if not rank or rank["spellIconID"] != 242 or rank["effect1"] != 77:
                counts["unbound"] += 1
                continue
            allowed = {rounded + bonus for x in dice(rank, level, 1)
                       for rounded in (math.floor(x), math.ceil(x))}
        else:
            allowed = dice(row, level, index)
        if row["attributes"] & 0x80000 and row["spellLevel"]:
            def power(at):
                return db.execute("SELECT melee_damage FROM creature_classlevelstats "
                                  "WHERE class=1 AND level=?", (at,)).fetchone()[0]
            factor = f32(f32(power(level)) / f32(power(row["spellLevel"])))
            allowed = {f32(x * factor) for x in allowed}
        if healing:
            actual, critical, kind = f["amount"], f["critical"], "heal"
        else:
            actual = sum(f[k] for k in ("damage", "absorbed", "blocked", "resisted"))
            critical, kind = f["hit_info"] & 2, "damage"
        if shadowhorn and f["caster"] == player and not healing and row["school"] == 5:
            # SpellCaster.cpp:1680-1692,1709-1716,1737-1771. In this
            # short fixture the curse remains through the sole shadow bolt.
            curse = db.execute("SELECT * FROM spell_template WHERE entry=6922 AND build<=5875 "
                               "ORDER BY build DESC LIMIT 1").fetchone()
            assert curse["effectApplyAuraName3"] == 13 and curse["effectMiscValue3"] & 32
            modifier, = dice(curse, level, 3)
            coefficient = row[f"effectBonusCoefficient{index}"]
            assert coefficient >= 0
            allowed = {f32(x + f32(modifier * coefficient)) for x in allowed}
        # Flame Buffet applies its vulnerability before the damage log.
        # Both fire spells have a 1.0 coefficient. No expiry within this pull.
        if sid == 10452:
            modifier, = dice(row, level, 2)
            assert row["effectApplyAuraName2"] == 14 and row["effectMiscValue2"] == 4
            target = f["target"]
            buffet[target] = min(buffet[target] + modifier, modifier * row["stackAmount"])
        if not healing and row["school"] == 2 and buffet[f["target"]]:
            assert row[f"effectBonusCoefficient{index}"] == 1
            allowed = {x + buffet[f["target"]] for x in allowed}
        if critical and f["caster"] != player:
            errors.append("creature spell critical")
        if critical:
            allowed = {int(x) + (int(x) if row["dmgClass"] in (2, 3) else int(x) // 2) for x in allowed}
        # SpellCaster.cpp:1289, Random.cpp:80-88. Fractional damage
        # can round in either direction. Preserve holes in the dice set.
        allowed = {y for x in allowed for y in (math.floor(x), math.ceil(x))}
        if actual not in allowed:
            errors.append(f"{kind} {sid} {actual} outside {min(allowed)}..{max(allowed)}")
        counts[kind] += 1
    return errors, counts
