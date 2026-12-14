from collections import Counter, defaultdict
from contextlib import closing
import json
import re
import sqlite3
import tomllib

from common import ROOT, VM, connect, emit, reviewed


def expand(sql, path, source):
    if "action%u_script" in sql:
        for slot in range(1, 4):
            yield sql.replace("action%u_script", f"action{slot}_script")
        return
    if not re.search(r"FROM `?%s", sql):
        yield sql
        return
    if path.name == "LootMgr.cpp":
        tables = re.findall(r'LootStore LootTemplates_\w+\(\s*"(\w+)"', source)
    elif path.name == "ScriptMgr.cpp":
        if "DISTINCT(script_name)" in sql:
            tables = re.findall(r'"(\w+)"', source.split("tableNames[6] =")[1].split("}")[0])
        else:
            tables = re.findall(r'LoadScripts\(\w+, "(\w+)"', source)
    elif "content_default" in sql:
        tables = ["mangos_string", "script_texts", "custom_texts"]
        sql = sql.replace(" %s FROM", " FROM")
    elif "spellcost" in sql:
        tables = ["npc_trainer", "npc_trainer_template"]
    elif "maxcount" in sql:
        tables = ["npc_vendor", "npc_vendor_template"]
    elif "SpellFamilyMask" in sql:
        tables = ["spell_check"]
    elif "SELECT `id`, `quest`" in sql:
        tables = re.findall(r'LoadQuestRelationsHelper\(\w+, "(\w+)"', source)
    else:
        raise ValueError(sql)
    assert tables, sql
    for table in tables:
        yield sql.replace("%s", table)


def statements():
    for path in sorted((VM / "src").rglob("*")):
        if path.suffix not in (".cpp", ".h") or path.name == "SQLStorageImpl.h":
            continue
        source = path.read_text(errors="replace")
        if "WorldDatabase" not in source:
            continue
        source = re.sub(r"//[^\n]*", "", source)
        for match in re.finditer(r'(?:WorldDatabase|db)\.P?Query\(\s*((?:"[^"]*"\s*)+)', source):
            sql = "".join(re.findall('"([^"]*)"', match[1]))
            if match[0].startswith("db.") and "content_default" not in sql:
                continue
            line = source.count("\n", 0, match.start()) + 1
            for query in expand(sql, path, source):
                query = query.replace("%s ORDER BY order_", "ORDER BY order_")
                query = re.sub(r"%[iudfs]", "1", query).replace("&&", " AND ").replace("||", " OR ")
                yield f"{path.relative_to(VM)}:{line}", query
    path = VM / "src/game/Database/SQLStorages.cpp"
    for line, text in enumerate(path.read_text().splitlines(), 1):
        if text.startswith("SQLStorage "):
            table = re.findall('"([^"]*)"', text)[-1]
            progressive = {"creature_addon", "creature_display_info_addon", "map_template", "pet_spell_data"}
            loader = 383 if table in progressive else 242
            location = f"{path.relative_to(VM)}:{line} src/shared/Database/SQLStorageImpl.h:{loader}"
            yield location, f"SELECT * FROM {table}"
    yield "src/shared/Database/Database.cpp:591 src/mangosd/Master.cpp:482", "SELECT * FROM migrations"


def reads(db):
    evidence = defaultdict(dict)

    def record(action, table, column, *_):
        if action == sqlite3.SQLITE_READ and column:
            evidence[table].setdefault(column, location)
        return sqlite3.SQLITE_OK

    db.create_function("UNIX_TIMESTAMP", 1, lambda value: value)
    db.set_authorizer(record)
    for location, query in statements():
        try:
            db.execute("EXPLAIN " + query)
        except sqlite3.Error as error:
            raise ValueError(f"{location} {query}") from error
    db.set_authorizer(None)
    return evidence


def importer_sites(tables):
    sites = {}
    for path in sorted((ROOT / "importer/src").rglob("*.rs")):
        if "test" in path.name or path.stem in {"dbc_diff", "spell_editor", "world_source"}:
            continue
        source = path.read_text().split("#[cfg(test)]\nmod ")[0]
        for match in re.finditer(r'(?:\.rows\(|parse_table\(dump, |::parse\(dump, )"(\w+)"', source):
            table = match[1]
            if table in tables and ".unwrap()" not in source[match.end():match.end() + 15]:
                line = source.count("\n", 0, match.start()) + 1
                sites.setdefault(table, f"{path.relative_to(ROOT)}:{line}")
    indirect = {
        "dbc_source": "area_template faction_template",
        "world_import_battlegrounds": "creature_battleground gameobject_battleground",
        "world_import_trainers": "npc_trainer npc_trainer_template npc_trainer_greeting mangos_string",
        "world_import_quests": "quest_greeting",
        "world_import_pets": "pet_levelstats",
        "world_import_loot": "reference_loot_template",
        "world_import_game_events": "game_event_gameobject",
        "world_import_creatures": (
            "creature_movement creature_movement_special creature_movement_template "
            "creature_display_info_addon"
        ),
        "world_import": (
            "creature_involvedrelation creature_questrelation gameobject_involvedrelation "
            "gameobject_questrelation player_crit_per_agility player_dodge_per_agility"
        ),
        "creature_population": "pool_creature pool_creature_template",
        "vmangos_spell": "spell_template",
    }
    for stem, names in indirect.items():
        path = f"importer/src/{stem}.rs"
        lines = (ROOT / path).read_text().splitlines()
        for table in names.split():
            line = next(i for i, text in enumerate(lines, 1) if f'"{table}"' in text)
            sites[table] = f"{path}:{line}"
    script = "crates/lyracore-shared/src/eventai.rs"
    for line, text in enumerate((ROOT / script).read_text().splitlines(), 1):
        if match := re.search(r'=> "(\w+_scripts)"', text):
            sites[match[1]] = f"importer/src/eventai_vmangos.rs:497 {script}:{line}"
    sites["creature_ai_scripts"] = "importer/src/eventai_vmangos.rs:493"
    if set(tables) != sites.keys():
        raise ValueError(set(tables) ^ sites.keys())
    return sites


def ledger_homes():
    families = {
        "area_discovery": "area_template exploration_basexp",
        "who_search": "locales_area",
        "map_and_trigger_rules": "areatrigger_template areatrigger_teleport map_template",
        "taxi_single_hop": "areatrigger_tavern",
        "auction_house": "auctionhousebot",
        "chat_messages": "command",
        "quest_progress": (
            "areatrigger_involvedrelation creature_involvedrelation creature_questrelation "
            "gameobject_involvedrelation gameobject_questrelation item_required_target quest_template"
        ),
        "quest_offers": "quest_greeting locales_quest",
        "battleground_entry": "areatrigger_bg_entrance battlemaster_entry battleground_template",
        "battleground_state": "battleground_events creature_battleground gameobject_battleground",
        "server_notices": "autobroadcast",
        "cinematics": "cinematic_waypoints",
        "creature_script_behavior": (
            "broadcast_text conditions creature_ai_events creature_ai_scripts creature_spells_scripts "
            "areatrigger_scripts creature_movement_scripts event_scripts generic_scripts gossip_scripts "
            "quest_end_scripts quest_start_scripts gameobject_scripts spell_scripts"
        ),
        "creature_world_behavior": (
            "creature creature_addon creature_classlevelstats creature_display_info_addon "
            "creature_equip_template creature_groups creature_groups_entry_limit creature_linking "
            "creature_linking_template creature_movement creature_movement_special "
            "creature_movement_template creature_spells creature_template pool_creature "
            "pool_creature_template pool_pool pool_template script_waypoint"
        ),
        "charm": "creature_charm_spells",
        "reputation_gain": "creature_onkill_reputation faction faction_template reputation_reward_rate reputation_spillover_template",
        "world_loot": (
            "creature_loot_template disenchant_loot_template fishing_loot_template forbidden_items "
            "gameobject_loot_template item_loot_template mail_loot_template pickpocketing_loot_template "
            "reference_loot_template skinning_loot_template"
        ),
        "game_events": (
            "game_event game_event_creature game_event_creature_data game_event_gameobject "
            "game_event_mail game_event_quest"
        ),
        "death_and_resurrection": "game_graveyard_zone world_safe_locs_facing",
        "zone_weather": "game_weather",
        "gameobject_world": (
            "gameobject gameobject_display_info_addon gameobject_template pool_gameobject "
            "pool_gameobject_template"
        ),
        "gameobject_interaction": "gameobject_requirement",
        "gossip_menu": (
            "gossip_menu gossip_menu_option locales_gossip_menu_option locales_points_of_interest "
            "npc_gossip points_of_interest"
        ),
        "world_queries": (
            "item_template locales_broadcast_text locales_creature locales_gameobject locales_item npc_text"
        ),
        "readable_pages": "page_text locales_page_text",
        "trainer_offers": "mangos_string npc_trainer npc_trainer_greeting npc_trainer_template spell_area",
        "vendor_offers": "npc_vendor npc_vendor_template",
        "pet_progression": "pet_levelstats",
        "pet_commands": "pet_spell_data petcreateinfo_spell",
        "character_leveling": "player_classlevelstats player_levelstats player_xp_for_level",
        "auto_attack": "player_crit_per_agility",
        "character_management": (
            "playercreateinfo playercreateinfo_action playercreateinfo_item playercreateinfo_spell reserved_name"
        ),
        "skill_progression": "skill_fishing_base_level skill_line_ability",
        "spell_learning_links": "spell_chain spell_learn_spell spell_proc_event spell_proc_item_enchant",
        "spell_cast_kinds": "spell_effect_mod spell_mod spell_template",
        "cast_and_interrupt": (
            "spell_cone spell_enchant_charges spell_group spell_group_stack_rules "
            "spell_script_target spell_target_position spell_threat"
        ),
        "taxi_chains": "taxi_nodes taxi_path_transitions",
        "transport_routes": "transports",
        "client_security": "warden_scans",
    }
    ids = {tomllib.loads(p.read_text())["id"] for p in (ROOT / "conformance/features").rglob("*.toml")}
    if unknown := families.keys() - ids:
        raise ValueError(unknown)
    return {table: behavior for behavior, names in families.items() for table in names.split()}


PROFILE = "importer/manifests/vmangos-4641790.json"
GATE = "importer/src/vmangos_profile.rs:52"
BLOCKED = {
    "player_dodge_per_agility": "importer/src/world_import.rs:2726",
    "spell_pet_auras": "importer/src/world_import_pets.rs:286",
}


FIXED_INPUTS = {
    "exploration_basexp": "module/src/xp.rs:260",
    "player_xp_for_level": "module/src/xp.rs:41",
    "game_weather": "module/src/weather.rs:351",
    "skill_fishing_base_level": "module/src/gameobject/fishing.rs:148",
    "spell_script_target": "module/src/spell/cast/targeting.rs:265",
}


def projections():
    spell = (ROOT / "importer/src/vmangos_spell.rs").read_text()
    fields = spell.split('source.columns("spell_template"')[0].rsplit("let columns = [", 1)[1]
    return {
        "spell_template": set(re.findall(r'"(\w+)"', fields)) | {"build"},
        "creature_display_info_addon": {
            "build", "display_id", "gender", "display_id_other_gender", "bounding_radius", "combat_reach"
        },
        "mangos_string": {"entry", "content_default"},
        "npc_trainer_greeting": {"entry", "content_default"},
        "quest_greeting": {"entry", "type", "content_default", "emote_id", "emote_delay"},
    }


def inventory(evidence):
    profile = json.loads((ROOT / PROFILE).read_text())["tables"]
    sites = importer_sites(profile.keys() | BLOCKED.keys())
    homes = ledger_homes()
    projected = projections()
    for table, columns in evidence.items():
        ledger = homes.get(table, "")
        site = sites.get(table, GATE)
        fields = profile.get(table, {}).get("columns", {})
        contract = {name for names in fields.values() for name in names}
        if table == "migrations":
            status, why = "excluded", "Startup schema history belongs to the vMaNGOS deployment."
        elif table in BLOCKED:
            site += f" {BLOCKED[table]} {GATE}"
            status, why = "partial", f"The reader requests {table} but {PROFILE} lacks its required contract."
        elif table in FIXED_INPUTS:
            site += " " + FIXED_INPUTS[table]
            status, why = "missing", "No table contract. The Module supplies fixed values instead."
        elif table not in profile:
            status, why = "missing", f"No table contract in {PROFILE}."
        else:
            status, why = "implemented", "The importer reads every referenced field under a Source Profile contract."
        complete = 0
        for column, location in columns.items():
            state, reason = status, why
            if table in profile:
                if table in projected and column not in projected[table]:
                    state, reason = "missing", "The importer omits this field from its named projection."
                elif column not in contract:
                    state, reason = "partial", "The full row includes this field outside the Source Profile contract."
                else:
                    reason = "The reader selects this Source Profile field."
                    complete += 1
            yield "world_column", f"{table}.{column}", location, site, state, ledger, 1, reason
        if table in profile and complete < len(columns):
            status = "partial"
            why = f"The importer selects {complete} of {len(columns)} referenced fields under contract."
        location = Counter(columns.values()).most_common(1)[0][0]
        yield "world_table", table, location, site, status, ledger, 1, why


if __name__ == "__main__":
    with closing(connect()) as connection:
        emit("database", reviewed(inventory(reads(connection)), "database"))
