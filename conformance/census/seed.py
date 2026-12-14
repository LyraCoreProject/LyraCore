"""Supply missing Tier 1 rows for single-player delivery quests."""
import sqlite3
import tomllib

from generate import db, OUT


def statements(path):
    scenario = tomllib.loads(path.read_text())
    quest = scenario["steps"][0]["send"]["entry"]
    db.row_factory = sqlite3.Row
    q = db.execute("SELECT * FROM quest_template WHERE entry=? AND patch<=10 ORDER BY patch DESC LIMIT 1", (quest,)).fetchone()
    level = scenario["fixtures"][0]["level"]
    if level > 1:
        key = 65792 + level
        stats = db.execute("SELECT str,agi,sta,inte,spi FROM player_levelstats WHERE race=1 AND class=1 AND level=?", (level,)).fetchone()
        health = db.execute("SELECT basehp FROM player_classlevelstats WHERE class=1 AND level=?", (level,)).fetchone()[0]
        yield f"DELETE FROM game_level_stats WHERE race_class_level = {key}"
        yield f"INSERT INTO game_level_stats (race_class_level,race,class,level,strength,agility,stamina,intellect,spirit) VALUES ({key},1,1,{level},{','.join(map(str, stats))})"
        yield f"DELETE FROM game_class_level_stats WHERE class_level = {256+level}"
        yield f"INSERT INTO game_class_level_stats (class_level,class,level,base_health,base_mana) VALUES ({256+level},1,{level},{health},0)"
    yield f"""INSERT INTO game_quest_template (entry,min_level,quest_level,title,reward_money,reward_xp,zone_or_sort,rew_rep_faction_1,rew_rep_value_1,rew_rep_faction_2,rew_rep_value_2,next_quest_id,reward_money_max_level,quest_type)
        VALUES ({quest},{q['MinLevel']},{max(q['QuestLevel'], 0)},'Quest {quest}',{max(q['RewOrReqMoney'],0)},{q['RewXP']},{q['ZoneOrSort']},{q['RewRepFaction1']},{q['RewRepValue1']},{q['RewRepFaction2']},{q['RewRepValue2']},{q['NextQuestInChain']},{q['RewMoneyMaxLevel']},{q['Type']})""".replace("\n", " ")
    yield f"INSERT INTO game_quest_flags (quest_entry,flags) VALUES ({quest},{q['QuestFlags']})"
    yield f"INSERT INTO game_quest_text (quest_entry,details,objectives,offer_reward_text,request_items_text) VALUES ({quest},'Details','Objectives','Reward','Request')"
    values = [q["IncompleteEmote"], q["CompleteEmote"]]
    for prefix in ("OfferRewardEmote", "OfferRewardEmoteDelay"):
        values.extend(q[f"{prefix}{i}"] for i in range(1, 5))
    yield f"INSERT INTO game_quest_emote (quest_entry,incomplete_emote,complete_emote,offer_reward_emote_1,offer_reward_emote_2,offer_reward_emote_3,offer_reward_emote_4,offer_reward_delay_1,offer_reward_delay_2,offer_reward_delay_3,offer_reward_delay_4) VALUES ({quest},{','.join(map(str, values))})"
    npcs = {f["id"]: f["entry"] for f in scenario["fixtures"] if f["verb"] == "creature"}
    for entry in npcs.values():
        if entry in {66, 197, 295, 1977, 6774, 9499, 11188}:
            continue
        c = db.execute("SELECT * FROM creature_template WHERE entry=? AND patch<=10 ORDER BY patch DESC LIMIT 1", (entry,)).fetchone()
        yield f"DELETE FROM game_creature_template WHERE entry = {entry}"
        yield f"INSERT INTO game_creature_template (entry,name,subname,display_id,level,health,faction_template,npc_flags,unit_flags,creature_type,creature_family,type_flags,rank,scale,base_attack_time_ms,money_min,money_max,max_level,max_level_health,aggro_range,damage_min,damage_max,armor,pickpocket_loot_id,skin_loot_id,trainer_type,trainer_class) VALUES ({entry},'Giver','',{c['display_id1']},{c['level_min']},1,{c['faction']},{c['npc_flags']},0,{c['type']},0,0,0,1.0,1500,0,0,{c['level_min']},1,0,0,0,0,0,0,0,0)"
    for role, npc in enumerate((npcs["npc"], npcs.get("finish", npcs["npc"]))):
        yield f"INSERT INTO game_creature_quest (id,creature_entry,quest_entry,role) VALUES ({9000+role},{npc},{quest},{role})"
    following = q["NextQuestInChain"]
    finish = npcs.get("finish", npcs["npc"])
    if not following or not db.execute(
        "SELECT 1 FROM creature_questrelation WHERE id=? AND quest=? AND 10 BETWEEN patch_min AND patch_max",
        (finish, following),
    ).fetchone():
        return
    if following not in (7, 15, 433, 2158):
        link = db.execute("SELECT * FROM quest_template WHERE entry=? AND patch<=10 ORDER BY patch DESC LIMIT 1", (following,)).fetchone()
        if not link:
            return
        yield f"INSERT INTO game_quest_template (entry,min_level,quest_level,title,reward_money,reward_xp) VALUES ({following},{link['MinLevel']},{max(0, link['QuestLevel'])},'Next quest',{max(0, link['RewOrReqMoney'])},{link['RewXP']})"
        yield f"INSERT INTO game_quest_text (quest_entry,details,objectives,offer_reward_text,request_items_text) VALUES ({following},'Details','Objectives','Reward','Request')"
    if following != 433 or finish != 1977:
        yield f"INSERT INTO game_creature_quest (id,creature_entry,quest_entry,role) VALUES (9002,{finish},{following},0)"


def session(path):
    if not path.stem.startswith("census_chain_"):
        yield from statements(path)
        return
    seen = set()
    for index, entry in enumerate(path.stem.split("_")[2:]):
        for sql in statements(OUT / f"census_quest_{entry}_delivery.toml"):
            if "game_creature_quest " in sql:
                for key in (9000, 9001, 9002):
                    sql = sql.replace(f"VALUES ({key},", f"VALUES ({key + index * 10},")
            if sql not in seen:
                yield sql
                seen.add(sql)
