"""Record the preselected solo quests separately from the rolling census."""
from concurrent.futures import ThreadPoolExecutor
import sqlite3
import sys
import time
import tomllib

import capacity
from generate import D, HERE, db, latest, prefix, spawn, step
from ordinary import player_race

ROOT = D / "solo100"
BASE = HERE / "baseline/solo100"
IDS = list(map(int, (BASE / "quests.txt").read_text().split()))
db.row_factory = sqlite3.Row
QUESTS = {q["entry"]: q for q in latest("quest_template", "*") if q["entry"] in IDS}
GIVER, END, OBJECT_START, OBJECT_END = [
    dict(db.execute(f"SELECT quest,min(id) FROM {kind}_{role} WHERE 10 BETWEEN patch_min AND patch_max GROUP BY quest"))
    for kind in ("creature", "gameobject") for role in ("questrelation", "involvedrelation")
]
RACES = "human orc dwarf nightelf undead tauren gnome troll".split()
CLASSES = "warrior paladin hunter rogue priest - shaman mage warlock - druid".split()
DROPS = {1126: 13301, 3824: 9176, 4642: 9621, 7731: 14661, 6024: 12248, 8333: 15209}
CHESTS = {483: [2238,2237,2239,2240], 3449: [9239,9240,9241,9242], 3741: [9999], 4681: [12681], 3761: [10039]}


def name(k):
    return f"census_sample_{k}_collection"


def character(k):
    q = QUESTS[k]
    race = player_race(END.get(k, GIVER.get(k)))
    mask = q["RequiredRaces"]
    if mask and not mask & (1 << RACES.index(race)):
        race = RACES[(mask & -mask).bit_length()-1]
    job = CLASSES[max(0, q["RequiredClasses"].bit_length()-1)]
    if job == "shaman":
        race = "orc"
    return race, job


OBJECTS = {498: [1721,1722], 957: [16393], 4288: [164956]}
DIALOGUE = {3141: (1796, range(1813,1818)), 6566: (4477, range(5733,5739))}
KILLS = {245, 5535, 2980, 7828}


def objectives(k):
    fixtures = actions = ""
    q = QUESTS[k]
    if k in DIALOGUE:
        hello, texts = DIALOGUE[k]
        actions += step("hello", "GOSSIP_HELLO", [381], check=(381,"text_id",hello), values=True)
        for i, text in enumerate(texts):
            actions += step(f"listen_{i}", "GOSSIP_SELECT_OPTION", [381], "index = 0", check=(381,"text_id",text), values=True)
        actions += step("finish_story", "GOSSIP_SELECT_OPTION", [382,408], "index = 0", check=(408,"entry",k), values=True)
    if k in KILLS:
        for i in range(1,5):
            for j in range(q[f"ReqCreatureOrGOCount{i}"]):
                fixtures += spawn(q[f"ReqCreatureOrGOId{i}"], "creature", f"victim_{i}_{j}", 6)
        for i in range(2):
            actions += step(f"cast_{i}", "CAST_SPELL", [305,304,306], "spell_id = 28524", None, 2500, (306,"spell",28524), values=True)
    for i, obj in enumerate(OBJECTS.get(k, [])):
        role = f"object_{i}"
        fixtures += spawn(obj, "gameobject", role)
        actions += step(f"use_{i}", "GAMEOBJ_USE", [409], "", role, 5500, (409,"entry",k), values=True)
    drops = [DROPS[k]] * (3 if k == 8333 else 1) if k in DROPS else CHESTS.get(k, [])
    for i, entry in enumerate(drops):
        role = f"loot_{i}"
        chest = k in CHESTS
        if chest:
            entry = db.execute("SELECT entry FROM gameobject_template WHERE type=3 AND data1=? AND patch<=10 ORDER BY patch DESC LIMIT 1", (entry,)).fetchone()[0]
        fixtures += spawn(entry, "gameobject" if chest else "creature_corpse", role)
        actions += step(f"open_{i}", "GAMEOBJ_USE" if chest else "LOOT", [352], "", role, 6000 if chest else 500, (352,"loot_type",1), values=True)
        item = q["ReqItemId2" if k == 8333 else f"ReqItemId{i+1}"]
        actions += step(f"take_{i}", "AUTOSTORE_LOOT_ITEM", [410,354,358], "slot = 0", None, 500, (358,"entry",item), True)
        if not chest:
            actions += step(f"release_{i}", "LOOT_RELEASE", [353], "", role, values=True)
    return fixtures, actions


def scenario(k):
    q = QUESTS[k]
    if k not in END and k not in OBJECT_END:
        return
    if q["SpecialFlags"] & 2 and k not in OBJECTS and k not in DIALOGUE:
        return
    level = max(1, min(60, q["MinLevel"]))
    race, job = character(k)
    needs = [(q[f"ReqItemId{i}"], q[f"ReqItemCount{i}"]) for i in range(1,5) if q[f"ReqItemId{i}"]]
    grants = [(e,c) for e,c in needs if e != q["SrcItemId"]]
    extra, actions = objectives(k)
    if actions:
        grants = {498: [(3467,1),(3499,1)], 8333: [(14344,1)], 3761: [(11018,19)]}.get(k,[])
    if k in KILLS:
        level, job = 60, "mage"
        if race == "orc":
            race = "troll"
    pos = 500 + IDS.index(k)
    body = prefix(level, grants, [28524] if k in KILLS else [], at=(1,16000-300*(pos%30),16500-300*(pos//30),500))
    body = body.replace('"human"',f'"{race}"').replace('"mage"',f'"{job}"')
    body = body.replace("[[fixtures]]",'''[rules.character_scope]
name = "quest_player"
reason = "Track quest progress, inventory, money and experience."
packets = []

[[fixtures]]''',1)
    staged = k in DROPS or k in KILLS or k not in GIVER or q["PrevQuestId"] or q["RequiredSkill"]
    if staged:
        body += f'\n[[fixtures]]\nverb = "quest"\nentry = {k}\nstate = "{"incomplete" if actions else "complete"}"\n'
    end = END.get(k) or OBJECT_END[k]
    start = end if staged else GIVER[k]
    role = "npc" if start == end else "finish"
    body += spawn(start, "gameobject" if staged and k in OBJECT_END else "creature")
    if role == "finish":
        body += spawn(end, "creature" if k in END else "gameobject", role, -2)
    body += extra
    arg = f"entry = {k}"
    if not staged:
        body += step("accept","QUESTGIVER_ACCEPT_QUEST",[358,382] if q["SrcItemId"] else [382],arg,values=True)
    body += actions
    op = 395 if needs and q["RequestItemsText"] else 397
    body += step("complete","QUESTGIVER_COMPLETE_QUEST",[op],arg,role,check=(op,"entry",k),values=True)
    if op == 395:
        body += step("offer","QUESTGIVER_REQUEST_REWARD",[397],arg,role,check=(397,"entry",k),values=True)
    awarded = sum(bool(q[f"RewItemId{i}"]) for i in range(1,5)) + bool(q["RewChoiceItemId1"])
    replies = [170]*len(needs) + [358]*awarded
    for i in range(1,6):
        faction = q[f"RewRepFaction{i}"]
        if faction in {609,349,893,470,21}:
            replies.append(291)
        if faction:
            replies.append(292)
    replies += ([464] if q["RewXP"] and level < 60 else []) + [401]
    if q["NextQuestInChain"]:
        replies.append(392)
    body += step("turn_in","QUESTGIVER_CHOOSE_REWARD",replies,arg+", choice = 0",role,check=(401,"entry",k),values=True)
    body = body.replace('stream = "values" }]', 'stream = "values" }, { opcode = 259, stream = "emote" }]')
    if q["RewSpellCast"] or q["RewSpell"]:
        body = body.replace('stream = "emote" }]', 'stream = "emote" }, { opcode = 306, stream = "spell" }, { opcode = 299, stream = "learn" }]')
    if k == 986:
        body = body.replace('stream = "emote" }]', 'stream = "emote" }, { opcode = 150, stream = "chat" }]')
    if k == 1145:
        body += '''
[[rules.identities]]
name = "source_item_guid"
reason = "The quest allocates a new source item on acceptance. Identity consistency is unchecked: single sample."
opcode = 169
path = ["objects", "0", "values", "field_536"]
'''
    for slot in range(awarded):
        identity = "reward_stack" if slot == 0 else f"reward_stack_{slot}"
        body += f'''
[[rules.identities]]
name = "{identity}"
reason = "The server allocates the reward GUID. Identity consistency is unchecked: single sample."
opcode = 169
path = ["objects", "0", "values", "field_{536 + 2 * slot}"]
'''
    return f'schema_version = 3\nid = "{name(k)}"\nbehavior = "quest"\n\n' + body


def record(keys):
    cases = []
    for k in keys:
        if (ROOT / "traces" / f"{name(k)}.json").exists():
            continue
        text = scenario(k)
        if text:
            assert tomllib.loads(text)["id"] == name(k)
            for folder in (ROOT / "cases", D / "wire/scenarios"):
                (folder / f"{name(k)}.toml").write_text(text)
            cases.append(name(k))
    print(len(cases), "cases", flush=True)
    def batch(ids):
        log = ROOT / "logs" / f"record-{time.time_ns()}.log"
        rc = capacity.invoke([D/"ledger/bin/argus-record", D/"wire", ROOT/"traces", *ids],log)
        print(rc,log.name,len(ids),flush=True)
    with ThreadPoolExecutor(max_workers=3) as pool:
        list(pool.map(batch, [cases[i:i+7] for i in range(0,len(cases),7)]))


if __name__ == "__main__":
    with capacity.lock("record"):
        record(list(map(int,sys.argv[1:])) or IDS)
