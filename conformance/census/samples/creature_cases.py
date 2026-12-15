"""Generate the creature transaction and its pre-score ability and loot context."""
from collections import defaultdict

from cases import LOGS, TARGET, cast, learn, spawn, start, step, write_cases
from frames import creatures, db, spells

lists = {r["entry"]: r for r in db.execute("select * from creature_spells")}
events = defaultdict(list)
actions = defaultdict(set)
for row in db.execute("select * from creature_ai_events order by id"):
    events[row["creature_id"]].append(row)
for row in db.execute("select * from creature_ai_scripts where command=15"):
    actions[row["id"]].add(row["datalong"])

COMBAT = LOGS.copy()
COMBAT.update({150: "chat", 311: "duration", 323: "attack", 781: "combat",
               766: "speed", 337: "energize", 313: "channel", 314: "channel"})
BOLTS = (686, 695, 705, 1088, 1106, 7641, 11659, 11660)
CURSES = (702, 1108, 6205, 7646, 11707, 11708)


def joined(ids):
    return ",".join(map(str, sorted(ids))) or "-"


def case(name, n, entry):
    c = creatures[entry]
    level = min(59, max(4, c["level_min"] + 3))
    curse = max(i for i in CURSES if spells[i]["spellLevel"] <= level)
    bolt = max(i for i in BOLTS if spells[i]["spellLevel"] <= level)
    abilities = set()
    delay = 0
    if (row := lists.get(c["spell_list_id"])) is not None:
        for j in range(1, 9):
            if (ability := row[f"spellId_{j}"]):
                abilities.add(ability)
                delay = max(delay, row[f"delayInitialMax_{j}"])
    for event in events[entry]:
        for j in range(1, 4):
            abilities.update(actions[event[f"action{j}_script"]])
        if event["event_type"] == 0:
            delay = max(delay, (event["event_param2"] + 999) // 1000)

    # Observe through each opening timer. EventAI times are ms, spell lists use seconds.
    wait = max(8, delay + 3) * 1000
    normal = c["type"] != 8
    xp = normal and c["xp_multiplier"] > 0 and not (c["static_flags1"] & 2)
    text = start(name, "kill_experience", ("human", "warlock"), level, n + 100)
    text += spawn(entry, 2) + learn(curse) + learn(18761)
    if normal and level >= 6:
        text += learn(bolt)
    text += step("aggro", cast(curse, TARGET), 2000, [305, 304, 306],
                 [(306, "spell", curse)], COMBAT)
    if normal and level >= 6:
        text += step("pressure", cast(bolt, TARGET), wait, [305, 304, 306],
                     [(306, "spell", bolt)], COMBAT)
    else:
        text += step("observe", "QUERY_TIME", wait, [463, 305, 304, 306], (), COMBAT)
    checks = [(306, "spell", 18761), (815, "spell", 18761)]
    if xp:
        checks.append((464, "kind", 0))
    text += step("death", cast(18761, TARGET), 2000, [305, 304, 306, 815, 501, 464],
                 checks, COMBAT)
    text += step("loot", f"LOOT, target = {TARGET}", 1200, [352, 353],
                 [(352, "loot_type", 1)])
    text += step("release", f"LOOT_RELEASE, target = {TARGET}", 1000, [353],
                 [(353, "result", 1)])
    return text, [c["name"], level, c["level_min"], c["level_max"], c["faction"],
                  wait, c["spell_list_id"], joined(abilities), joined(e["id"] for e in events[entry]),
                  c["script_name"] or "-", c["loot_id"], c["gold_min"], c["gold_max"],
                  "kill" if xp else "zero"]


if __name__ == "__main__":
    write_cases("creatures", "name player_level min_level max_level faction observe_ms "
                "spell_list potential_spells event_ids script loot gold_min gold_max xp", case)
