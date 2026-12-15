"""Supply missing Tier 1 rows for single-player quest transactions."""
import sqlite3
import tomllib

from generate import db, OUT


def presentation(row):
    columns = ["quest_entry", "point_map_id", "point_x", "point_y", "point_opt",
               "end_text", "objective_text_1", "objective_text_2", "objective_text_3", "objective_text_4"]
    values = [row["entry"], row["PointMapId"], row["PointX"], row["PointY"], row["PointOpt"],
              "''", "''", "''", "''", "''"]
    for i in range(1, 5):
        columns.extend((f"emote_{i}", f"emote_delay_{i}"))
        values.extend((row[f"DetailsEmote{i}"], row[f"DetailsEmoteDelay{i}"]))
    return f"INSERT INTO game_quest_presentation ({','.join(columns)}) VALUES ({','.join(map(str, values))})"


def item_template(entry):
    item = db.execute("SELECT * FROM item_template WHERE entry=? AND patch<=10 ORDER BY patch DESC LIMIT 1", (entry,)).fetchone()
    if not item:
        raise ValueError(f"missing quest item {entry}")
    yield f"DELETE FROM game_item_template WHERE entry = {entry}"
    yield f"INSERT INTO game_item_template (entry,class,subclass,name,display_id,quality,inventory_type,item_level,required_level,max_durability,buy_price,sell_price,max_stack,damage_min,damage_max,delay_ms,max_count) VALUES ({entry},{item['class']},{item['subclass']},'Item {entry}',{item['display_id']},{item['quality']},{item['inventory_type']},{item['item_level']},{item['required_level']},0,{item['buy_price']},{item['sell_price']},{max(1,item['stackable'])},0.0,0.0,0,{max(0,item['max_count'])})"


def statements(path, packed=()):
    scenario = tomllib.loads(path.read_text())
    quest = next(step["send"]["entry"] for step in scenario["steps"] if "entry" in step["send"])
    db.row_factory = sqlite3.Row
    q = db.execute("SELECT * FROM quest_template WHERE entry=? AND patch<=10 ORDER BY patch DESC LIMIT 1", (quest,)).fetchone()
    level = scenario["fixtures"][0]["level"]
    for faction in {q["RewRepFaction1"], q["RewRepFaction2"]} - {0}:
        row = db.execute("SELECT * FROM faction WHERE id=? AND build<=5875 ORDER BY build DESC LIMIT 1", (faction,)).fetchone()
        if row and row["reputation_list_id"] >= 0:
            yield f"DELETE FROM game_faction WHERE faction_id = {faction}"
            fields = ["faction_id", "reputation_index"]
            values = [faction, row["reputation_list_id"]]
            for source, target in [("base_rep_value", "base_standing"), ("base_rep_race_mask", "base_race_mask"),
                                   ("base_rep_class_mask", "base_class_mask"), ("reputation_flags", "reputation_flags")]:
                for n in range(1, 5):
                    fields.append(target if target == "base_standing" and n == 1 else f"{target}_{n}")
                    values.append(row[f"{source}{n}"])
            yield f"INSERT INTO game_faction ({','.join(fields)}) VALUES ({','.join(map(str, values))})"
    if "_choice_" in path.stem:
        return
    # Humans start with Diplomacy. The minimal Tier 1 spell rows omit its passive effect.
    yield "DELETE FROM game_spell WHERE spell_id = 20599"
    yield "DELETE FROM game_spell_effect WHERE spell_id = 20599"
    yield "INSERT INTO game_spell (spell_id,name,power_type,cost,cast_time_ms,gcd_ms,cooldown_ms,range_yd,duration_ms,school_mask,dispel_type,mechanic,max_stacks,aura_interrupt,attributes,spell_level,max_level,is_negative) VALUES (20599,'Diplomacy',0,0,0,0,0,0,0,1,0,0,0,0,80,0,0,false)"
    yield "INSERT INTO game_spell_effect (id,spell_id,effect_index,kind,base_points,die_sides,per_level,period_ms,target,radius_yd,chain_targets,trigger_spell,effect_mechanic,p0,p0_kind,p1,script_id) VALUES (82396,20599,0,190,10,1,0.0,0,0,0.0,0,0,0,0,0,156,0)"
    player = scenario["fixtures"][0]
    race = "human orc dwarf nightelf undead tauren gnome troll".split().index(player["race"]) + 1
    job = "warrior paladin hunter rogue priest - shaman mage warlock - druid".split().index(player.get("class","warrior")) + 1
    if (race,job) != (1,1):
        start = db.execute("SELECT map, zone, position_x, position_y, position_z, orientation FROM playercreateinfo WHERE race=? AND class=?", (race,job)).fetchone()
        key = (race << 8) + job
        display = [49,51,53,55,57,59,1563,1478][race-1]
        yield f"DELETE FROM game_start_position WHERE race_class = {key}"
        yield f"INSERT INTO game_start_position (race_class,race,class,map_id,zone_id,x,y,z,orientation,display_id) VALUES ({key},{race},{job},{','.join(map(str, start))},{display})"
    if level > 1 or (race,job) != (1,1):
        class_level = (job << 8) + level
        key = (race << 16) + class_level
        stats = db.execute("SELECT str,agi,sta,inte,spi FROM player_levelstats WHERE race=? AND class=? AND level=?", (race,job,level)).fetchone()
        health,mana = db.execute("SELECT basehp,basemana FROM player_classlevelstats WHERE class=? AND level=?", (job, level)).fetchone()
        yield f"DELETE FROM game_level_stats WHERE race_class_level = {key}"
        yield f"INSERT INTO game_level_stats (race_class_level,race,class,level,strength,agility,stamina,intellect,spirit) VALUES ({key},{race},{job},{level},{','.join(map(str, stats))})"
        yield f"DELETE FROM game_class_level_stats WHERE class_level = {class_level}"
        yield f"INSERT INTO game_class_level_stats (class_level,class,level,base_health,base_mana) VALUES ({class_level},{job},{level},{health},{mana})"
    yield f"""INSERT INTO game_quest_template (entry,min_level,quest_level,title,reward_money,reward_xp,zone_or_sort,rew_rep_faction_1,rew_rep_value_1,rew_rep_faction_2,rew_rep_value_2,next_quest_id,reward_money_max_level,quest_type)
        VALUES ({quest},{q['MinLevel']},{max(q['QuestLevel'], 0)},'Quest {quest}',{max(q['RewOrReqMoney'],0)},{q['RewXP']},{q['ZoneOrSort']},{q['RewRepFaction1']},{q['RewRepValue1']},{q['RewRepFaction2']},{q['RewRepValue2']},{q['NextQuestInChain']},{q['RewMoneyMaxLevel']},{q['Type']})""".replace("\n", " ")
    yield f"INSERT INTO game_quest_flags (quest_entry,flags) VALUES ({quest},{q['QuestFlags']})"
    yield f"INSERT INTO game_quest_text (quest_entry,details,objectives,offer_reward_text,request_items_text) VALUES ({quest},'Details','Objectives','Reward','Request')"
    yield presentation(q)
    values = [q["IncompleteEmote"], q["CompleteEmote"]]
    for prefix in ("OfferRewardEmote", "OfferRewardEmoteDelay"):
        values.extend(q[f"{prefix}{i}"] for i in range(1, 5))
    yield f"INSERT INTO game_quest_emote (quest_entry,incomplete_emote,complete_emote,offer_reward_emote_1,offer_reward_emote_2,offer_reward_emote_3,offer_reward_emote_4,offer_reward_delay_1,offer_reward_delay_2,offer_reward_delay_3,offer_reward_delay_4) VALUES ({quest},{','.join(map(str, values))})"
    if path.stem.endswith("_collection"):
        for prefix, size in [("ReqItem", 4), ("RewItem", 4), ("RewChoiceItem", 6)]:
            for i in range(1, size+1):
                entry = q[f"{prefix}Id{i}"]
                if not entry:
                    continue
                count = q[f"{prefix}Count{i}"]
                yield from item_template(entry)
                if prefix == "ReqItem":
                    yield f"INSERT INTO game_quest_objective (id,quest_entry,obj_index,kind,target_entry,required_count) VALUES ({500+i},{quest},{i-1},1,{entry},{count})"
                elif prefix == "RewItem":
                    yield f"INSERT INTO game_quest_reward_item (id,quest_entry,item_entry,count) VALUES ({500+i},{quest},{entry},{count})"
                else:
                    yield f"INSERT INTO game_quest_reward_choice (id,quest_entry,choice_index,item_entry,count) VALUES ({500+i},{quest},{i-1},{entry},{count})"
    npcs = {f["id"]: f["entry"] for f in scenario["fixtures"] if f["verb"] == "creature"}
    for entry in npcs.values():
        if entry in {66, 197, 295, 1977, 6774, 9499, 11188}:
            continue
        c = db.execute("SELECT * FROM creature_template WHERE entry=? AND patch<=10 ORDER BY patch DESC LIMIT 1", (entry,)).fetchone()
        yield f"DELETE FROM game_creature_template WHERE entry = {entry}"
        yield f"INSERT INTO game_creature_template (entry,name,subname,display_id,level,health,faction_template,npc_flags,unit_flags,creature_type,creature_family,type_flags,rank,scale,base_attack_time_ms,money_min,money_max,max_level,max_level_health,aggro_range,damage_min,damage_max,armor,pickpocket_loot_id,skin_loot_id,trainer_type,trainer_class) VALUES ({entry},'Giver','',{c['display_id1']},{c['level_min']},1,{c['faction']},{c['npc_flags']},0,{c['type']},0,0,0,1.0,1500,0,0,{c['level_min']},1,0,0,0,0,0,0,0,0)"
    if "npc" not in npcs:
        return
    for role, npc in enumerate((npcs["npc"], npcs.get("finish", npcs["npc"]))):
        if path.stem.startswith("census_sample_") and (role == 0 and scenario["steps"][0]["id"] != "accept" or
                role == 1 and any(f["verb"] == "gameobject" and f["id"] == "finish" for f in scenario["fixtures"])):
            continue
        yield f"INSERT INTO game_creature_quest (id,creature_entry,quest_entry,role) VALUES ({9000+role},{npc},{quest},{role})"
    following = q["NextQuestInChain"]
    finish = npcs.get("finish", npcs["npc"])
    if not following or not db.execute(
        "SELECT 1 FROM creature_questrelation WHERE id=? AND quest=? AND 10 BETWEEN patch_min AND patch_max",
        (finish, following),
    ).fetchone():
        return
    if following not in packed:
        link = db.execute("SELECT * FROM quest_template WHERE entry=? AND patch<=10 ORDER BY patch DESC LIMIT 1", (following,)).fetchone()
        if not link:
            return
        yield presentation(link)
    if following not in packed and following not in (7, 15, 433, 2158):
        yield f"INSERT INTO game_quest_template (entry,min_level,quest_level,title,reward_money,reward_xp) VALUES ({following},{link['MinLevel']},{max(0, link['QuestLevel'])},'Next quest',{max(0, link['RewOrReqMoney'])},{link['RewXP']})"
        yield f"INSERT INTO game_quest_text (quest_entry,details,objectives,offer_reward_text,request_items_text) VALUES ({following},'Details','Objectives','Reward','Request')"
        for prefix, size in (("RewChoiceItem", 6), ("RewItem", 4)):
            for i in range(1, size + 1):
                item = link[f"{prefix}Id{i}"]
                if not item:
                    continue
                count = link[f"{prefix}Count{i}"]
                display = db.execute("SELECT display_id FROM item_template WHERE entry=? AND patch<=10 ORDER BY patch DESC LIMIT 1", (item,)).fetchone()
                if display:
                    yield f"DELETE FROM game_item_template WHERE entry = {item}"
                    yield f"INSERT INTO game_item_template (entry,class,subclass,name,display_id,quality,inventory_type,item_level,required_level,max_durability,buy_price,sell_price,max_stack,damage_min,damage_max,delay_ms) VALUES ({item},0,0,'Reward',{display[0]},1,0,1,0,0,0,0,1,0.0,0.0,0)"
                key = following * 10 + i + 100000
                if prefix == "RewChoiceItem":
                    yield f"INSERT INTO game_quest_reward_choice (id,quest_entry,choice_index,item_entry,count) VALUES ({key},{following},{i-1},{item},{count})"
                else:
                    yield f"INSERT INTO game_quest_reward_item (id,quest_entry,item_entry,count) VALUES ({key},{following},{item},{count})"
    if following != 433 or finish != 1977:
        yield f"INSERT INTO game_creature_quest (id,creature_entry,quest_entry,role) VALUES (9002,{finish},{following},0)"


def session(path):
    if not path.stem.startswith("census_chain_"):
        yield from statements(path)
        return
    seen = set()
    entries = tuple(map(int, path.stem.split("_")[2:]))
    for index, entry in enumerate(entries):
        for sql in statements(OUT / f"census_quest_{entry}_delivery.toml", entries):
            if "game_creature_quest " in sql:
                relation = sql.split("VALUES (", 1)[1].split(",", 1)[1]
                if relation in seen:
                    continue
                seen.add(relation)
                for key in (9000, 9001, 9002):
                    sql = sql.replace(f"VALUES ({key},", f"VALUES ({key + index * 10},")
            if sql not in seen:
                yield sql
                seen.add(sql)
