"""Prioritize single-player quest transactions without combat prerequisites."""
import sqlite3
from generate import db, latest, emit, prefix, spawn, step, rows, write


def player_race(giver):
    row = db.execute("""SELECT f.hostile_mask FROM creature_template c
        JOIN faction_template f ON f.id=c.faction
        WHERE c.entry=? AND c.patch<=10 AND f.build<=5875
        ORDER BY c.patch DESC, f.build DESC LIMIT 1""", (giver,)).fetchone()
    return "orc" if row and row[0] & 2 else "human"


def transaction(q, giver, end):
    entry = q["entry"]
    level = max(1, min(60, q["MinLevel"]))
    body = prefix(level).replace('class = "mage"', 'class = "warrior"')
    body = body.replace('race = "human"', f'race = "{player_race(giver)}"')
    body = body.replace("[[fixtures]]", '''[rules.character_scope]
name = "quest_player"
reason = "Track the quest log, money and experience on the player."
packets = []

[[fixtures]]''')
    body += spawn(giver)
    target = "npc"
    if end != giver:
        target = "finish"
        body += spawn(end, "creature", target, -2)
    args = f"entry = {entry}"
    body += step("accept", "QUESTGIVER_ACCEPT_QUEST", [382], args, values=True)
    body += step("complete", "QUESTGIVER_COMPLETE_QUEST", [397], args, target,
                 check=(397, "entry", entry), values=True)
    replies = ([292] if q["RewRepFaction1"] else []) + ([464] if q["RewXP"] and level < 60 else []) + [401]
    if q["NextQuestInChain"]:
        replies.append(392)
    body += step("turn_in", "QUESTGIVER_CHOOSE_REWARD", replies,
                 args + ", choice = 0", target, check=(401, "entry", entry), values=True)
    body = body.replace('stream = "values" }]', 'stream = "values" }, { opcode = 259, stream = "emote" }]')
    for field in ["title", "text"]:
        body += f'''
[[rules.data_fields]]
name = "quest_{field}"
reason = "Tier 1 substitutes fixture prose for quest text."
opcode = 397
path = ["{field}"]
'''
    emit("quest", f"{entry}_delivery", body, entry, 250 if entry in (783, 40, 85, 109, 163, 165, 5) else 120, "ordinary")


def ordinary():
    db.row_factory = sqlite3.Row
    links = []
    for table in ("questrelation", "involvedrelation"):
        links.append(dict(db.execute(f"SELECT quest,min(id) FROM creature_{table} WHERE 10 BETWEEN patch_min AND patch_max GROUP BY quest")))
    scope = []
    for q in latest("quest_template", "*"):
        entry = q["entry"]
        if q["Type"] == 62 or q["SuggestedPlayers"] > 1:
            group = "coordinated"
        elif q["Type"] in (1, 81, 41):
            group = "needs_group_review"
        else:
            group = "ordinary_candidate"
        scope.append((entry, group, q["Type"], q["SuggestedPlayers"]))
        if group != "ordinary_candidate" or not all(entry in link for link in links):
            continue
        if any(q[key] for key in ("ReqItemId1", "ReqCreatureOrGOId1", "PrevQuestId", "SrcItemId",
                "RequiredCondition", "RequiredClasses", "RequiredRaces", "RewItemId1", "RewChoiceItemId1",
                "SpecialFlags", "RequiredSkill", "RewSpellCast", "RewSpell", "RepObjectiveFaction")):
            continue
        transaction(q, links[0][entry], links[1][entry])
    write("scope.tsv", "quest group type suggested_players", scope)


if __name__ == "__main__":
    ordinary()
    write("delivery.tsv", "id family members priority tags sha256", sorted(rows, key=lambda r: -r[3]))
    print(len(rows))
