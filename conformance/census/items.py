"""Generate collection turn-ins where the GM can supply all required stacks."""
from generate import db, latest, emit, prefix, rows, spawn, step, write
import sqlite3
from ordinary import player_race


def collection(q, giver, end):
    entry = q["entry"]
    needs = [(q[f"ReqItemId{i}"], q[f"ReqItemCount{i}"]) for i in range(1, 5) if q[f"ReqItemId{i}"]]
    level = min(60, max(1, q["MinLevel"]))
    body = prefix(level, needs).replace('class = "mage"', 'class = "warrior"')
    body = body.replace('race = "human"', f'race = "{player_race(giver)}"')
    body = body.replace("[[fixtures]]", '''[rules.character_scope]
name = "collection_player"
reason = "Keep the quest log, balances and inventory links."
packets = []

[[fixtures]]''', 1)
    body += spawn(giver)
    role = "npc"
    if giver != end:
        role = "finish"
        body += spawn(end, "creature", role, -2)
    arg = f"entry = {entry}"
    body += step("accept", "QUESTGIVER_ACCEPT_QUEST", [382], arg, values=True)
    body += step("complete", "QUESTGIVER_COMPLETE_QUEST", [395], arg, role, check=(395, "entry", entry), values=True)
    body += step("offer", "QUESTGIVER_REQUEST_REWARD", [397], arg, role, check=(397, "entry", entry), values=True)
    awarded = sum(bool(q[f"RewItemId{i}"]) for i in range(1, 5)) + bool(q["RewChoiceItemId1"])
    replies = [170] * len(needs) + [358] * awarded
    replies += [292] * sum(bool(q[f"RewRepFaction{i}"]) for i in range(1, 6))
    replies += ([464] if q["RewXP"] and level < 60 else []) + [401]
    if q["NextQuestInChain"]:
        replies.append(392)
    body += step("turn_in", "QUESTGIVER_CHOOSE_REWARD", replies, arg + ", choice = 0", role,
                 check=(401, "entry", entry), values=True)
    body = body.replace('stream = "values" }]', 'stream = "values" }, { opcode = 259, stream = "emote" }]')
    for slot in range(awarded):
        identity = "reward_stack" if slot == 0 else f"reward_stack_{slot}"
        body += f'''
[[rules.identities]]
name = "{identity}"
reason = "The reward has an allocated item GUID. Identity consistency is unchecked: single sample."
opcode = 169
path = ["objects", "0", "values", "field_{536 + 2 * slot}"]
'''
    emit("quest", f"{entry}_collection", body, entry, 50, "ordinary")


def collections():
    db.row_factory = sqlite3.Row
    relations = [dict(db.execute(f"SELECT quest,min(id) FROM creature_{table} WHERE 10 BETWEEN patch_min AND patch_max GROUP BY quest"))
                 for table in ("questrelation", "involvedrelation")]
    for q in latest("quest_template", "*"):
        key = q["entry"]
        if not q["ReqItemId1"] or not all(key in r for r in relations):
            continue
        if any(q[k] for k in ("Type", "SuggestedPlayers", "ReqCreatureOrGOId1", "PrevQuestId", "SrcItemId",
                              "RequiredCondition", "RequiredClasses", "RequiredRaces", "SpecialFlags",
                              "RequiredSkill", "RewSpellCast", "RewSpell", "RepObjectiveFaction")):
            continue
        collection(q, relations[0][key], relations[1][key])
    write("collection.tsv", "id family members priority tags sha256", rows)
    print(len(rows))


if __name__ == "__main__":
    collections()
