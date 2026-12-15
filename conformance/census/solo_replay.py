"""Run each verified sample transaction once on the cached census build."""
import json
import os
import subprocess
import sys
import time
import tomllib

import capacity
import replay
import report
import seed
from solo import HERE, IDS, ROOT, QUESTS, OBJECT_END, db, name

CORE = "1263a9aefff4a01265a23b80bc06f78b8675cebc"
ADAPTER = "148b3f11aaf48453947b1bbcafaa6a9d4591143ebc39d057f50ad21db622e85e"
report.D = ROOT
RESULTS = ROOT / "results"


def fixture(path):
    k = int(path.stem.split("_")[2])
    q = QUESTS[k]
    yield from seed.statements(path)
    fields = {"src_item": q["SrcItemId"], "src_item_count": q["SrcItemCount"],
              "repeatable": str(bool(q["SpecialFlags"] & 1)).lower(),
              "reward_spell": q["RewSpell"], "reward_spell_cast": q["RewSpellCast"],
              "required_classes": q["RequiredClasses"], "required_races": q["RequiredRaces"]}
    for i in range(3,6):
        fields[f"rew_rep_faction_{i}"] = q[f"RewRepFaction{i}"]
        fields[f"rew_rep_value_{i}"] = q[f"RewRepValue{i}"]
    assignments = ", ".join(f"{field} = {value}" for field,value in fields.items())
    yield f"UPDATE game_quest_template SET {assignments} WHERE entry = {k}"
    case = tomllib.loads(path.read_text())
    items = {f["entry"] for f in case["fixtures"] if f["verb"] == "item"}
    for item in sorted((items | {q["SrcItemId"]}) - {0}):
        yield from seed.item_template(item)
    for i in range(1,5):
        target = q[f"ReqCreatureOrGOId{i}"]
        if target:
            count = q[f"ReqCreatureOrGOCount{i}"]
            yield f"INSERT INTO game_quest_objective (id,quest_entry,obj_index,kind,target_entry,required_count) VALUES ({600+i},{k},{i-1},{2 if target<0 else 0},{abs(target)},{count})"
    for f in case["fixtures"]:
        if f["verb"] != "gameobject":
            continue
        entry = f["entry"]
        obj = db.execute("SELECT * FROM gameobject_template WHERE entry=? AND patch<=10 ORDER BY patch DESC LIMIT 1", (entry,)).fetchone()
        yield f"INSERT INTO game_gameobject_template (entry,type_id,display_id,name,data_0,data_1,flags,size) VALUES ({entry},{obj['type']},{obj['displayId']},'Object',{obj['data0']},{max(0,obj['data1'])},{obj['flags']},{obj['size']})"
        if OBJECT_END.get(k) == entry:
            yield f"INSERT INTO game_gameobject_quest (id,go_entry,quest_entry,role) VALUES (9101,{entry},{k},1)"
        if obj["type"] == 3:
            loot = obj["data1"]
            for row in db.execute("SELECT * FROM gameobject_loot_template WHERE entry=? AND 10 BETWEEN patch_min AND patch_max", (loot,)):
                chance = row["ChanceOrQuestChance"]
                yield f"INSERT INTO game_gameobject_loot (loot_id,item_entry,chance_bp,count,min_count,quest_only) VALUES ({loot},{row['item']},{round(abs(chance)*100)},{row['maxcount']},{row['mincountOrRef']},{str(chance<0).lower()})"


def verified(k):
    key = name(k)
    trace = ROOT / "traces" / f"{key}.json"
    if not trace.exists():
        return False
    ref = report.reference(key)
    assert ref[4] == "464179081673cfd240f7ffe7f0daf96bca0b5a70"
    assert ref[5] == (HERE / "reference.sha256").read_text().split()[0]
    packets = json.loads(trace.read_bytes())["packets"]
    case = tomllib.loads((ROOT / "cases" / f"{key}.toml").read_text())
    if any(f["verb"] == "quest" for f in case["fixtures"]):
        packets = [dict(p,checkpoint="accept") if p["checkpoint"] == "opening" else p for p in packets]
    return report.transaction(packets,k)


def batch(keys):
    assert subprocess.check_output(["git","rev-parse","HEAD"],cwd=replay.CORE,text=True).strip() == CORE
    replay.D = ROOT
    replay.session = fixture
    replay.stage(keys)
    assert report.digest(replay.CORE / "module/tests/conformance/tier1.rs") == ADAPTER
    for key in keys:
        sql = replay.CORE / "census-input" / f"{key}.sql"
        (RESULTS / f"{key}.first").open("x").write(report.digest(sql))
    os.environ["ARGUS_TIER1_JOBS"] = "1"
    os.execv(ROOT/"bin/argus-tier1", ["argus-tier1", str(replay.CORE), str(RESULTS), *keys])


def run():
    with capacity.lock("replay"):
        keys = [name(k) for k in IDS if verified(k) and not (RESULTS/f"{name(k)}.first").exists()]
        for start in range(0,len(keys),24):
            group = keys[start:start+24]
            log = ROOT / "logs" / f"replay-{time.time_ns()}.log"
            rc = capacity.invoke([sys.executable, HERE/"solo_replay.py", *group],log)
            print(log.name,rc,len(group),flush=True)
            if rc and not all((RESULTS/f"{key}.log").exists() for key in group):
                raise SystemExit("Check transport before proceeding")


if __name__ == "__main__":
    if sys.argv[1:]:
        batch(sys.argv[1:])
    else:
        run()
