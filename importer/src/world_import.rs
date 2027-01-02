#[path = "world_import_battlegrounds.rs"]
mod battlegrounds;
#[path = "world_import_game_events.rs"]
mod game_events;
#[path = "world_import_gameobject_pools.rs"]
mod gameobject_pools;
#[path = "world_import_locales.rs"]
mod locales;
#[path = "world_import_trainers.rs"]
mod trainers;
#[path = "world_import_creatures.rs"]
mod vmangos_creatures;
#[path = "world_import_gossip.rs"]
mod vmangos_gossip;
#[path = "world_import_loot.rs"]
mod vmangos_loot;
#[path = "world_import_pets.rs"]
mod vmangos_pets;
#[path = "world_import_quests.rs"]
mod vmangos_quests;
#[path = "world_import_spell_threat.rs"]
mod vmangos_spell_threat;
#[path = "world_import_spellmeta.rs"]
mod vmangos_spellmeta;

pub(crate) use vmangos_creatures::scripted_spell_lists;

use std::collections::HashMap;

use anyhow::{bail, ensure, Context, Result};
use lyracore_package_delta::ids::OPERATOR_TEMPLATE_ID_FLOOR;
use lyracore_package_delta::{
    packed_class_level_id, packed_creature_spawn_guid, packed_gameobject_spawn_guid,
    packed_race_class_id, packed_race_class_level_id,
};
use lyracore_shared::eventai::ScriptTable;

use crate::dump::{
    ai, at, cls, go, got, it, lvl, nv, parse_table, pc, pca, pci, pcs, qr, qt, TableRows,
};
use crate::load::{Row, TableLoad, Value};
use crate::shard::Shard;
use crate::world_import_scope::{WorldImportProfile, WorldImportScope};
use crate::world_source::WorldSource;
use crate::{conditions, creature_population, dbc, eventai, item_property, package_delta, spell};

#[derive(Clone)]
pub(crate) struct WorldImportArgs {
    pub(crate) dbc: Option<String>,
    pub(crate) family: Option<String>,
    pub(crate) world_profile: Option<WorldImportProfile>,
    pub(crate) scope: WorldImportScope,
    pub(crate) include_creatures: Vec<u64>,
    pub(crate) packages: Option<String>,
    pub(crate) source_sha: String,
    pub(crate) apply: bool,
    pub(crate) shard: Shard,
}

const ALL_PLAYABLE_RACE_MASK: u32 = 0xff;

pub(crate) fn world_guid(entry: u64, db_guid: u64) -> u64 {
    packed_creature_spawn_guid(entry as u32, db_guid as u32)
}

pub(crate) fn go_guid(db_guid: u32) -> u64 {
    packed_gameobject_spawn_guid(db_guid)
}

pub(crate) const GO_DOOR: u8 = 0;
pub(crate) const GO_BUTTON: u8 = 1;
const GO_QUESTGIVER: u8 = lyracore_shared::constants::go_type::QUESTGIVER;
pub(crate) const GO_CHEST: u8 = 3;
const GO_TRAP: u8 = lyracore_shared::constants::go_type::TRAP;
const GO_SPELL_FOCUS: u8 = 8;
const GO_CHAIR: u8 = lyracore_shared::constants::go_type::CHAIR;
const GO_TEXT: u8 = lyracore_shared::constants::go_type::TEXT;
pub(crate) const GO_GOOBER: u8 = 10;
const GO_AREA_DAMAGE: u8 = 12;
const GO_FLAG_STAND: u8 = lyracore_shared::constants::go_type::FLAG_STAND;
const GO_FLAG_DROP: u8 = lyracore_shared::constants::go_type::FLAG_DROP;
const GO_CAMERA: u8 = lyracore_shared::constants::go_type::CAMERA;
const GO_AUCTIONHOUSE: u8 = lyracore_shared::constants::go_type::AUCTION_HOUSE;
const GO_GUARDPOST: u8 = 21;
const GO_SPELLCASTER: u8 = lyracore_shared::constants::go_type::SPELLCASTER;
const GO_MINI_GAME: u8 = 27;
const GO_MEETINGSTONE: u8 = lyracore_shared::constants::go_type::MEETINGSTONE;
const GO_SUMMONING_RITUAL: u8 = lyracore_shared::constants::go_type::SUMMONING_RITUAL;
const GO_FISHINGHOLE: u8 = lyracore_shared::constants::go_type::FISHING_HOLE;
const GO_CAPTURE_POINT: u8 = lyracore_shared::constants::go_type::CAPTURE_POINT;

fn go_template_row(
    entry: u64,
    meta: &GoMeta,
    chest_respawn_secs: u32,
    [min_x, min_y, min_z, max_x, max_y, max_z]: [f32; 6],
) -> Row {
    let GoMeta {
        stored_type,
        disp,
        data0,
        data1,
        size,
        money: (money_min, money_max),
        ..
    } = *meta;
    let (stored_data0, stored_data1, respawn_secs, lock_id) = match stored_type {
        GO_TRAP => (meta.trap_charges, meta.activation, 0, data0),
        // GameObjectInfo::GetLockId reads fishinghole.lockId from word 4.
        // Imported holes have no gather skill line. Keep their radius and loot ID.
        GO_FISHINGHOLE => (data0, data1, chest_respawn_secs, meta.query_data[4] as u32),
        GO_QUESTGIVER | GO_AREA_DAMAGE | GO_FLAG_STAND | GO_FLAG_DROP => (0, 0, 0, data0),
        GO_CHEST => (0, data1, chest_respawn_secs, data0),
        GO_GOOBER => (meta.auto_close, meta.activation, 0, data0),
        GO_DOOR | GO_BUTTON => (meta.auto_close, meta.activation, 0, data1),
        GO_CAMERA => (0, data1, 0, data0),
        GO_TEXT => (data0, 0, 0, 0),
        // OutdoorPvPEP measures participation from the banner using capturePoint.radius.
        GO_CAPTURE_POINT if matches!(entry, 181899 | 182096..=182098) => (data0, 0, 0, 0),
        GO_CHAIR | GO_SPELL_FOCUS | GO_AUCTIONHOUSE | GO_GUARDPOST | GO_MINI_GAME
        | GO_SPELLCASTER => (data0, data1, 0, 0),
        _ => (0, 0, 0, 0),
    };
    Row::new()
        .with("entry", entry)
        .with("type_id", stored_type)
        .with("display_id", disp)
        .with("name", meta.name.as_str())
        .with("data_0", stored_data0)
        .with("data_1", stored_data1)
        .with("gather_skill_line", 0u32)
        .with("respawn_secs", respawn_secs)
        .with("gather_gray", 0u32)
        .with("lock_id", lock_id)
        .with("size", size)
        .with("money_min", money_min)
        .with("money_max", money_max)
        .with("flags", meta.flags)
        .with("bound_min_x", min_x)
        .with("bound_min_y", min_y)
        .with("bound_min_z", min_z)
        .with("bound_max_x", max_x)
        .with("bound_max_y", max_y)
        .with("bound_max_z", max_z)
}

// Item queries distinguish unrestricted (-1) from explicit playable masks.
fn normalize_item_mask(source: i64) -> Result<u32> {
    if source == -1 {
        Ok(u32::MAX)
    } else {
        u32::try_from(source).context("item_template: invalid class or race mask")
    }
}

fn global(table: &'static str, rows: Vec<Row>) -> TableLoad {
    TableLoad::new(lyracore_package_delta::GLOBALS_FAMILY, table, rows)
}

fn build_crit_per_agility(dump: &(impl crate::dump::TableRows + ?Sized)) -> Result<TableLoad> {
    build_agility_rates(dump, "player_crit_per_agility", "game_crit_per_agility")
}

fn build_dodge_per_agility(dump: &(impl crate::dump::TableRows + ?Sized)) -> Result<TableLoad> {
    build_agility_rates(dump, "player_dodge_per_agility", "game_dodge_per_agility")
}

fn build_agility_rates(
    dump: &(impl crate::dump::TableRows + ?Sized),
    source: &str,
    table: &'static str,
) -> Result<TableLoad> {
    let mut classes = std::collections::BTreeMap::<u8, std::collections::BTreeMap<u32, f32>>::new();
    for row in parse_table(dump, source)?.iter() {
        let class = row.number::<u8>("class")?;
        let level = row.number::<u32>("level")?;
        let rate = row.number::<f32>("rate")?;
        anyhow::ensure!(
            level > 0 && level <= 60 && rate.is_finite() && rate > 0.0,
            "invalid {source} row for class {class}, level {level}"
        );
        anyhow::ensure!(
            classes
                .entry(class)
                .or_default()
                .insert(level, rate)
                .is_none(),
            "duplicate {source} row for class {class}, level {level}"
        );
    }
    let mut rows = Vec::new();
    for (class, mut rates) in classes {
        anyhow::ensure!(
            rates.contains_key(&1) && rates.contains_key(&60),
            "{source} class {class}: levels 1 and 60 are required"
        );
        for level in 1..=60 {
            if !rates.contains_key(&level) {
                let previous = rates[&(level - 1)];
                let (&next_level, &next_rate) = rates.range(level..).next().unwrap();
                let rate = previous + (next_rate - previous) / (next_level - level + 1) as f32;
                rates.insert(level, rate);
            }
            let rate = rates[&level];
            let key = packed_class_level_id(class, level as u8);
            rows.push(
                Row::new()
                    .with("class_level", key)
                    .with("class", class)
                    .with("level", level)
                    .with("rate", rate),
            );
        }
    }
    Ok(global(table, rows))
}

fn build_stats(dump: &(impl crate::dump::TableRows + ?Sized)) -> Result<[TableLoad; 2]> {
    let cls_rows: Vec<Row> = parse_table(dump, "player_classlevelstats")?
        .iter()
        .map(|r| -> Result<_> {
            let class = r.number::<u32>(cls::CLASS)?;
            let level = r.number::<u32>(cls::LEVEL)?;
            Ok(Row::new()
                .with(
                    "class_level",
                    packed_class_level_id(class as u8, level as u8),
                )
                .with("class", class)
                .with("level", level)
                .with("base_health", Value::numeric(r.numeric_text(cls::BASEHP)?)?)
                .with("base_mana", Value::numeric(r.numeric_text(cls::BASEMANA)?)?))
        })
        .collect::<Result<_>>()?;
    let lvl_rows: Vec<Row> = parse_table(dump, "player_levelstats")?
        .iter()
        .map(|r| -> Result<_> {
            let race = r.number::<u32>(lvl::RACE)?;
            let class = r.number::<u32>(lvl::CLASS)?;
            let level = r.number::<u32>(lvl::LEVEL)?;
            let stat = |column| Value::numeric(r.numeric_text(column)?);
            Ok(Row::new()
                .with(
                    "race_class_level",
                    packed_race_class_level_id(race as u8, class as u8, level as u8),
                )
                .with("race", race)
                .with("class", class)
                .with("level", level)
                .with("strength", stat(lvl::STR)?)
                .with("agility", stat(lvl::AGI)?)
                .with("stamina", stat(lvl::STA)?)
                .with("intellect", stat(lvl::INTE)?)
                .with("spirit", stat(lvl::SPI)?))
        })
        .collect::<Result<_>>()?;
    eprintln!(
        "stats: {} class/level rows, {} race/class/level rows",
        cls_rows.len(),
        lvl_rows.len()
    );
    Ok([
        global("game_class_level_stats", cls_rows),
        global("game_level_stats", lvl_rows),
    ])
}

fn build_start_position(dump: &(impl crate::dump::TableRows + ?Sized)) -> Result<TableLoad> {
    let rows: Vec<Row> = parse_table(dump, "playercreateinfo")?
        .iter()
        .map(|r| -> Result<_> {
            let race = r.number::<u32>(pc::RACE)?;
            let class = r.number::<u32>(pc::CLASS)?;
            let number = |column| Value::numeric(r.numeric_text(column)?);
            Ok(Row::new()
                .with("race_class", packed_race_class_id(race as u8, class as u8))
                .with("race", race)
                .with("class", class)
                .with("map_id", number(pc::MAP)?)
                .with("zone_id", number(pc::ZONE)?)
                .with("x", number(pc::X)?)
                .with("y", number(pc::Y)?)
                .with("z", number(pc::Z)?)
                .with("orientation", number(pc::O)?)
                .with("display_id", 0))
        })
        .collect::<Result<_>>()?;
    eprintln!("start positions: {} (race,class) rows", rows.len());
    Ok(global("game_start_position", rows))
}

fn build_graveyard_zone(dump: &(impl crate::dump::TableRows + ?Sized)) -> Result<TableLoad> {
    let rows = parse_table(dump, "game_graveyard_zone")?
        .iter()
        .enumerate()
        .map(|(i, row)| -> Result<Row> {
            Ok(Row::new()
                .with("row_id", i as u64 + 1)
                .with("safe_loc_id", row.number::<u32>("id")?)
                .with("zone_id", row.number::<u32>("ghost_zone")?)
                .with("faction", row.number::<u32>("faction")?))
        })
        .collect::<Result<Vec<_>>>()?;
    eprintln!("graveyard zones: {} rows", rows.len());
    Ok(global("game_graveyard_zone", rows))
}

fn build_areatrigger_locales(dump: &(impl TableRows + ?Sized)) -> Result<TableLoad> {
    let mut rows = Vec::new();
    for row in dump.rows("locales_areatrigger")?.iter() {
        let trigger = row.number::<u32>("entry")?;
        for locale in 1..=8u8 {
            let Some(text) = row
                .optional_text(&format!("message_loc{locale}"))?
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            rows.push(
                Row::new()
                    .with("key", (u64::from(trigger) << 8) | u64::from(locale))
                    .with("message", text),
            );
        }
    }
    Ok(global("game_areatrigger_locale", rows))
}

fn build_areatrigger_teleport(dump: &(impl crate::dump::TableRows + ?Sized)) -> Result<TableLoad> {
    let rows: Vec<Row> = parse_table(dump, "areatrigger_teleport")?
        .iter()
        .map(|r| -> Result<_> {
            Ok(Row::new()
                .with("trigger_id", r.number::<u32>(at::ID)?)
                .with("target_map", r.number::<u32>(at::TARGET_MAP)?)
                .with("x", r.number::<f32>(at::TARGET_X)?)
                .with("y", r.number::<f32>(at::TARGET_Y)?)
                .with("z", r.number::<f32>(at::TARGET_Z)?)
                .with("o", r.number::<f32>(at::TARGET_O)?)
                .with("name", r.text(at::NAME)?)
                .with("condition_id", r.number::<u32>(at::REQUIRED_CONDITION)?)
                .with("required_level", r.number::<u32>(at::REQUIRED_LEVEL)?)
                .with("message", r.text(at::MESSAGE)?))
        })
        .collect::<Result<_>>()?;
    eprintln!("areatrigger_teleport: {} portal rows", rows.len());
    Ok(global("game_areatrigger_teleport", rows))
}

fn build_cinematic_waypoints(dump: &(impl TableRows + ?Sized)) -> Result<TableLoad> {
    let mut rows = std::collections::BTreeMap::new();
    for row in dump.rows("cinematic_waypoints")?.iter() {
        let sequence = row.number::<u32>("cinematic")?;
        let timer = row.number::<u32>("timer")?;
        let key = (u64::from(sequence) << 32) | u64::from(timer);
        rows.entry(key).or_insert(
            Row::new()
                .with("key", key)
                .with("sequence", sequence)
                .with("timer", timer)
                .with("x", Value::numeric(row.numeric_text("position_x")?)?)
                .with("y", Value::numeric(row.numeric_text("position_y")?)?)
                .with("z", Value::numeric(row.numeric_text("position_z")?)?),
        );
    }
    Ok(global(
        "game_cinematic_waypoint",
        rows.into_values().collect(),
    ))
}

fn build_tavern_area_trigger(dump: &(impl crate::dump::TableRows + ?Sized)) -> Result<TableLoad> {
    let ids = parse_table(dump, "areatrigger_tavern")?
        .iter()
        .map(|row| row.number::<u32>("id"))
        .collect::<Result<std::collections::BTreeSet<_>>>()?;
    let rows: Vec<Row> = ids
        .iter()
        .map(|&id| Row::new().with("trigger_id", id))
        .collect();
    eprintln!("tavern area triggers: {} rows", rows.len());
    Ok(global("game_tavern_area_trigger", rows))
}

/// vmangos `LoadReputationOnKill`, with each team award resolved to its Faction.dbc parent.
fn build_onkill_reputation(dump: &(impl crate::dump::TableRows + ?Sized)) -> Result<TableLoad> {
    let parents = parse_table(dump, "faction")?
        .iter()
        .map(|row| Ok((row.number::<u32>("id")?, row.number::<u32>("team")?)))
        .collect::<Result<std::collections::BTreeMap<_, _>>>()?;
    let mut rows = std::collections::BTreeMap::new();
    for source in parse_table(dump, "creature_onkill_reputation")?.iter() {
        let creature_entry = source.number::<u32>("creature_id")?;
        let faction_1 = source.number::<u32>("RewOnKillRepFaction1")?;
        let faction_2 = source.number::<u32>("RewOnKillRepFaction2")?;
        // vmangos skips a row that names a faction Faction.dbc lacks.
        if [faction_1, faction_2]
            .iter()
            .any(|&faction| faction != 0 && !parents.contains_key(&faction))
        {
            continue;
        }
        let team_faction = |faction: u32, awarded: u8| match parents.get(&faction) {
            Some(&parent) if awarded != 0 => parent,
            _ => 0,
        };
        let row = Row::new()
            .with("creature_entry", creature_entry)
            .with("team_dependent", source.number::<u8>("TeamDependent")? != 0)
            .with("faction_1", faction_1)
            .with("value_1", source.number::<i32>("RewOnKillRepValue1")?)
            .with("max_rank_1", source.number::<u8>("MaxStanding1")?)
            .with(
                "team_faction_1",
                team_faction(faction_1, source.number("IsTeamAward1")?),
            )
            .with("faction_2", faction_2)
            .with("value_2", source.number::<i32>("RewOnKillRepValue2")?)
            .with("max_rank_2", source.number::<u8>("MaxStanding2")?)
            .with(
                "team_faction_2",
                team_faction(faction_2, source.number("IsTeamAward2")?),
            );
        rows.insert(creature_entry, row);
    }
    eprintln!("on-kill reputation: {} creatures", rows.len());
    Ok(global(
        "game_creature_onkill_reputation",
        rows.into_values().collect(),
    ))
}

fn reputation_factions(
    dump: &(impl TableRows + ?Sized),
) -> Result<std::collections::BTreeSet<u32>> {
    parse_table(dump, "faction")?
        .iter()
        .map(|row| row.number::<u32>("id"))
        .collect()
}

/// vmangos `LoadReputationRewardRate` rejects the whole row if any rate is negative.
fn build_reputation_reward_rate(dump: &(impl TableRows + ?Sized)) -> Result<TableLoad> {
    let factions = reputation_factions(dump)?;
    let mut rows = std::collections::BTreeMap::new();
    for source in parse_table(dump, "reputation_reward_rate")?.iter() {
        let faction = source.number::<u32>("faction")?;
        let quest = source.number::<f32>("quest_rate")?;
        let creature = source.number::<f32>("creature_rate")?;
        let spell = source.number::<f32>("spell_rate")?;
        if !factions.contains(&faction)
            || [quest, creature, spell]
                .into_iter()
                .any(|rate| !rate.is_finite() || rate < 0.0)
        {
            continue;
        }
        let row = Row::new()
            .with("faction", faction)
            .with("quest_rate", quest)
            .with("creature_rate", creature)
            .with("spell_rate", spell);
        rows.insert(faction, row);
    }
    Ok(global(
        "game_reputation_reward_rate",
        rows.into_values().collect(),
    ))
}

/// vmangos `LoadReputationSpilloverTemplate` drops the whole template for an unknown faction.
fn build_reputation_spillover(dump: &(impl TableRows + ?Sized)) -> Result<TableLoad> {
    let factions = reputation_factions(dump)?;
    let mut rows = Vec::new();
    for source in parse_table(dump, "reputation_spillover_template")?.iter() {
        let faction = source.number::<u32>("faction")?;
        let mut row = Row::new().with("faction", faction);
        let mut known = factions.contains(&faction);
        for (slot, faction_column, rate_column, rank_column) in [
            (1, "faction_1", "rate_1", "max_rank_1"),
            (2, "faction_2", "rate_2", "max_rank_2"),
            (3, "faction_3", "rate_3", "max_rank_3"),
            (4, "faction_4", "rate_4", "max_rank_4"),
        ] {
            let related = source.number::<u32>(&format!("faction{slot}"))?;
            known &= related == 0 || factions.contains(&related);
            row = row
                .with(faction_column, related)
                .with(rate_column, source.number::<f32>(rate_column)?)
                .with(rank_column, source.number::<u8>(&format!("rank_{slot}"))?);
        }
        if known {
            rows.push((faction, row));
        }
    }
    rows.sort_by_key(|&(faction, _)| faction);
    eprintln!("reputation spillover: {} factions", rows.len());
    Ok(global(
        "game_reputation_spillover",
        rows.into_iter().map(|(_, row)| row).collect(),
    ))
}

fn distinct_race_class_combos(rows: &[(u32, u32)]) -> usize {
    let mut combos: Vec<(u32, u32)> = rows.to_vec();
    combos.sort_unstable();
    combos.dedup();
    combos.len()
}

fn build_createinfo_spell(dump: &(impl crate::dump::TableRows + ?Sized)) -> Result<TableLoad> {
    let mut race_class_pairs: Vec<(u32, u32)> = Vec::new();
    let rows: Vec<Row> = parse_table(dump, "playercreateinfo_spell")?
        .iter()
        .enumerate()
        .map(|(i, r)| -> Result<_> {
            let race = r.number::<u32>(pcs::RACE)?;
            let class = r.number::<u32>(pcs::CLASS)?;
            let spell = r.number::<u32>("spell")?;
            race_class_pairs.push((race, class));
            Ok(Row::new()
                .with("id", i as u64 + 1)
                .with("race", race)
                .with("class", class)
                .with("spell_id", spell))
        })
        .collect::<Result<_>>()?;
    eprintln!(
        "createinfo spells: {} rows across {} (race,class) combos",
        rows.len(),
        distinct_race_class_combos(&race_class_pairs)
    );
    Ok(global("game_createinfo_spell", rows))
}

fn build_createinfo_action(dump: &(impl crate::dump::TableRows + ?Sized)) -> Result<TableLoad> {
    let mut race_class_pairs: Vec<(u32, u32)> = Vec::new();
    let rows: Vec<Row> = parse_table(dump, "playercreateinfo_action")?
        .iter()
        .enumerate()
        .map(|(i, r)| -> Result<_> {
            let race = r.number::<u32>(pca::RACE)?;
            let class = r.number::<u32>(pca::CLASS)?;
            let button = r.number::<u32>(pca::BUTTON)?;
            let action = r.number::<u32>(pca::ACTION)?;
            let action_type = r.number::<u32>(pca::TYPE)?;
            race_class_pairs.push((race, class));
            Ok(Row::new()
                .with("row_id", i as u64 + 1)
                .with("race", race)
                .with("class", class)
                .with("button", button)
                .with("action", action)
                .with("action_type", action_type))
        })
        .collect::<Result<_>>()?;
    eprintln!(
        "createinfo actions: {} rows across {} (race,class) combos",
        rows.len(),
        distinct_race_class_combos(&race_class_pairs)
    );
    Ok(global("game_createinfo_action", rows))
}

fn build_createinfo_item(dump: &(impl crate::dump::TableRows + ?Sized)) -> Result<TableLoad> {
    // ObjectMgr::LoadPlayerInfo appends SQL rows in query order. Keep this
    // order separate from CharStartOutfit, including single-item overlaps.
    let mut race_class_pairs = Vec::new();
    let mut id = lyracore_package_delta::ids::CREATEINFO_START_ITEM_ID_FLOOR;
    let mut rows: Vec<Row> = Vec::new();
    for r in parse_table(dump, "playercreateinfo_item")?.iter() {
        let race = r.number::<u32>(pci::RACE)?;
        let class = r.number::<u32>(pci::CLASS)?;
        let item = r.number::<i32>(pci::ITEM)?;
        let amount = r.number::<u32>(pci::AMOUNT)?;
        if item <= 0 || amount == 0 {
            continue;
        }
        let race_class = packed_race_class_id(race as u8, class as u8);
        race_class_pairs.push((race, class));
        rows.push(dbc::start_item(id, race_class, item, amount));
        id += 1;
    }
    eprintln!(
        "createinfo items: {} rows across {} (race,class) combos",
        rows.len(),
        distinct_race_class_combos(&race_class_pairs)
    );
    Ok(global("game_start_item", rows))
}

fn spell_chain(
    spell_id: u32,
    prev_spell: u32,
    first_spell: u32,
    rank: impl Into<Value>,
    req_spell: u32,
) -> Row {
    Row::new()
        .with("spell_id", spell_id)
        .with("prev_spell", prev_spell)
        .with("first_spell", first_spell)
        .with("rank", rank)
        .with("req_spell", req_spell)
}

fn derived_spell_rank_rows(
    links: &[(u32, u32)],
    explicit: &std::collections::BTreeSet<u32>,
) -> Result<Vec<Row>> {
    use std::collections::{BTreeMap, BTreeSet};
    let links: BTreeSet<_> = links
        .iter()
        .copied()
        .filter(|(spell, next)| *spell != 0 && *next != 0)
        .collect();
    let mut neighbors: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for &(spell, next) in &links {
        neighbors.entry(spell).or_default().push(next);
        neighbors.entry(next).or_default().push(spell);
    }
    let mut ignored = explicit.clone();
    let mut pending: Vec<_> = explicit.iter().copied().collect();
    while let Some(spell) = pending.pop() {
        for &next in neighbors.get(&spell).into_iter().flatten() {
            if ignored.insert(next) {
                pending.push(next);
            }
        }
    }
    let mut successors = BTreeMap::new();
    let mut predecessors = BTreeMap::new();
    for &(spell, next) in &links {
        if ignored.contains(&spell) {
            continue;
        }
        if successors
            .insert(spell, next)
            .is_some_and(|seen| seen != next)
            || predecessors
                .insert(next, spell)
                .is_some_and(|seen| seen != spell)
        {
            anyhow::bail!("ambiguous client spell rank link {spell} -> {next}");
        }
    }
    let mut visited = BTreeSet::new();
    let mut rows = Vec::new();
    for &first in successors
        .keys()
        .filter(|spell| !predecessors.contains_key(spell))
    {
        let mut family = vec![first];
        let mut spell = first;
        while let Some(&next) = successors.get(&spell) {
            if !visited.insert(spell) || family.len() >= usize::from(u8::MAX) {
                anyhow::bail!("cyclic or oversized client spell family {first}");
            }
            family.push(next);
            spell = next;
        }
        visited.insert(spell);
        let mut previous = 0;
        for (index, spell) in family.into_iter().enumerate() {
            rows.push(spell_chain(spell, previous, first, index + 1, 0));
            previous = spell;
        }
    }
    if successors.keys().any(|spell| !visited.contains(spell)) {
        anyhow::bail!("client spell rank links contain a cycle");
    }
    eprintln!("spell chain: {} additional derived ranks", rows.len());
    Ok(rows)
}

type NpcTextSlot = Option<(String, String, f32, [u32; 8])>;

fn slots_first_nonempty(slots: &[NpcTextSlot; 8]) -> String {
    for (male, female, _, _) in slots.iter().flatten() {
        if !male.is_empty() {
            return male.clone();
        }
        if !female.is_empty() {
            return female.clone();
        }
    }
    String::new()
}

struct GossipEtl {
    menu_rows: Vec<Row>,
    npc_text_rows: Vec<Row>,
    npc_text_slot_rows: Vec<Row>,
    option_rows: Vec<Row>,
    profile_rows: Vec<Row>,
    profile_option_rows: Vec<Row>,
    greeting_rows: Vec<Row>,
    profile_greeting_rows: Vec<Row>,
    condition_rows: Vec<Row>,
    point_of_interest_rows: Vec<Row>,
}

struct QuestEtl {
    entries: std::collections::HashSet<u64>,
    templates: Vec<Row>,
    flags: Vec<Row>,
    emotes: Vec<Row>,
    greetings: Vec<Row>,
    texts: Vec<Row>,
    objectives: Vec<Row>,
    source_requirements: Vec<Row>,
    presentation: Vec<Row>,
    cast_objectives: Vec<Row>,
    reward_items: Vec<Row>,
    reward_choices: Vec<Row>,
    relations: Vec<Row>,
    go_relations: Vec<Row>,
    reward_mail: Vec<Row>,
    reward_mail_template_ids: std::collections::HashSet<u64>,
    availability: Vec<Row>,
    prerequisites: Vec<Row>,
    acceptance: Vec<Row>,
    no_spillover: Vec<Row>,
}

fn parse_creature_drops(
    dump: &(impl crate::dump::TableRows + ?Sized),
) -> Result<std::collections::HashMap<u64, Vec<vmangos_loot::LootDrop>>> {
    vmangos_loot::parse(dump, "creature_loot_template")
}

fn quest_relations(
    dump: &(impl TableRows + ?Sized),
    table: &str,
    entries: &std::collections::HashSet<u64>,
) -> Result<Vec<(u64, u64)>> {
    parse_table(dump, table)?
        .iter()
        .map(|row| -> Result<_> {
            let entry = row.number::<u64>(qr::CREATURE)?;
            let quest = row.number::<u64>(qr::QUEST)?;
            Ok((entries.contains(&entry) && quest > 0).then_some((entry, quest)))
        })
        .filter_map(Result::transpose)
        .collect::<Result<_>>()
}

#[allow(clippy::too_many_lines)]
fn build_quests(
    dump: &(impl crate::dump::TableRows + ?Sized),
    catalogue_creatures: &std::collections::HashSet<u64>,
    catalogue_gameobjects: &std::collections::HashSet<u64>,
    goobers: &std::collections::HashSet<u64>,
    item_templates: &std::collections::HashSet<u64>,
    all_quests: bool,
    local_givers: Option<(
        &std::collections::HashSet<u64>,
        &std::collections::HashSet<u64>,
    )>,
) -> Result<QuestEtl> {
    use std::collections::HashSet;

    let starts = quest_relations(dump, "creature_questrelation", catalogue_creatures)?;
    let ends = quest_relations(dump, "creature_involvedrelation", catalogue_creatures)?;
    let go_starts = quest_relations(dump, "gameobject_questrelation", catalogue_gameobjects)?;
    let go_ends = quest_relations(dump, "gameobject_involvedrelation", catalogue_gameobjects)?;
    let candidate_quests: HashSet<u64> = starts
        .iter()
        .chain(ends.iter())
        .chain(go_starts.iter())
        .chain(go_ends.iter())
        .map(|&(_, q)| q)
        .collect();

    let mut quest_rows: Vec<Row> = Vec::new();
    let mut quest_flag_rows = Vec::new();
    let mut quest_emote_rows = Vec::new();
    let mut quest_text_rows: Vec<Row> = Vec::new();
    let mut objective_rows: Vec<Row> = Vec::new();
    let mut source_requirements = Vec::new();
    let mut presentation = Vec::new();
    let mut reputation_objectives = Vec::new();
    let mut cast_objective_rows: Vec<Row> = Vec::new();
    let mut reward_item_rows: Vec<Row> = Vec::new();
    let mut reward_choice_rows: Vec<Row> = Vec::new();

    let mut reward_mail_rows: Vec<Row> = Vec::new();
    let mut reward_mail_template_ids: HashSet<u64> = HashSet::new();

    let mut obj_id: u64 = 1;
    let mut cast_obj_id: u64 = 1;
    let mut rew_id: u64 = 1;
    let mut rew_choice_id: u64 = 1;
    let mut quest_obj_count: std::collections::HashMap<u64, u8> = std::collections::HashMap::new();
    let mut availability_rows = Vec::new();
    let mut acceptance = Vec::new();
    let mut no_spillover_rows = Vec::new();
    let quest_template_rows = parse_table(dump, "quest_template")?;
    let links = vmangos_quests::QuestLinks::read(&quest_template_rows)?;
    let item_starts = dump
        .columns("item_template", &[it::START_QUEST])?
        .iter()
        .map(|item| item.number::<u64>(it::START_QUEST))
        .collect::<Result<HashSet<_>>>()?;
    let valid_quests = if all_quests {
        quest_template_rows
            .iter()
            .map(|row| row.number("entry"))
            .collect::<Result<HashSet<u64>>>()?
    } else {
        links.selected(&candidate_quests, &item_starts)
    };
    for row in quest_template_rows.iter() {
        let entry: u64 = row.number(qt::ENTRY)?;
        if !valid_quests.contains(&entry) {
            continue;
        }
        let text = |column| {
            row.optional_text(column)
                .map(|text| text.unwrap_or_default().to_owned())
        };
        let mail_template: u32 = row.number(qt::REW_MAIL_TEMPLATE_ID)?;
        if mail_template != 0 {
            let mail_delay: u32 = row.number(qt::REW_MAIL_DELAY_SECS)?;
            let mail_money = row.number::<u32>("RewMailMoney")?;
            reward_mail_rows.push(
                Row::new()
                    .with("quest_entry", entry)
                    .with("mail_template_id", mail_template)
                    .with("delay_secs", mail_delay)
                    .with("sender_creature_entry", 0)
                    .with("money", mail_money),
            );
            reward_mail_template_ids.insert(mail_template as u64);
        }
        let reward_xp = row.number::<u32>("RewXP")?;
        let min_level: u32 = row.number(qt::MIN_LEVEL)?;
        let quest_level: i64 = row.number(qt::QUEST_LEVEL)?;
        let money: i64 = row.number(qt::REW_OR_REQ_MONEY)?;
        let reward_money_max_level: i64 = row.number(qt::REW_MONEY_MAX_LEVEL)?;
        let flags: u32 = row.number(qt::QUEST_FLAGS)?;
        quest_flag_rows.push(Row::new().with("quest_entry", entry).with("flags", flags));
        let incomplete_emote: u32 = row.number(qt::INCOMPLETE_EMOTE)?;
        let complete_emote: u32 = row.number(qt::COMPLETE_EMOTE)?;
        let mut offer_reward = [(0u32, 0u32); 4];
        for (slot, pair) in offer_reward.iter_mut().enumerate() {
            *pair = (
                row.number(&format!("OfferRewardEmote{}", slot + 1))?,
                row.number(&format!("OfferRewardEmoteDelay{}", slot + 1))?,
            );
        }
        if incomplete_emote != 0 || complete_emote != 0 || offer_reward[0].0 != 0 {
            let [(e1, d1), (e2, d2), (e3, d3), (e4, d4)] = offer_reward;
            quest_emote_rows.push(
                Row::new()
                    .with("quest_entry", entry)
                    .with("incomplete_emote", incomplete_emote)
                    .with("complete_emote", complete_emote)
                    .with("offer_reward_emote_1", e1)
                    .with("offer_reward_emote_2", e2)
                    .with("offer_reward_emote_3", e3)
                    .with("offer_reward_emote_4", e4)
                    .with("offer_reward_delay_1", d1)
                    .with("offer_reward_delay_2", d2)
                    .with("offer_reward_delay_3", d3)
                    .with("offer_reward_delay_4", d4),
            );
        }
        let special_flags: u32 = row.number(qt::SPECIAL_FLAGS)?;
        let repeatable = (special_flags & 1) != 0;
        let req_races: u32 = row.number(qt::REQUIRED_RACES)?;
        let req_classes: u32 = row.number(qt::REQUIRED_CLASSES)?;
        let zone_or_sort: i64 = row.number(qt::ZONE_OR_SORT)?;
        let mut reputation = [(0u32, 0i64); 5];
        for (slot, pair) in reputation.iter_mut().enumerate() {
            *pair = (
                row.number(&format!("RewRepFaction{}", slot + 1))?,
                row.number(&format!("RewRepValue{}", slot + 1))?,
            );
        }
        let [(rf1, rv1), (rf2, rv2), (rf3, rv3), (rf4, rv4), (rf5, rv5)] = reputation;
        let src_item: u64 = row.number(qt::SRC_ITEM_ID)?;
        let src_item_count: u32 = row.number(qt::SRC_ITEM_COUNT)?;
        let next_quest_raw: i64 = row.number(qt::NEXT_QUEST_IN_CHAIN)?;
        let limit_time_raw: i64 = row.number(qt::LIMIT_TIME)?;
        let quest_type: u32 = row.number(qt::TYPE)?;
        let required_skill: u32 = row.number(qt::REQUIRED_SKILL)?;
        let required_skill_value: u32 = row.number(qt::REQUIRED_SKILL_VALUE)?;
        let min_rep_faction: u32 = row.number(qt::REQUIRED_MIN_REP_FACTION)?;
        let min_rep_value: i32 = row.number(qt::REQUIRED_MIN_REP_VALUE)?;
        let max_rep_faction: u32 = row.number(qt::REQUIRED_MAX_REP_FACTION)?;
        let max_rep_value: i32 = row.number(qt::REQUIRED_MAX_REP_VALUE)?;
        let reward_spell: u32 = row.number(qt::REW_SPELL)?;
        let reward_spell_cast: u32 = row.number(qt::REW_SPELL_CAST)?;
        let exclusive_group: i32 = row.number(qt::EXCLUSIVE_GROUP)?;
        let max_level: u32 = row.number(qt::MAX_LEVEL)?;
        if let Some(rule) = links.acceptance_row(entry, row.number(qt::SRC_SPELL)?) {
            acceptance.push(rule);
        }
        let no_spillover_mask: u8 = row.number(qt::REW_REP_SPILLOVER_MASK)?;
        if no_spillover_mask != 0 {
            no_spillover_rows.push(
                Row::new()
                    .with("quest_entry", entry)
                    .with("reward_mask", no_spillover_mask),
            );
        }
        if exclusive_group != 0 || max_level != 0 {
            availability_rows.push(
                Row::new()
                    .with("quest_entry", entry)
                    .with("exclusive_group", exclusive_group)
                    .with("max_level", max_level),
            );
        }
        quest_rows.push(
            Row::new()
                .with("entry", entry)
                .with("min_level", min_level)
                .with("quest_level", quest_level.max(0))
                .with("title", text(qt::TITLE)?)
                .with("reward_money", money.max(0))
                .with("reward_xp", reward_xp)
                .with("prev_quest_id", links.rewarded_prerequisite(entry))
                .with("required_races", req_races)
                .with("required_classes", req_classes)
                .with("zone_or_sort", zone_or_sort)
                .with("rew_rep_faction_1", rf1)
                .with("rew_rep_value_1", rv1)
                .with("rew_rep_faction_2", rf2)
                .with("rew_rep_value_2", rv2)
                .with("src_item", src_item)
                .with("src_item_count", src_item_count)
                .with("repeatable", repeatable)
                .with("next_quest_id", next_quest_raw.max(0))
                .with("limit_time", limit_time_raw.max(0))
                .with("reward_money_max_level", reward_money_max_level.max(0))
                .with("quest_type", quest_type)
                .with("required_skill", required_skill)
                .with("required_skill_value", required_skill_value)
                .with("required_min_rep_faction", min_rep_faction)
                .with("required_min_rep_value", min_rep_value)
                .with("required_max_rep_faction", max_rep_faction)
                .with("required_max_rep_value", max_rep_value)
                .with("required_money", (-money).max(0))
                .with("rew_rep_faction_3", rf3)
                .with("rew_rep_value_3", rv3)
                .with("rew_rep_faction_4", rf4)
                .with("rew_rep_value_4", rv4)
                .with("rew_rep_faction_5", rf5)
                .with("rew_rep_value_5", rv5)
                .with("reward_spell", reward_spell)
                .with("reward_spell_cast", reward_spell_cast)
                .with("condition_id", row.number::<u32>(qt::REQUIRED_CONDITION)?),
        );
        presentation.push(
            Row::new()
                .with("quest_entry", entry)
                .with("point_map_id", row.number::<u32>("PointMapId")?)
                .with("point_x", row.number::<f32>("PointX")?)
                .with("point_y", row.number::<f32>("PointY")?)
                .with("point_opt", row.number::<u32>("PointOpt")?)
                .with(
                    "end_text",
                    row.optional_text("EndText")?.unwrap_or_default(),
                )
                .with(
                    "objective_text_1",
                    row.optional_text("ObjectiveText1")?.unwrap_or_default(),
                )
                .with(
                    "objective_text_2",
                    row.optional_text("ObjectiveText2")?.unwrap_or_default(),
                )
                .with(
                    "objective_text_3",
                    row.optional_text("ObjectiveText3")?.unwrap_or_default(),
                )
                .with(
                    "objective_text_4",
                    row.optional_text("ObjectiveText4")?.unwrap_or_default(),
                )
                .with("emote_1", row.number::<u32>("DetailsEmote1")?)
                .with("emote_delay_1", row.number::<u32>("DetailsEmoteDelay1")?)
                .with("emote_2", row.number::<u32>("DetailsEmote2")?)
                .with("emote_delay_2", row.number::<u32>("DetailsEmoteDelay2")?)
                .with("emote_3", row.number::<u32>("DetailsEmote3")?)
                .with("emote_delay_3", row.number::<u32>("DetailsEmoteDelay3")?)
                .with("emote_4", row.number::<u32>("DetailsEmote4")?)
                .with("emote_delay_4", row.number::<u32>("DetailsEmoteDelay4")?),
        );
        quest_text_rows.push(
            Row::new()
                .with("quest_entry", entry)
                .with("details", text(qt::DETAILS)?)
                .with("objectives", text(qt::OBJECTIVES)?)
                .with("offer_reward_text", text(qt::OFFER_REWARD_TEXT)?)
                .with("request_items_text", text(qt::REQUEST_ITEMS_TEXT)?),
        );
        let mut obj_index: u8 = 0;
        for i in 0..4 {
            let id: i64 = row.number(&format!("ReqCreatureOrGOId{}", i + 1))?;
            let count: u32 = row.number(&format!("ReqCreatureOrGOCount{}", i + 1))?;
            let spell_id: u32 = row.number(&format!("ReqSpellCast{}", i + 1))?;
            if count == 0 {
                continue;
            }
            if id > 0 {
                objective_rows.push(objective(obj_id, entry, obj_index, 0, id, count));
                if spell_id != 0 {
                    cast_objective_rows.push(cast_objective(
                        cast_obj_id,
                        entry,
                        obj_index,
                        spell_id,
                    ));
                    cast_obj_id += 1;
                }
                obj_id += 1;
                obj_index += 1;
            } else if id < 0 {
                let go_entry = id.unsigned_abs();
                if spell_id != 0 || goobers.contains(&go_entry) {
                    objective_rows.push(objective(obj_id, entry, obj_index, 2, go_entry, count));
                    if spell_id != 0 {
                        cast_objective_rows.push(cast_objective(
                            cast_obj_id,
                            entry,
                            obj_index,
                            spell_id,
                        ));
                        cast_obj_id += 1;
                    }
                    obj_id += 1;
                    obj_index += 1;
                }
            }
        }
        for i in 0..4 {
            // ReqSource items unlock quest-only drops without adding a delivery counter.
            let source: u32 = row.number(&format!("ReqSourceId{}", i + 1))?;
            if source != 0 {
                let count: u32 = row.number(&format!("ReqSourceCount{}", i + 1))?;
                source_requirements.push(
                    Row::new()
                        .with("id", entry * 4 + i as u64)
                        .with("quest_entry", entry)
                        .with("item_entry", source)
                        .with("required_count", count),
                );
            }
            let item: i64 = row.number(&format!("ReqItemId{}", i + 1))?;
            let count: u32 = row.number(&format!("ReqItemCount{}", i + 1))?;
            if item > 0 && count > 0 && item_templates.contains(&(item as u64)) {
                objective_rows.push(objective(obj_id, entry, obj_index, 1, item, count));
                obj_id += 1;
                obj_index += 1;
            }
        }
        quest_obj_count.insert(entry, obj_index);
        let faction: u32 = row.number("RepObjectiveFaction")?;
        if faction != 0 {
            let standing: i32 = row.number("RepObjectiveValue")?;
            reputation_objectives.push((entry, faction, standing));
        }
        for i in 0..4 {
            let item: u64 = row.number(&format!("RewItemId{}", i + 1))?;
            let count: u32 = row.number(&format!("RewItemCount{}", i + 1))?;
            if item > 0 {
                reward_item_rows.push(
                    Row::new()
                        .with("id", rew_id)
                        .with("quest_entry", entry)
                        .with("item_entry", item)
                        .with("count", count.max(1)),
                );
                rew_id += 1;
            }
        }
        let mut choice_rank = 0u8;
        for i in 0..6 {
            let item: u64 = row.number(&format!("RewChoiceItemId{}", i + 1))?;
            let count: u32 = row.number(&format!("RewChoiceItemCount{}", i + 1))?;
            if item > 0 {
                reward_choice_rows.push(
                    Row::new()
                        .with("id", rew_choice_id)
                        .with("quest_entry", entry)
                        .with("choice_index", choice_rank)
                        .with("item_entry", item)
                        .with("count", count.max(1)),
                );
                rew_choice_id += 1;
                choice_rank += 1;
            }
        }
    }

    for row in parse_table(dump, "areatrigger_involvedrelation")?.iter() {
        let trigger: u64 = row.number(ai::TRIGGER)?;
        let quest: u64 = row.number(ai::QUEST)?;
        if trigger == 0 || !valid_quests.contains(&quest) {
            continue;
        }
        let idx = quest_obj_count.get(&quest).copied().unwrap_or(0);
        objective_rows.push(objective(obj_id, quest, idx, 3, trigger, 1));
        obj_id += 1;
        quest_obj_count.insert(quest, idx + 1);
    }

    // Append after triggers so existing quest counters and objective row IDs stay stable.
    for (quest, faction, standing) in reputation_objectives {
        objective_rows.push(objective(
            obj_id,
            quest,
            quest_obj_count[&quest],
            lyracore_shared::quest::objective_kind::REPUTATION,
            faction,
            standing as u32,
        ));
        obj_id += 1;
    }

    let mut creature_quest_rows: Vec<Row> = Vec::new();
    let mut cq_id: u64 = 1;
    let mut emit_relations = |pairs: &[(u64, u64)], role: u8| {
        let mut local: Vec<(u64, u64)> = pairs
            .iter()
            .copied()
            .filter(|(giver, q)| {
                valid_quests.contains(q)
                    && local_givers.is_none_or(|(creatures, _)| creatures.contains(giver))
            })
            .collect();
        local.sort_unstable();
        local.dedup();
        for (creature, quest) in local {
            creature_quest_rows.push(
                Row::new()
                    .with("id", cq_id)
                    .with("creature_entry", creature)
                    .with("quest_entry", quest)
                    .with("role", role),
            );
            cq_id += 1;
        }
    };
    emit_relations(&starts, 0);
    emit_relations(&ends, 1);

    let mut go_quest_rows: Vec<Row> = Vec::new();
    let mut gq_id: u64 = 1;
    let mut emit_go_relations = |pairs: &[(u64, u64)], role: u8| {
        let mut local: Vec<(u64, u64)> = pairs
            .iter()
            .copied()
            .filter(|(giver, q)| {
                valid_quests.contains(q)
                    && local_givers.is_none_or(|(_, gameobjects)| gameobjects.contains(giver))
            })
            .collect();
        local.sort_unstable();
        local.dedup();
        for (go_entry, quest) in local {
            go_quest_rows.push(
                Row::new()
                    .with("id", gq_id)
                    .with("go_entry", go_entry)
                    .with("quest_entry", quest)
                    .with("role", role),
            );
            gq_id += 1;
        }
    };
    emit_go_relations(&go_starts, 0);
    emit_go_relations(&go_ends, 1);

    let prerequisites = links.prerequisite_rows(&valid_quests);
    Ok(QuestEtl {
        entries: valid_quests,
        templates: quest_rows,
        flags: quest_flag_rows,
        emotes: quest_emote_rows,
        greetings: vmangos_quests::greeting_rows(
            dump,
            local_givers.unwrap_or((catalogue_creatures, catalogue_gameobjects)),
        )?,
        texts: quest_text_rows,
        objectives: objective_rows,
        source_requirements,
        presentation,
        cast_objectives: cast_objective_rows,
        reward_items: reward_item_rows,
        reward_choices: reward_choice_rows,
        relations: creature_quest_rows,
        go_relations: go_quest_rows,
        reward_mail: reward_mail_rows,
        reward_mail_template_ids,
        availability: availability_rows,
        prerequisites,
        acceptance,
        no_spillover: no_spillover_rows,
    })
}

fn objective(
    id: u64,
    quest_entry: u64,
    index: u8,
    kind: u8,
    target: impl Into<Value>,
    count: u32,
) -> Row {
    Row::new()
        .with("id", id)
        .with("quest_entry", quest_entry)
        .with("obj_index", index)
        .with("kind", kind)
        .with("target_entry", target)
        .with("required_count", count)
}

fn cast_objective(id: u64, quest_entry: u64, index: u8, spell_id: u32) -> Row {
    Row::new()
        .with("id", id)
        .with("quest_entry", quest_entry)
        .with("obj_index", index)
        .with("spell_id", spell_id)
}

fn forbidden_items(dump: &(impl TableRows + ?Sized)) -> Result<std::collections::HashSet<u64>> {
    dump.rows("forbidden_items")?
        .iter()
        .map(|row| row.number("entry"))
        .collect()
}

#[cfg(test)]
fn build_items_and_loot(
    dump: &(impl crate::dump::TableRows + ?Sized),
    creature_loot_ids: &std::collections::HashMap<u64, u64>,
    vendor_entries: &std::collections::HashSet<u64>,
    extra_item_entries: &std::collections::HashSet<u64>,
    mail_loot_item_entries: &std::collections::HashSet<u64>,
) -> Result<ItemRows> {
    build_items_and_loot_with_spells(
        dump,
        creature_loot_ids,
        vendor_entries,
        extra_item_entries,
        mail_loot_item_entries,
        None,
    )
}

/// `known_spells` is the imported spell ids; vmangos zeroes a required spell outside it.
#[allow(clippy::too_many_lines)]
fn build_items_and_loot_with_spells(
    dump: &(impl crate::dump::TableRows + ?Sized),
    creature_loot_ids: &std::collections::HashMap<u64, u64>,
    vendor_entries: &std::collections::HashSet<u64>,
    extra_item_entries: &std::collections::HashSet<u64>,
    mail_loot_item_entries: &std::collections::HashSet<u64>,
    known_spells: Option<&std::collections::HashSet<u64>>,
) -> Result<ItemRows> {
    use std::collections::HashSet;

    let drops_by_lootid = parse_creature_drops(dump)?;
    let forbidden = forbidden_items(dump)?;

    let mut loot_rows: Vec<Row> = Vec::new();
    let mut item_ids: HashSet<u64> = [25, 50, 51, 52].into_iter().collect();
    item_ids.extend(extra_item_entries.iter().copied());
    item_ids.extend(mail_loot_item_entries.iter().copied());
    let mut loot_id: u64 = 1;
    let mut creatures: Vec<(&u64, &u64)> = creature_loot_ids.iter().collect();
    creatures.sort();
    for (creature_entry, lootid) in creatures {
        let Some(drops) = drops_by_lootid.get(lootid) else {
            continue;
        };
        for drop in drops {
            if forbidden.contains(&drop.item) {
                continue;
            }
            below_operator_templates("creature_loot_template", *creature_entry, drop.item)?;
            item_ids.insert(drop.item);
            loot_rows.push(drop.row(loot_id, "creature_entry", *creature_entry));
            loot_id += 1;
        }
    }

    let mut vendor_rows: Vec<Row> = Vec::new();
    let mut vendor_id: u64 = 1;
    let mut nv_seen: HashSet<(u64, u64)> = HashSet::new();
    for row in parse_table(dump, "npc_vendor")?.iter() {
        let entry: u64 = row.number(nv::ENTRY)?;
        if !vendor_entries.contains(&entry) {
            continue;
        }
        let item: u64 = row.number(nv::ITEM)?;
        if item == 0 || forbidden.contains(&item) {
            continue;
        }
        let slot: u32 = row.number(nv::SLOT)?;
        let max_count: u32 = row.number(nv::MAXCOUNT)?;
        let restock_seconds: u32 = row.number("incrtime")?;
        let stock_flags: u32 = row.number("itemflags")?;
        let condition: u32 = row.number("condition_id")?;
        if (max_count == 0) != (restock_seconds == 0) || !nv_seen.insert((entry, item)) {
            continue;
        }
        item_ids.insert(item);
        vendor_rows.push(vendor_offer(
            vendor_id,
            entry,
            item,
            slot,
            (max_count, restock_seconds, stock_flags),
            condition,
            false,
        )?);
        vendor_id += 1;
    }

    let mut tmpl_stock: HashMap<u64, Vec<_>> = HashMap::new();
    for row in parse_table(dump, "npc_vendor_template")?.iter() {
        let t: u64 = row.number("entry")?;
        let item: u64 = row.number("item")?;
        let max_count: u32 = row.number("maxcount")?;
        let slot: u32 = row.number("slot")?;
        let restock_seconds: u32 = row.number("incrtime")?;
        let stock_flags: u32 = row.number("itemflags")?;
        let condition: u32 = row.number("condition_id")?;
        if (max_count == 0) != (restock_seconds == 0) {
            continue;
        }
        if t != 0 && item != 0 && !forbidden.contains(&item) {
            tmpl_stock.entry(t).or_default().push((
                item,
                slot,
                (max_count, restock_seconds, stock_flags),
                condition,
            ));
        }
    }
    let (creature_entry, vendor_id_column) = ("entry", "vendor_id");
    for row in dump
        .columns("creature_template", &[creature_entry, vendor_id_column])?
        .iter()
    {
        let entry: u64 = row.number(creature_entry)?;
        if !vendor_entries.contains(&entry) {
            continue;
        }
        let vt: u64 = row.number(vendor_id_column)?;
        let Some(stock) = tmpl_stock.get(&vt).filter(|_| vt != 0) else {
            continue;
        };
        for &(item, slot, stock, condition) in stock {
            if !nv_seen.insert((entry, item)) {
                continue;
            }
            item_ids.insert(item);
            vendor_rows.push(vendor_offer(
                vendor_id, entry, item, slot, stock, condition, true,
            )?);
            vendor_id += 1;
        }
    }

    let mut item_rows: Vec<Row> = Vec::new();
    let mut wrapper_rows: Vec<Row> = Vec::new();
    let mut query_rows = Vec::new();
    let mut set_item_rows: Vec<Row> = Vec::new();
    let mut emitted: HashSet<u64> = HashSet::new();
    let mut resist_nonzero_count: u64 = 0;
    let mut startquest_nonzero_count: u64 = 0;
    for row in parse_table(dump, "item_template")?.iter() {
        let read = |column: &str| it::read(row, column);
        let entry: u64 = row.number(it::ENTRY)?;
        if u32::try_from(entry).is_ok_and(lyracore_package_delta::ids::is_operator_template_id) {
            bail!("item_template entry {entry} belongs to the Operator Template Range");
        }
        if entry >= u64::from(OPERATOR_TEMPLATE_ID_FLOOR) {
            bail!("item_template entry {entry} is outside the source item range");
        }
        if entry == 0 {
            continue;
        }
        emitted.insert(entry);
        let (mut s_str, mut s_agi, mut s_sta, mut s_int, mut s_spi) = (0i32, 0, 0, 0, 0);
        let mut stat_types = Vec::with_capacity(10);
        let mut stat_values = Vec::with_capacity(10);
        for i in 0..10 {
            let st: u8 = row.number(&format!("stat_type{}", i + 1))?;
            let sv: i32 = row.number(&format!("stat_value{}", i + 1))?;
            stat_types.push(st);
            stat_values.push(sv);
            match st {
                3 => s_agi += sv,
                4 => s_str += sv,
                5 => s_int += sv,
                6 => s_spi += sv,
                7 => s_sta += sv,
                _ => {}
            }
        }
        let mut damage_min = Vec::with_capacity(5);
        let mut damage_max = Vec::with_capacity(5);
        let mut damage_school = Vec::with_capacity(5);
        let mut cooldowns = Vec::with_capacity(5);
        let mut category_cooldowns = Vec::with_capacity(5);
        for n in 1..=5 {
            damage_min.push(row.number::<f32>(&format!("dmg_min{n}"))?);
            damage_max.push(row.number::<f32>(&format!("dmg_max{n}"))?);
            damage_school.push(row.number::<u8>(&format!("dmg_type{n}"))?);
            cooldowns.push(row.number(&format!("spellcooldown_{n}"))?);
            category_cooldowns.push(row.number(&format!("spellcategorycooldown_{n}"))?);
        }
        query_rows.push(
            Row::new()
                .with("entry", entry)
                .with(
                    "description",
                    row.optional_text("description")?.unwrap_or_default(),
                )
                .with("page_language", row.number::<u32>("page_language")?)
                .with("page_material", row.number::<u32>("page_material")?)
                .with("material", row.number::<i32>("material")?)
                .with(
                    "required_city_rank",
                    row.number::<u32>("required_city_rank")?,
                )
                .with("ammo_type", row.number::<u32>("ammo_type")?)
                .with("range_mod", row.number::<f32>("range_mod")?)
                .with("area_bound", row.number::<u32>("area_bound")?)
                .with("map_bound", row.number::<u32>("map_bound")?)
                .with("stat_types", stat_types)
                .with("stat_values", Value::I32s(stat_values))
                .with("damage_min", damage_min)
                .with("damage_max", damage_max)
                .with("damage_school", damage_school)
                .with("cooldowns", Value::I32s(cooldowns))
                .with("category_cooldowns", Value::I32s(category_cooldowns)),
        );
        let stack: u32 = row.number::<u32>(it::STACKABLE)?.max(1);
        let allowed_class = normalize_item_mask(row.number(it::ALLOWED_CLASS)?)?;
        let allowed_race = normalize_item_mask(row.number(it::ALLOWED_RACE)?)?;
        let holy: i32 = row.number(it::HOLY_RES)?;
        let fire: i32 = row.number(it::FIRE_RES)?;
        let nature: i32 = row.number(it::NATURE_RES)?;
        let frost: i32 = row.number(it::FROST_RES)?;
        let shadow: i32 = row.number(it::SHADOW_RES)?;
        let arcane: i32 = row.number(it::ARCANE_RES)?;
        if holy != 0 || fire != 0 || nature != 0 || frost != 0 || shadow != 0 || arcane != 0 {
            resist_nonzero_count += 1;
        }
        let sp3: u32 = row.number(it::SPELLID_3)?;
        let spt3: u8 = row.number(it::SPELLTRIGGER_3)?;
        let sp4: u32 = row.number(it::SPELLID_4)?;
        let spt4: u8 = row.number(it::SPELLTRIGGER_4)?;
        let sp5: u32 = row.number(it::SPELLID_5)?;
        let spt5: u8 = row.number(it::SPELLTRIGGER_5)?;
        let req_skill: u32 = row.number(it::REQUIRED_SKILL)?;
        let req_skill_rank: u32 = row.number(it::REQUIRED_SKILL_RANK)?;
        let req_spell: u32 = row.number(it::REQUIRED_SPELL)?;
        let req_spell =
            if known_spells.is_some_and(|spells| !spells.contains(&u64::from(req_spell))) {
                0
            } else {
                req_spell
            };
        let req_honor_rank: u32 = row.number(it::REQUIRED_HONOR_RANK)?;
        let req_rep_faction: u32 = row.number(it::REQUIRED_REPUTATION_FACTION)?;
        let req_rep_rank: u32 = row.number(it::REQUIRED_REPUTATION_RANK)?;
        let max_count: u32 = row.number(it::MAX_COUNT)?;
        let item_flags: u32 = row.number(it::FLAGS)?;
        let page_text: u32 = row.number(it::PAGE_TEXT)?;
        let gift_entry: u32 = row.number(it::WRAPPED_GIFT)?;
        if gift_entry != 0 {
            wrapper_rows.push(
                Row::new()
                    .with("entry", entry)
                    .with("gift_entry", gift_entry),
            );
        }
        let set_id: u32 = row.number(it::SET_ID)?;
        if set_id != 0 {
            set_item_rows.push(Row::new().with("entry", entry).with("set_id", set_id));
        }
        let start_quest: u32 = row.number(it::START_QUEST)?;
        if start_quest != 0 {
            startquest_nonzero_count += 1;
        }
        let bag_family: u32 = row.number(it::BAG_FAMILY)?;
        let buy_count: u32 = row.number::<u32>(it::BUY_COUNT)?.max(1);
        let food_type: u8 = row.number(it::FOOD_TYPE)?;
        let lock_id: u32 = row.number(it::LOCK_ID)?;
        let money_min: u32 = row.number(it::MIN_MONEY_LOOT)?;
        let money_max: u32 = row.number(it::MAX_MONEY_LOOT)?;
        let number = |column: &str| Value::numeric(read(column)?);
        item_rows.push(
            Row::new()
                .with("entry", entry)
                .with("class", number(it::CLASS)?)
                .with("subclass", number(it::SUBCLASS)?)
                .with("name", read(it::NAME)?)
                .with("display_id", number(it::DISPLAY_ID)?)
                .with("quality", number(it::QUALITY)?)
                .with("inventory_type", number(it::INVENTORY_TYPE)?)
                .with("item_level", number(it::ITEM_LEVEL)?)
                .with("required_level", number(it::REQUIRED_LEVEL)?)
                .with("max_durability", number(it::MAX_DURABILITY)?)
                .with("buy_price", number(it::BUY_PRICE)?)
                .with("sell_price", number(it::SELL_PRICE)?)
                .with("max_stack", stack)
                .with("damage_min", number(it::DMG_MIN1)?)
                .with("damage_max", number(it::DMG_MAX1)?)
                .with("delay_ms", number(it::DELAY)?)
                .with("stat_strength", s_str)
                .with("stat_agility", s_agi)
                .with("stat_stamina", s_sta)
                .with("stat_intellect", s_int)
                .with("stat_spirit", s_spi)
                .with("stat_crit", 0u32)
                .with("stat_hit", 0u32)
                .with("stat_armor", number(it::ARMOR)?)
                .with("block_value", number(it::BLOCK)?)
                .with("restores_power", false)
                .with("spellid_1", row.number::<u32>(it::SPELLID_1)?)
                .with("spelltrigger_1", row.number::<u8>(it::SPELLTRIGGER_1)?)
                .with("spellid_2", row.number::<u32>(it::SPELLID_2)?)
                .with("spelltrigger_2", row.number::<u8>(it::SPELLTRIGGER_2)?)
                .with("container_slots", row.number::<u8>(it::CONTAINER_SLOTS)?)
                .with("sheath", row.number::<u8>(it::SHEATH)?)
                .with("bonding", row.number::<u8>(it::BONDING)?)
                .with("holy_res", holy)
                .with("fire_res", fire)
                .with("nature_res", nature)
                .with("frost_res", frost)
                .with("shadow_res", shadow)
                .with("arcane_res", arcane)
                .with("spellid_3", sp3)
                .with("spelltrigger_3", spt3)
                .with("spellid_4", sp4)
                .with("spelltrigger_4", spt4)
                .with("spellid_5", sp5)
                .with("spelltrigger_5", spt5)
                .with("required_skill", req_skill)
                .with("required_skill_rank", req_skill_rank)
                .with("required_reputation_faction", req_rep_faction)
                .with("required_reputation_rank", req_rep_rank)
                .with("max_count", max_count)
                .with("item_flags", item_flags)
                .with("page_text", page_text)
                .with("start_quest", start_quest)
                .with("bag_family", bag_family)
                .with("buy_count", buy_count)
                .with("food_type", food_type)
                .with("allowed_class", allowed_class)
                .with("allowed_race", allowed_race)
                .with("random_property", item_property::template_pool(row)?)
                .with("spellppmrate_1", row.number::<f32>(it::SPELLPPMRATE_1)?)
                .with("spellppmrate_2", row.number::<f32>(it::SPELLPPMRATE_2)?)
                .with("spellppmrate_3", row.number::<f32>(it::SPELLPPMRATE_3)?)
                .with("spellppmrate_4", row.number::<f32>(it::SPELLPPMRATE_4)?)
                .with("spellppmrate_5", row.number::<f32>(it::SPELLPPMRATE_5)?)
                .with("spellcategory_1", row.number::<u32>("spellcategory_1")?)
                .with("spellcategory_2", row.number::<u32>("spellcategory_2")?)
                .with("spellcategory_3", row.number::<u32>("spellcategory_3")?)
                .with("spellcategory_4", row.number::<u32>("spellcategory_4")?)
                .with("spellcategory_5", row.number::<u32>("spellcategory_5")?)
                .with("damage_school", row.number::<u8>("dmg_type1")?)
                .with("lock_id", lock_id)
                .with("money_min", money_min)
                .with("money_max", money_max)
                .with("spellcharges_1", row.number::<i32>(it::SPELLCHARGES_1)?)
                .with("spellcharges_2", row.number::<i32>(it::SPELLCHARGES_2)?)
                .with("spellcharges_3", row.number::<i32>(it::SPELLCHARGES_3)?)
                .with("spellcharges_4", row.number::<i32>(it::SPELLCHARGES_4)?)
                .with("spellcharges_5", row.number::<i32>(it::SPELLCHARGES_5)?)
                .with("required_spell", req_spell)
                .with("required_honor_rank", req_honor_rank)
                .with("duration_secs", row.number::<u32>(it::DURATION)?)
                .with("extra_flags", row.number::<u32>("extra_flags")?),
        );
    }
    eprintln!(
        "items: {} of {} imported templates carry a nonzero resistance; {} carry a nonzero startquest",
        resist_nonzero_count,
        emitted.len(),
        startquest_nonzero_count
    );

    let mut missing_mail_items: Vec<u64> = mail_loot_item_entries
        .iter()
        .copied()
        .filter(|e| !emitted.contains(e))
        .collect();
    missing_mail_items.sort_unstable();
    if let Some(&item) = missing_mail_items.first() {
        bail!("item_template: mail_loot_template item {item} has no item_template row");
    }

    let mut dangling: Vec<u64> = item_ids
        .iter()
        .copied()
        .filter(|e| !emitted.contains(e))
        .collect();
    dangling.sort_unstable();
    if !dangling.is_empty() {
        eprintln!(
            "items: WARNING — {} referenced item(s) have NO item_template row (e.g. {:?})",
            dangling.len(),
            dangling.iter().take(8).collect::<Vec<_>>(),
        );
    }

    Ok(ItemRows {
        replacement: ItemReplacement {
            entries: emitted,
            loot_row_count: loot_rows.len() as u64,
            vendor_row_count: vendor_rows.len() as u64,
        },
        templates: item_rows,
        wrappers: wrapper_rows,
        queries: query_rows,
        set_items: set_item_rows,
        loot: loot_rows,
        vendors: vendor_rows,
    })
}

#[derive(Debug)]
struct ItemRows {
    templates: Vec<Row>,
    wrappers: Vec<Row>,
    queries: Vec<Row>,
    set_items: Vec<Row>,
    loot: Vec<Row>,
    vendors: Vec<Row>,
    replacement: ItemReplacement,
}

/// `stock` is the offer's `(max_count, restock_seconds, stock_flags)`.
fn vendor_offer(
    id: u64,
    creature_entry: u64,
    item_entry: u64,
    slot: u32,
    (max_count, restock_seconds, stock_flags): (u32, u32, u32),
    condition: u32,
    from_template: bool,
) -> Result<Row> {
    below_operator_templates("npc_vendor", creature_entry, item_entry)?;
    Ok(Row::new()
        .with("id", id)
        .with("creature_entry", creature_entry)
        .with("item_entry", item_entry)
        .with("slot", slot)
        .with("max_count", max_count)
        .with("restock_seconds", restock_seconds)
        .with("stock_flags", stock_flags)
        .with("condition_id", condition)
        .with("from_template", from_template))
}

/// The Module refuses a base loot or vendor row that names an Operator template, so the import
/// refuses it before its first write.
fn below_operator_templates(table: &str, creature_entry: u64, item_entry: u64) -> Result<()> {
    let floor = u64::from(OPERATOR_TEMPLATE_ID_FLOOR);
    ensure!(
        creature_entry < floor && item_entry < floor,
        "{table}: creature {creature_entry} item {item_entry} reaches the Operator Template Range ({floor})"
    );
    Ok(())
}

#[derive(Debug, Clone)]
pub(crate) struct ItemReplacement {
    entries: std::collections::HashSet<u64>,
    loot_row_count: u64,
    vendor_row_count: u64,
}

fn build_mail_loot(
    dump: &(impl crate::dump::TableRows + ?Sized),
    reward_mail_template_ids: &std::collections::HashSet<u64>,
) -> Result<(Vec<Row>, std::collections::HashSet<u64>)> {
    let mut templates = vmangos_loot::parse(dump, "mail_loot_template")?;
    let mut rows = Vec::new();
    let mut items = std::collections::HashSet::new();
    let mut ids: Vec<_> = reward_mail_template_ids.iter().copied().collect();
    ids.sort_unstable();
    for entry in ids {
        for drop in templates.remove(&entry).unwrap_or_default() {
            items.insert(drop.item);
            rows.push(drop.row(rows.len() as u64 + 1, "mail_template_id", entry));
        }
    }
    Ok((rows, items))
}

pub(crate) fn creature_row_kept_in_scope(
    scope: &WorldImportScope,
    map: i64,
    x: f64,
    y: f64,
    z: f64,
    raw_entry: u64,
) -> bool {
    scope.contains_map(map)
        && ((raw_entry != 0 && scope.forced_creature_entries.contains(&raw_entry))
            || scope.contains(map, x, y, z))
}

pub(crate) const FAMILIES: &[&str] = &[
    "creatures",
    "items",
    "loot",
    "gossip",
    "quests",
    "gameobjects",
    "trainers",
    "casts",
    "creature-ai",
    "globals",
    "spellmeta",
    game_events::FAMILY,
    vmangos_pets::FAMILY,
    battlegrounds::FAMILY,
];

pub(crate) fn family_active(args: &WorldImportArgs, name: &str) -> bool {
    match &args.family {
        None => true,
        Some(f) => f == name,
    }
}

fn run_package_stages(args: &WorldImportArgs, plan: &DumpPlan) -> Result<()> {
    let families = FAMILIES.iter().copied().chain(["spell"]).filter(|&family| {
        let quest_event_reload = family == "creature-ai"
            && args.world_profile.is_some()
            && family_active(args, "quests");
        // No Package claims Game Event, pet or battleground rows.
        (writes_family(args, family) || quest_event_reload)
            && !matches!(
                family,
                game_events::FAMILY | vmangos_pets::FAMILY | battlegrounds::FAMILY
            )
    });
    if let Some(root) = &args.packages {
        for family in families {
            let watch_base = match plan.stamps.as_slice() {
                [("spell", _)] if family == "spell" => {
                    std::env::var("LYRACORE_WATCH_SPELL_BASE").ok()
                }
                _ => None,
            };
            package_delta::reapply(
                &args.scope,
                args.apply,
                &args.shard,
                family,
                root,
                watch_base.as_deref(),
            )?;
        }
    } else if args.apply {
        package_delta::warn_not_reapplied(&families.collect::<Vec<_>>());
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct DumpPlan {
    pub(crate) loads: Vec<TableLoad>,
    /// The creature spawns, which load after the EventAI definitions their spawn events run.
    pub(crate) spawns: Option<TableLoad>,
    /// The static gameobject placements, which load before the pool rolls.
    pub(crate) placements: Option<TableLoad>,
    pub(crate) pool_roll_batches: Vec<String>,
    pub(crate) eventai_definition_batches: Vec<String>,
    pub(crate) eventai_relay_definition_batches: Vec<String>,
    pub(crate) eventai_definition_count: u64,
    pub(crate) eventai_relay_definition_count: u64,
    pub(crate) eventai_instruction_count: u64,
    pub(crate) world_source_manifest: Option<String>,
    pub(crate) stamps: Vec<(&'static str, u64)>,
    pub(crate) item_replacement: Option<ItemReplacement>,
}

/// One write of an import after its plain loads, in the order the import makes it.
pub(crate) enum Step<'a> {
    Load(&'a TableLoad),
    Call(&'static str, &'a str),
}

impl DumpPlan {
    // Load GameObject dependencies before AI, then creatures whose spawn events can invoke AI.
    pub(crate) fn steps<'a>(&'a self, args: &WorldImportArgs) -> Result<Vec<Step<'a>>> {
        let mut steps = Vec::new();
        if family_active(args, "gameobjects") {
            steps.extend(self.placements.iter().map(Step::Load));
            for batch in &self.pool_roll_batches {
                steps.push(Step::Call("arm_pools", batch.as_str()));
            }
        }
        if family_active(args, "creature-ai") {
            let catalogue = self
                .eventai_relay_definition_batches
                .first()
                .context("EventAI relay plan has no atomic catalogue")?;
            steps.push(Step::Call(
                "import_creature_ai_relay_definitions",
                catalogue.as_str(),
            ));
            for (index, batch) in self.eventai_definition_batches.iter().enumerate() {
                steps.push(Step::Call(
                    if index == 0 {
                        "import_creature_ai_definitions"
                    } else {
                        "import_creature_ai_definitions_append"
                    },
                    batch.as_str(),
                ));
            }
        }
        if family_active(args, "creatures") {
            steps.extend(self.spawns.iter().map(Step::Load));
        }
        Ok(steps)
    }
}

pub(crate) type CreatureSpawnRow = (u64, u64, f64, f64, f64, f64, u8, u32, i64);

struct GoMeta {
    icon: String,
    query_data: [i32; 24],
    faction: u32,
    flags: u32,
    stored_type: u8,
    disp: u32,
    name: String,
    data0: u32,
    data1: u32,
    auto_close: u32,
    activation: u32,
    trap_charges: u32,
    trap_spell_id: u32,
    trap_cooldown_secs: u32,
    meeting_stone_area_id: u32,
    ritual: Option<GoRitual>,
    capture_events: Option<[u32; 8]>,
    size: f32,
    money: (u32, u32),
    script_start: GoScriptStart,
}

/// Sparse use settings kept separate from the client query fields.
#[derive(Default, PartialEq)]
struct GoScriptStart {
    event_id: u32,
    quest_id: u32,
    chest_level: u32,
    allow_mounted: bool,
    script_name: String,
    linked_trap: u32,
    goober_spell: u32,
    party_only: bool,
    page_id: u32,
}

// vmangos GameObjectInfo summoningRitual: data0, data1, data2, data3 and data6.
struct GoRitual {
    required_participants: u32,
    spell_id: u32,
    anim_spell_id: u32,
    persistent: bool,
    casters_grouped: bool,
}

/// One source `gameobject` row the import keeps.
struct GoPlacement {
    db_guid: u32,
    entry: u64,
    map: i64,
    position: [f64; 4],
    initial_state: u8,
    animation_progress: u32,
    visibility_yd: f32,
    spawn_flags: u32,
    rotation: [f64; 4],
    respawn: (u32, u32),
    /// vmangos `spawntimesecsmin` below 0: the spawn shows only while a script summons it.
    summoned_only: bool,
    load_only: bool,
}

impl GoPlacement {
    /// The `game_gameobject` row of a static spawn, its runtime columns zero.
    fn load_row(&self) -> Row {
        let [x, y, z, orientation] = self.position;
        let [rotation_0, rotation_1, rotation_2, rotation_3] = self.rotation;
        let (respawn_min_secs, respawn_max_secs) = self.respawn;
        let row = Row::new()
            .with("guid", go_guid(self.db_guid))
            .with("template_entry", self.entry)
            .with("map_id", self.map)
            .with("x", x)
            .with("y", y)
            .with("z", z)
            .with("orientation", orientation)
            .with("state", self.initial_state)
            .with("created_at", 0u64)
            .with("respawn_at_micros", 0u64)
            .with("instance_id", 0u64)
            .with("grid_x", 0u64)
            .with("grid_y", 0u64)
            .with("cell", 0u64)
            .with("rotation_0", rotation_0)
            .with("rotation_1", rotation_1)
            .with("rotation_2", rotation_2)
            .with("rotation_3", rotation_3)
            .with("respawn_min_secs", respawn_min_secs)
            .with("respawn_max_secs", respawn_max_secs)
            .with("despawned", false)
            .with("animation_progress", self.animation_progress);
        self.with_flags(row)
    }

    fn with_flags(&self, row: Row) -> Row {
        if self.spawn_flags == 0 {
            row
        } else {
            row.with("spawn_flags", self.spawn_flags)
        }
    }
}

struct GameobjectSpawns {
    go_meta: std::collections::HashMap<u64, GoMeta>,
    goober_entries: std::collections::HashSet<u64>,
    placements: Vec<GoPlacement>,
    used_go: std::collections::HashSet<u64>,
    // An entry's smallest positive vmangos spawntimesecsmin, for a spawn without its own range.
    respawn_secs: std::collections::HashMap<u64, u32>,
}

/// A spawn's own respawn range from vmangos `spawntimesecsmin` and `spawntimesecsmax`. A negative
/// minimum (a summoned spawn) or a zero maximum gives none, (0, 0).
fn spawn_respawn_range(min_secs: i64, max_secs: i64) -> (u32, u32) {
    if min_secs < 0 || max_secs <= 0 {
        return (0, 0);
    }
    let secs = |secs: i64| u32::try_from(secs.min(i64::from(u32::MAX))).unwrap_or(u32::MAX);
    (secs(min_secs), secs(max_secs.max(min_secs)))
}

/// The `game_creature_spawn` load of the world spawns, each row's runtime columns zero; `rests`
/// holds, by source guid, what a spawn carries beyond its place.
fn spawn_load(
    spawns: &[CreatureSpawnRow],
    rests: &HashMap<u64, vmangos_creatures::SpawnRest>,
) -> TableLoad {
    let rows = spawns
        .iter()
        .map(
            |&(db_guid, entry, x, y, z, orientation, movement_type, respawn_secs, map)| {
                let placed = Row::new()
                    .with("guid", world_guid(entry, db_guid))
                    .with("entry", entry)
                    .with("map_id", map)
                    .with("x", x)
                    .with("y", y)
                    .with("z", z)
                    .with("orientation", orientation)
                    .with("respawn_at", 0u64)
                    .with("despawn_at", 0u64)
                    .with("movement_type", movement_type)
                    .with("respawn_secs", respawn_secs)
                    .with("life_seq", 0u64)
                    .with("instance_id", 0u64)
                    .with("source_guid", 0u64);
                match rests.get(&db_guid) {
                    Some(rest) => rest.name_on(placed),
                    None => placed,
                }
            },
        )
        .collect();
    TableLoad::new(
        lyracore_package_delta::CREATURE_FAMILY,
        "game_creature_spawn",
        rows,
    )
    .at_most(SPAWNS_PER_CALL)
}

// At ~12 µs/spawn and ~32 µs/placement, inserts take <70 ms per batch, excluding the clear.
const SPAWNS_PER_CALL: usize = 5_000;
const PLACEMENTS_PER_CALL: usize = 2_000;

#[expect(
    clippy::too_many_lines,
    reason = "Placement filtering and script roots must use the same selected rows"
)]
fn collect_gameobject_spawns(
    dump: &(impl crate::dump::TableRows + ?Sized),
    scope: &WorldImportScope,
) -> Result<GameobjectSpawns> {
    let go_tmpls = parse_table(dump, "gameobject_template")?;
    let data_columns: [String; 24] = std::array::from_fn(|i| format!("data{i}"));
    let go_meta: std::collections::HashMap<u64, GoMeta> = go_tmpls
        .iter()
        .map(|row| -> Result<_> {
            let entry: u64 = row.number(got::ENTRY)?;
            let raw_type: u32 = row.number(got::TYPE)?;
            let Ok(stored_type) = u8::try_from(raw_type) else {
                return Ok(None);
            };
            let disp: u32 = row.number(got::DISPLAY_ID)?;
            let name = row.text(got::NAME)?.to_string();
            let data0: u32 = row.number(got::DATA0)?;
            let data1 = match stored_type {
                GO_CHEST | GO_FISHINGHOLE | GO_DOOR | GO_BUTTON | GO_MEETINGSTONE | GO_CAMERA
                | GO_GUARDPOST | GO_SPELL_FOCUS | GO_SPELLCASTER => row.number(got::DATA1)?,
                // ObjectMgr::CheckAndFixGOChairHeightId defaults invalid heights to low.
                GO_CHAIR => match row.number::<i64>(got::DATA1)? {
                    height @ 0..=2 => height as u32,
                    _ => 0,
                },
                _ => 0,
            };
            use lyracore_shared::constants::go_activation::{
                CONSUMABLE, CUSTOM_ANIM, DESPAWN, START_OPEN,
            };
            // GameObject::HasCustomAnim applies to both trap and goober use.
            let mut activation = if matches!(stored_type, GO_TRAP | GO_GOOBER)
                && matches!(
                    disp,
                    2570 | 3071..=3074 | 4392 | 4472 | 4491 | 6785 | 6747 | 6871
                ) {
                CUSTOM_ANIM
            } else {
                0
            };
            let auto_close = match stored_type {
                GO_DOOR | GO_BUTTON => {
                    if data0 != 0 {
                        activation |= START_OPEN;
                    }
                    let immune = if stored_type == GO_DOOR {
                        got::DATA3
                    } else {
                        "data4"
                    };
                    if row.number::<u32>(immune)? != 0 {
                        activation |= DESPAWN;
                    }
                    row.number(got::DATA2)?
                }
                GO_GOOBER => {
                    let delay: u32 = row.number(got::DATA3)?;
                    if row.number::<u32>(got::DATA5)? != 0 {
                        activation |= CONSUMABLE | DESPAWN;
                    }
                    if row.number::<u32>("data11")? != 0 {
                        activation |= DESPAWN;
                    }
                    if delay >= 0x10000 && row.number::<u32>("data4")? != 0 {
                        activation |= CUSTOM_ANIM;
                    }
                    delay
                }
                _ => 0,
            };
            let (trap_spell_id, trap_charges, trap_cooldown_secs) = if stored_type == GO_TRAP {
                (
                    row.number(got::DATA3)?,
                    row.number("data4")?,
                    row.number(got::DATA5)?,
                )
            } else {
                (0, 0, 0)
            };
            let meeting_stone_area_id = if raw_type == u32::from(GO_MEETINGSTONE) {
                row.number(got::DATA2)?
            } else {
                0
            };
            let ritual = if stored_type == GO_SUMMONING_RITUAL {
                Some(GoRitual {
                    required_participants: data0,
                    spell_id: row.number(got::DATA1)?,
                    anim_spell_id: row.number(got::DATA2)?,
                    persistent: row.number::<u32>(got::DATA3)? != 0,
                    casters_grouped: row.number::<u32>(got::DATA6)? != 0,
                })
            } else {
                None
            };
            let size: f32 = row.number(got::SIZE)?;
            let money = if stored_type == GO_CHEST {
                (row.number(got::MIN_GOLD)?, row.number(got::MAX_GOLD)?)
            } else {
                (0, 0)
            };
            // vmangos tests an event or quest id with `> 0`; the source also stores -1.
            let positive = |column| -> Result<u32> {
                Ok(u32::try_from(row.number::<i64>(column)?).unwrap_or(0))
            };
            let capture_events = if stored_type == GO_CAPTURE_POINT {
                Some([
                    positive("data4")?,
                    positive("data5")?,
                    positive("data6")?,
                    positive("data7")?,
                    positive("data8")?,
                    positive("data9")?,
                    positive("data10")?,
                    positive("data11")?,
                ])
            } else {
                None
            };
            let script_start = GoScriptStart {
                page_id: if stored_type == GO_GOOBER {
                    positive("data7")?
                } else {
                    0
                },
                script_name: row.text("script_name")?.to_owned(),
                goober_spell: if stored_type == GO_GOOBER {
                    positive("data10")?
                } else {
                    0
                },
                party_only: stored_type == GO_SPELLCASTER && positive(got::DATA2)? != 0,
                linked_trap: match stored_type {
                    GO_BUTTON => positive(got::DATA3)?,
                    GO_CHEST => positive("data7")?,
                    GO_SPELL_FOCUS => positive(got::DATA2)?,
                    GO_GOOBER => positive("data12")?,
                    _ => 0,
                },
                event_id: match stored_type {
                    GO_CAMERA | GO_GOOBER => positive(got::DATA2)?,
                    GO_CHEST => positive(got::DATA6)?,
                    _ => 0,
                },
                quest_id: if stored_type == GO_GOOBER {
                    positive(got::DATA1)?
                } else {
                    0
                },
                chest_level: if stored_type == GO_CHEST {
                    positive("data9")?
                } else {
                    0
                },
                allow_mounted: match stored_type {
                    GO_QUESTGIVER => row.number::<u32>("data8")? != 0,
                    GO_TEXT | GO_SPELLCASTER => row.number::<u32>(got::DATA3)? != 0,
                    GO_GOOBER => row.number::<u32>("data17")? != 0,
                    _ => false,
                },
            };
            // The gameplay row repurposes several words. Keep the client layout separately.
            let mut query_data = [0; 24];
            for (word, column) in query_data.iter_mut().zip(&data_columns) {
                if row.has_column(column) {
                    let value = row.number::<i64>(column)?;
                    ensure!(
                        (i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(&value),
                        "gameobject_template {entry}: {column} exceeds a 32-bit word"
                    );
                    *word = value as i32;
                }
            }
            if stored_type == GO_CHAIR {
                query_data[1] = data1 as i32;
            }
            let icon = if row.has_column("icon") {
                row.optional_text("icon")?.unwrap_or_default().to_owned()
            } else {
                String::new()
            };
            Ok(Some((
                entry,
                GoMeta {
                    icon,
                    query_data,
                    faction: if row.has_column("faction") {
                        row.number("faction")?
                    } else {
                        0
                    },
                    flags: row.number(got::FLAGS)?,
                    stored_type,
                    disp,
                    name,
                    data0,
                    data1,
                    auto_close,
                    activation,
                    trap_charges,
                    trap_spell_id,
                    trap_cooldown_secs,
                    meeting_stone_area_id,
                    ritual,
                    capture_events,
                    size,
                    money,
                    script_start,
                },
            )))
        })
        .filter_map(Result::transpose)
        .collect::<Result<_>>()?;
    let go_meta = without_missing_quests(dump, go_meta)?;
    let goober_entries: std::collections::HashSet<u64> = go_meta
        .iter()
        .filter(|(_, m)| m.stored_type == GO_GOOBER)
        .map(|(&e, _)| e)
        .collect();
    let mut placements: Vec<GoPlacement> = Vec::new();
    let mut used_go: std::collections::HashSet<u64> = std::collections::HashSet::new();
    let mut respawn_secs: std::collections::HashMap<u64, u32> = std::collections::HashMap::new();
    let mut go_slice_counts = vec![0usize; scope.bounded_slices.len()];
    let mut go_whole_map_counts: std::collections::BTreeMap<i64, usize> =
        std::collections::BTreeMap::new();
    for row in parse_table(dump, "gameobject")?.iter() {
        let map = row.number::<i64>(go::MAP)?;
        let id: u64 = row.number(go::ID)?;
        let Some(meta) = go_meta.get(&id) else {
            continue;
        };
        let x: f64 = row.number(go::X)?;
        let y: f64 = row.number(go::Y)?;
        let z: f64 = row.number(go::Z)?;
        if !scope.contains(map, x, y, z) {
            continue;
        }
        let db_guid: u32 = row.number(go::GUID)?;
        let o: f64 = row.number(go::O)?;
        // A zero quaternion is valid packed identity, not a signal to derive rotation from facing.
        let rot0: f64 = row.number(go::ROT0)?;
        let rot1: f64 = row.number(go::ROT1)?;
        let rot2: f64 = row.number(go::ROT2)?;
        let rot3: f64 = row.number(go::ROT3)?;
        // Load GameObject Spawn can reveal a disabled placement of any type.
        let spawn_flags = row.number::<u32>("spawn_flags")?;
        let load_only = spawn_flags & 2 != 0;
        let initial_state = match row.number::<u8>("state")? {
            0 if matches!(meta.stored_type, GO_CHEST | GO_FISHINGHOLE) => 0,
            0 => 1,
            1 => 0,
            2 => 2,
            state => bail!("gameobject {db_guid}: unknown source state {state}"),
        };
        let spawn_secs = row.number::<i64>(go::SPAWN_TIME_SECS_MIN)?;
        let (respawn_min, respawn_max) =
            spawn_respawn_range(spawn_secs, row.number::<i64>(go::SPAWN_TIME_SECS_MAX)?);
        placements.push(GoPlacement {
            db_guid,
            entry: id,
            map,
            position: [x, y, z, o],
            initial_state,
            animation_progress: row.number("animprogress")?,
            visibility_yd: row.number("visibility_mod")?,
            spawn_flags,
            rotation: [rot0, rot1, rot2, rot3],
            respawn: (respawn_min, respawn_max),
            summoned_only: spawn_secs < 0,
            load_only,
        });
        for (index, slice) in scope.bounded_slices.iter().enumerate() {
            if slice.contains(map, x, y, z) {
                go_slice_counts[index] += 1;
            }
        }
        if scope.whole_maps.contains(&map) {
            *go_whole_map_counts.entry(map).or_insert(0) += 1;
        }
        used_go.insert(id);
        if spawn_secs > 0 {
            let spawn_secs = u32::try_from(spawn_secs).unwrap_or(u32::MAX);
            respawn_secs
                .entry(id)
                .and_modify(|secs| *secs = (*secs).min(spawn_secs))
                .or_insert(spawn_secs);
        }
    }
    for (slice, count) in scope.bounded_slices.iter().zip(go_slice_counts) {
        eprintln!(
            "filter: bounded slice {} (map {}) → {count} gameobject spawns",
            slice.name, slice.map_id
        );
    }
    for &map in &scope.whole_maps {
        let count = go_whole_map_counts.get(&map).copied().unwrap_or(0);
        eprintln!("filter: whole map {map} → {count} gameobject spawns");
    }

    Ok(GameobjectSpawns {
        go_meta,
        goober_entries,
        placements,
        used_go,
        respawn_secs,
    })
}

/// vmangos gates a goober's script on its quest only when the quest exists.
fn without_missing_quests(
    dump: &(impl crate::dump::TableRows + ?Sized),
    mut go_meta: std::collections::HashMap<u64, GoMeta>,
) -> Result<std::collections::HashMap<u64, GoMeta>> {
    if go_meta.values().all(|meta| meta.script_start.quest_id == 0) {
        return Ok(go_meta);
    }
    let quests = dump
        .columns("quest_template", &["entry"])?
        .iter()
        .map(|row| row.number::<u32>("entry"))
        .collect::<Result<std::collections::HashSet<_>>>()?;
    for meta in go_meta.values_mut() {
        if !quests.contains(&meta.script_start.quest_id) {
            meta.script_start.quest_id = 0;
        }
    }
    Ok(go_meta)
}

fn gameobject_template_rows(
    dump: &impl TableRows,
    spawns: &GameobjectSpawns,
    required_entries: &std::collections::BTreeSet<u64>,
) -> Result<GameobjectTemplateRows> {
    let mut display_bounds = HashMap::<u32, [f32; 6]>::new();
    for row in parse_table(dump, "gameobject_display_info_addon")?.iter() {
        display_bounds.insert(
            row.number("display_id")?,
            [
                row.number("min_x")?,
                row.number("min_y")?,
                row.number("min_z")?,
                row.number("max_x")?,
                row.number("max_y")?,
                row.number("max_z")?,
            ],
        );
    }
    let GameobjectSpawns {
        go_meta,
        placements,
        respawn_secs,
        ..
    } = spawns;
    let mut go_template_rows: Vec<Row> = Vec::new();
    let mut queries = Vec::new();
    let mut visibility = Vec::new();
    let mut go_trap_rows: Vec<Row> = Vec::new();
    let mut go_meeting_stone_rows: Vec<Row> = Vec::new();
    let mut capture_points = Vec::new();
    let mut go_ritual_rows: Vec<Row> = Vec::new();
    let mut go_script_start_rows: Vec<Row> = Vec::new();
    let rejected = dump.skipped_ids("event_scripts")?;
    let event_id = |id| if rejected.contains(&id) { 0 } else { id };
    let mut go_type_histogram: std::collections::BTreeMap<u8, u32> =
        std::collections::BTreeMap::new();
    for entry in required_entries {
        if !go_meta.contains_key(entry) {
            bail!("relay requires GameObject definition {entry}, which cannot be imported");
        }
    }
    let mut entries: Vec<_> = go_meta.keys().copied().collect();
    entries.sort_unstable();
    for entry in entries {
        let meta = &go_meta[&entry];
        *go_type_histogram.entry(meta.stored_type).or_insert(0) += 1;
        let chest_respawn_secs = respawn_secs.get(&entry).copied().unwrap_or(0);
        let bounds = display_bounds.get(&meta.disp).copied().unwrap_or_default();
        queries.push(
            Row::new()
                .with("entry", entry)
                .with("icon", meta.icon.as_str())
                .with("data", Value::I32s(meta.query_data.to_vec()))
                .with("faction", meta.faction),
        );
        go_template_rows.push(go_template_row(entry, meta, chest_respawn_secs, bounds));
        // GameObjectInfo::IsServerOnly reads a different word for each type.
        let server_only = match meta.stored_type {
            lyracore_shared::constants::go_type::GENERIC => meta.query_data[2],
            GO_TRAP => meta.query_data[8],
            GO_SPELL_FOCUS => meta.query_data[3],
            30 => meta.query_data[6], // aura generator
            _ => 0,
        } != 0;
        let stealthed = meta.stored_type == GO_TRAP && meta.query_data[9] != 0;
        if server_only || stealthed {
            visibility.push(
                Row::new()
                    .with("entry", entry)
                    .with("server_only", server_only)
                    .with("faction", meta.faction),
            );
        }
        if meta.trap_spell_id != 0 {
            go_trap_rows.push(
                Row::new()
                    .with("entry", entry)
                    .with("spell_id", meta.trap_spell_id)
                    .with("cooldown_secs", meta.trap_cooldown_secs),
            );
        }
        if meta.stored_type == GO_MEETINGSTONE {
            go_meeting_stone_rows.push(
                Row::new()
                    .with("entry", entry)
                    .with("min_level", meta.data0)
                    .with("max_level", meta.data1)
                    .with("area_id", meta.meeting_stone_area_id),
            );
        }
        if let Some(ritual) = &meta.ritual {
            go_ritual_rows.push(
                Row::new()
                    .with("entry", entry)
                    .with("required_participants", ritual.required_participants)
                    .with("spell_id", ritual.spell_id)
                    .with("anim_spell_id", ritual.anim_spell_id)
                    .with("persistent", ritual.persistent)
                    .with("casters_grouped", ritual.casters_grouped),
            );
        }
        if let Some(events) = meta.capture_events {
            let events = events.map(event_id);
            capture_points.push(
                Row::new()
                    .with("entry", entry)
                    .with("win_1", events[0])
                    .with("win_2", events[1])
                    .with("contested_1", events[2])
                    .with("contested_2", events[3])
                    .with("progress_1", events[4])
                    .with("progress_2", events[5])
                    .with("neutral_1", events[6])
                    .with("neutral_2", events[7]),
            );
        }
        if meta.script_start != GoScriptStart::default() {
            go_script_start_rows.push(
                Row::new()
                    .with("entry", entry)
                    .with("event_id", event_id(meta.script_start.event_id))
                    .with("quest_id", meta.script_start.quest_id)
                    .with("chest_level", meta.script_start.chest_level)
                    .with("allow_mounted", meta.script_start.allow_mounted)
                    .with("script_name", meta.script_start.script_name.as_str())
                    .with("linked_trap", meta.script_start.linked_trap)
                    .with("goober_spell", meta.script_start.goober_spell)
                    .with("party_only", meta.script_start.party_only)
                    .with("page_id", meta.script_start.page_id),
            );
        }
    }
    const GO_LIVE_TYPE_NAMES: &[(u8, &str)] = &[
        (GO_DOOR, "DOOR"),
        (GO_BUTTON, "BUTTON"),
        (GO_CHEST, "CHEST"),
        (GO_TRAP, "TRAP"),
        (GO_CHAIR, "CHAIR"),
        (GO_SPELL_FOCUS, "SPELL_FOCUS"),
        (GO_TEXT, "TEXT"),
        (GO_CAMERA, "CAMERA"),
        (GO_CAPTURE_POINT, "CAPTURE_POINT"),
        (GO_GOOBER, "GOOBER"),
        (GO_FISHINGHOLE, "FISHINGHOLE"),
        (17, "FISHINGNODE"),
        (GO_SUMMONING_RITUAL, "RITUAL"),
        (GO_AUCTIONHOUSE, "AUCTIONHOUSE"),
        (GO_SPELLCASTER, "SPELLCASTER"),
        (GO_FLAG_STAND, "FLAGSTAND"),
        (GO_FLAG_DROP, "FLAGDROP"),
    ];
    eprintln!(
        "gameobject type coverage ({} templates, {} spawns):",
        go_template_rows.len(),
        placements.len()
    );
    for (&type_id, &count) in &go_type_histogram {
        if type_id == GO_QUESTGIVER {
            eprintln!("  type {type_id:>2} QUESTGIVER {count} (quest flow, not use-dispatched)");
            continue;
        }
        if type_id == GO_MEETINGSTONE {
            eprintln!(
                "  type {type_id:>2} MEETINGSTONE {count} (meeting stone flow, not use-dispatched)"
            );
            continue;
        }
        match GO_LIVE_TYPE_NAMES.iter().find(|&&(t, _)| t == type_id) {
            Some((_, name)) => eprintln!("  type {type_id:>2} {name:<10} {count} (LIVE)"),
            None => eprintln!("  type {type_id:>2} {count} (outside direct use dispatch)"),
        }
    }
    Ok(GameobjectTemplateRows {
        templates: go_template_rows,
        queries,
        visibility,
        traps: go_trap_rows,
        meeting_stones: go_meeting_stone_rows,
        capture_points,
        rituals: go_ritual_rows,
        script_starts: go_script_start_rows,
    })
}

struct LootFamilyRows {
    pickpocket_rows: Vec<Row>,
    skinning_rows: Vec<Row>,
    gameobject_loot_rows: Vec<Row>,
    fishing_rows: Vec<Row>,
    item_loot_rows: Vec<Row>,
    item_disenchant: Vec<Row>,
    disenchant_loot: Vec<Row>,
}

fn build_loot_family_rows(
    dump: &(impl crate::dump::TableRows + ?Sized),
    creature_pickpocket_ids: &std::collections::HashMap<u64, u64>,
    creature_skin_ids: &std::collections::HashMap<u64, u64>,
    object_loot_ids_used: &[u32],
) -> Result<LootFamilyRows> {
    let drops_by_pickpocketid = vmangos_loot::parse(dump, "pickpocketing_loot_template")?;
    let mut pickpocket_rows: Vec<Row> = Vec::new();
    let mut pickpocket_row_id: u64 = 1;
    let mut pp_creatures: Vec<(&u64, &u64)> = creature_pickpocket_ids.iter().collect();
    pp_creatures.sort();
    for (creature_entry, pp_loot_id) in pp_creatures {
        let Some(drops) = drops_by_pickpocketid.get(pp_loot_id) else {
            continue;
        };
        for drop in drops {
            below_operator_templates("pickpocketing_loot_template", *creature_entry, drop.item)?;
            pickpocket_rows.push(drop.row(pickpocket_row_id, "creature_entry", *creature_entry));
            pickpocket_row_id += 1;
        }
    }

    let drops_by_skinid = vmangos_loot::parse(dump, "skinning_loot_template")?;
    let mut skin_ids_used: Vec<u64> = creature_skin_ids.values().copied().collect();
    skin_ids_used.sort_unstable();
    skin_ids_used.dedup();
    let mut skinning_rows: Vec<Row> = Vec::new();
    let mut skinning_row_id: u64 = 1;
    for skin_id in skin_ids_used {
        let Some(drops) = drops_by_skinid.get(&skin_id) else {
            continue;
        };
        for drop in drops {
            skinning_rows.push(drop.row(skinning_row_id, "skin_loot_id", skin_id));
            skinning_row_id += 1;
        }
    }

    let drops_by_goloot = vmangos_loot::parse(dump, "gameobject_loot_template")?;
    let mut go_loot_ids_used: Vec<u32> = object_loot_ids_used.to_vec();
    go_loot_ids_used.sort_unstable();
    go_loot_ids_used.dedup();
    let mut gameobject_loot_rows: Vec<Row> = Vec::new();
    let mut go_loot_row_id: u64 = 1;
    for loot_id in go_loot_ids_used {
        let Some(drops) = drops_by_goloot.get(&(loot_id as u64)) else {
            continue;
        };
        for drop in drops {
            gameobject_loot_rows.push(drop.row(go_loot_row_id, "loot_id", u64::from(loot_id)));
            go_loot_row_id += 1;
        }
    }

    let drops_by_zone = vmangos_loot::parse(dump, "fishing_loot_template")?;
    let mut fishing_rows: Vec<Row> = Vec::new();
    let mut fishing_row_id: u64 = 1;
    let mut zones: Vec<&u64> = drops_by_zone.keys().collect();
    zones.sort();
    for zone in zones {
        for drop in &drops_by_zone[zone] {
            fishing_rows.push(drop.row(fishing_row_id, "zone_id", *zone));
            fishing_row_id += 1;
        }
    }

    // Keep the patch-selected item -> loot ID link with the loot family. Many items
    // share each template, and opening a container uses a different ID namespace.
    let mut item_disenchant = Vec::new();
    for row in dump
        .columns("item_template", &["entry", "disenchant_id"])?
        .iter()
    {
        let disenchant_id = row.number::<u32>("disenchant_id")?;
        if disenchant_id != 0 {
            item_disenchant.push(
                Row::new()
                    .with("entry", row.number::<u32>("entry")?)
                    .with("disenchant_id", disenchant_id),
            );
        }
    }
    let mut disenchant_loot = Vec::new();
    let drops = vmangos_loot::parse(dump, "disenchant_loot_template")?;
    let mut ids: Vec<_> = drops.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        for drop in &drops[&id] {
            disenchant_loot.push(drop.row(disenchant_loot.len() as u64 + 1, "disenchant_id", id));
        }
    }

    let drops_by_item = vmangos_loot::parse(dump, "item_loot_template")?;
    let mut item_loot_rows: Vec<Row> = Vec::new();
    let mut lootable_entries: Vec<&u64> = drops_by_item.keys().collect();
    lootable_entries.sort();
    for lootable in lootable_entries {
        for drop in &drops_by_item[lootable] {
            item_loot_rows.push(drop.row(
                item_loot_rows.len() as u64 + 1,
                "lootable_entry",
                *lootable,
            ));
        }
    }

    eprintln!(
        "mapped: {} pickpocket_loot rows ({} creatures), {} skinning_loot rows ({} skin tables), \
         {} gameobject_loot rows ({} object loot ids), {} fishing_loot rows ({} zones), \
         {} item_loot rows ({} lootable items)",
        pickpocket_rows.len(),
        creature_pickpocket_ids.len(),
        skinning_rows.len(),
        creature_skin_ids
            .values()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        gameobject_loot_rows.len(),
        object_loot_ids_used.len(),
        fishing_rows.len(),
        drops_by_zone.len(),
        item_loot_rows.len(),
        drops_by_item.len(),
    );

    Ok(LootFamilyRows {
        pickpocket_rows,
        skinning_rows,
        gameobject_loot_rows,
        fishing_rows,
        item_loot_rows,
        item_disenchant,
        disenchant_loot,
    })
}

fn item_loads(items: ItemRows) -> Vec<TableLoad> {
    let load = |table, rows| TableLoad::new(lyracore_package_delta::ITEM_FAMILY, table, rows);
    vec![
        load("game_item_template", items.templates),
        load("game_item_wrapper", items.wrappers),
        load("game_item_query", items.queries),
        load("game_item_set_item", items.set_items),
        load("game_creature_loot", items.loot),
        load("game_npc_vendor", items.vendors),
    ]
}

/// vmangos `ObjectMgr::LoadPageTexts`: every page, with a next page that closes a loop cut to 0.
/// A next page the source lacks stays; the Module answers it with the missing-page text.
fn page_text_load(dump: &impl TableRows) -> Result<TableLoad> {
    let mut pages = std::collections::BTreeMap::new();
    for row in dump.rows("page_text")?.iter() {
        let page_id: u32 = row.number("entry")?;
        if page_id != 0 {
            pages.insert(
                page_id,
                (
                    row.text("text")?.to_owned(),
                    row.number::<u32>("next_page")?,
                ),
            );
        }
    }
    let page_ids: Vec<u32> = pages.keys().copied().collect();
    for page_id in page_ids {
        let mut visited = std::collections::BTreeSet::new();
        let mut at = page_id;
        while let Some(&(_, next_page)) = pages.get(&at) {
            if next_page == 0 {
                break;
            }
            visited.insert(at);
            if visited.contains(&next_page) {
                if let Some(page) = pages.get_mut(&at) {
                    page.1 = 0;
                }
                break;
            }
            at = next_page;
        }
    }
    Ok(TableLoad::new(
        lyracore_package_delta::ITEM_FAMILY,
        "game_page_text",
        pages
            .into_iter()
            .map(|(page_id, (text, next_page))| {
                Row::new()
                    .with("page_id", page_id)
                    .with("text", text)
                    .with("next_page", next_page)
            })
            .collect(),
    ))
}

fn loot_loads(loot: LootFamilyRows) -> Vec<TableLoad> {
    let load = |table, rows| TableLoad::new(lyracore_package_delta::LOOT_FAMILY, table, rows);
    vec![
        load("game_pickpocket_loot", loot.pickpocket_rows),
        load("game_skinning_loot", loot.skinning_rows),
        load("game_gameobject_loot", loot.gameobject_loot_rows),
        load("game_fishing_loot", loot.fishing_rows),
        load("game_item_loot", loot.item_loot_rows),
        load("game_item_disenchant", loot.item_disenchant),
        load("game_disenchant_loot", loot.disenchant_loot),
    ]
}

fn gossip_loads(gossip: GossipEtl) -> Vec<TableLoad> {
    let load = |table, rows| TableLoad::new(lyracore_package_delta::GOSSIP_FAMILY, table, rows);
    vec![
        load("game_gossip_condition", gossip.condition_rows),
        load("game_gossip_menu", gossip.menu_rows),
        load("game_gossip_greeting", gossip.greeting_rows),
        load("game_npc_text", gossip.npc_text_rows),
        load("game_npc_text_slot", gossip.npc_text_slot_rows),
        load("game_gossip_option", gossip.option_rows),
        load("game_gossip_menu_profile", gossip.profile_rows),
        load(
            "game_gossip_menu_profile_greeting",
            gossip.profile_greeting_rows,
        ),
        load(
            "game_gossip_menu_profile_option",
            gossip.profile_option_rows,
        ),
        load("game_point_of_interest", gossip.point_of_interest_rows),
    ]
}

fn gameobject_loads(templates: GameobjectTemplateRows) -> Vec<TableLoad> {
    let load = |table, rows| TableLoad::new(lyracore_package_delta::GAMEOBJECT_FAMILY, table, rows);
    vec![
        load("game_gameobject_template", templates.templates),
        load("game_gameobject_query", templates.queries),
        load("game_gameobject_visibility", templates.visibility),
        load("game_gameobject_trap", templates.traps),
        load("game_meeting_stone", templates.meeting_stones),
        load("game_gameobject_capture_point", templates.capture_points),
        load("game_gameobject_ritual", templates.rituals),
        load("game_gameobject_script_start", templates.script_starts),
    ]
}

fn quest_loads(quests: QuestEtl, mail_loot: Vec<Row>) -> Vec<TableLoad> {
    let load = |table, rows| TableLoad::new(lyracore_package_delta::QUEST_FAMILY, table, rows);
    vec![
        load("game_quest_template", quests.templates),
        load("game_quest_text", quests.texts),
        load("game_quest_presentation", quests.presentation),
        load("game_quest_flags", quests.flags),
        load("game_quest_emote", quests.emotes),
        load("game_quest_greeting", quests.greetings),
        load("game_quest_objective", quests.objectives),
        load("game_quest_source_requirement", quests.source_requirements),
        load("game_quest_cast_objective", quests.cast_objectives),
        load("game_quest_reward_item", quests.reward_items),
        load("game_quest_reward_choice", quests.reward_choices),
        load("game_quest_availability", quests.availability),
        load("game_quest_prerequisite", quests.prerequisites),
        load("game_quest_acceptance", quests.acceptance),
        load("game_quest_no_spillover", quests.no_spillover),
        load("game_creature_quest", quests.relations),
        load("game_gameobject_quest", quests.go_relations),
        load("game_quest_reward_mail", quests.reward_mail),
        load("game_mail_loot", mail_loot),
    ]
}

pub(crate) fn globals_loads(
    dump: &(impl TableRows + ?Sized),
    client: Option<&str>,
) -> Result<Vec<TableLoad>> {
    let mut loads = Vec::from(build_stats(dump)?);
    loads.extend([
        build_crit_per_agility(dump)?,
        build_dodge_per_agility(dump)?,
        locales::load(dump, client)?,
        build_start_position(dump)?,
        build_graveyard_zone(dump)?,
        build_createinfo_spell(dump)?,
        build_createinfo_action(dump)?,
        build_createinfo_item(dump)?,
        build_areatrigger_teleport(dump)?,
        build_areatrigger_locales(dump)?,
        build_tavern_area_trigger(dump)?,
        build_cinematic_waypoints(dump)?,
        build_onkill_reputation(dump)?,
        build_reputation_reward_rate(dump)?,
        build_reputation_spillover(dump)?,
    ]);
    Ok(loads)
}

fn vmangos_creature_entries(
    dump: &impl TableRows,
    args: &WorldImportArgs,
) -> Result<std::collections::HashSet<u64>> {
    if args
        .world_profile
        .is_some_and(WorldImportProfile::imports_all_templates)
    {
        return dump
            .columns("creature_template", &["entry"])?
            .iter()
            .map(|row| row.number("entry"))
            .collect();
    }
    expand_creature_entries(dump, args, vmangos_creature_seeds(dump, args)?)
}

fn vmangos_creature_seeds(
    dump: &impl TableRows,
    args: &WorldImportArgs,
) -> Result<std::collections::HashSet<u64>> {
    let mut entries = args
        .scope
        .forced_creature_entries
        .iter()
        .copied()
        .collect::<std::collections::HashSet<_>>();
    for row in dump.rows("creature")?.iter() {
        if row.number::<u32>("spawn_flags")? & 2 != 0 || row.number::<u32>("id")? == 0 {
            continue;
        }
        let choices = creature_population::vmangos_entry_choices(row)?;
        if args.scope.contains_map(row.number("map")?)
            && (args.scope.contains(
                row.number("map")?,
                row.number("position_x")?,
                row.number("position_y")?,
                row.number("position_z")?,
            ) || choices.iter().any(|entry| {
                args.scope
                    .forced_creature_entries
                    .contains(&u64::from(*entry))
            }))
        {
            entries.extend(choices.into_iter().map(u64::from));
        }
    }
    Ok(entries)
}

fn expand_creature_entries(
    dump: &impl TableRows,
    args: &WorldImportArgs,
    mut entries: std::collections::HashSet<u64>,
) -> Result<std::collections::HashSet<u64>> {
    entries.extend([416, 1860, 1863, 5676, 5677, 12861]);
    if entries.contains(&11501) {
        entries.insert(14353); // King Gordok summons Mizzle, whose gossip reveals the tribute.
    }
    if args.scope.contains_map(531) {
        entries.extend([15589, 15800, 15802]); // Eye of C’Thun, stomach exit and flesh tentacles.
    }
    if args.scope.contains_map(249) {
        entries.insert(11262); // Onyxian Whelp
    }
    if args.scope.contains_map(409) {
        entries.extend([12018, 11663, 11664]); // Majordomo and his guards.
    }
    // Scripted scenes need their speakers and armies even without local spawn rows.
    if args.scope.contains(0, 1493.53, -3695.01, 80.1347) {
        entries.extend([10936, 10937, 10938, 10939, 10944, 10945, 10946, 10947]);
        entries.extend(10948..=10954);
    }
    if args.scope.contains(1, -8029.301, 1534.612, 2.609) {
        entries.extend([
            15378, 15379, 15380, 15381, 15382, 15414, 15421, 15422, 15423, 15424, 15454,
        ]);
    }
    // Chest scripts summon these creatures without a static placement.
    if args.scope.contains_map(48) {
        entries.insert(12876); // Fathom Stone summons Baron Aquanis.
    }
    if args.scope.contains_map(429) {
        entries.extend([14482, 14483, 14502, 14504, 14506, 6066]);
        entries.insert(14351); // Ogre Tannin Basket summons a Gordok Bushwacker.
        entries.extend([14482, 14483, 14502, 14506]); // Dreadsteed ritual waves and finale.
    }
    if args.scope.contains_map(230) {
        entries.extend([9437, 9438, 9439, 9441, 9442, 9443]); // Dark Keeper Portrait
                                                              // Grimstone, Ring of Law waves and the six possible arena bosses.
        entries.extend([
            10096, 8925, 8926, 8927, 8928, 8933, 8932, 9027, 9028, 9029, 9030, 9031, 9032,
        ]);
    }
    if args.scope.contains_map(1) {
        entries.extend([14460, 14455, 14462, 14458]); // Elemental rifts
    }
    entries.insert(9937); // The summoned Common Kitten needs its spawn and sight events.
    entries.insert(2433); // Helcular’s Grave.
    entries.insert(634); // Defias Gunpowder summons an Overseer.
    entries.extend([10441, 10461, 10536, 11876]); // Supply Crates and Hand of Iruxos
    entries.extend([11380, 11382, 14988, 15117]); // Mandokir, Ohgan, Jin’do and Chained Spirits.
    entries.extend([
        15209, 15211, 15212, 15307, 15206, 15207, 15208, 15220, 15203, 15204, 15205, 15305,
    ]); // Silithus Wind Stones
    entries.extend([15362, 15084]); // Malfurion and Renataki are summoned.
    entries.extend([10506, 10992, 14515, 15101]); // Kirtonos, Enraged Panther, Arlokk and prowlers
    if args.scope.contains_map(1) {
        entries.insert(4490); // Harpy Foodstuffs, event 747
    }
    if entries.contains(&10926) {
        entries.insert(10936); // Joseph joins Pamela after the Battle of Darrowshire.
    }
    if args.scope.contains_map(230) {
        entries.insert(16052); // Arena Challenge
    }
    entries.insert(14500); // J’eevee is summoned by events 8420 and 8438.
    if args.scope.contains(1, 336.563, -2281.51, 239.371) {
        entries.insert(12319); // Draw Water Sample summons Toxicologists at Dreadmist Peak.
    }
    entries.extend([7276, 7286, 7899, 7901, 7902, 11920, 14748]); // Graves, Landmark, Cask and Picnic Basket
    if entries.contains(&10997) {
        entries.insert(11054);
    } // Willey summons Crimson Riflemen with EventAI.
    eventai::vmangos::include_required_templates(dump, &mut entries)?;
    vmangos_creatures::include_summoned_speakers(&mut entries);
    Ok(entries)
}

fn items_findings(
    dump: &impl TableRows,
    entries: &std::collections::HashSet<u64>,
) -> Result<serde_json::Value> {
    use std::collections::{BTreeMap, BTreeSet};
    let forbidden = forbidden_items(dump)?;
    let templates = dump.columns("creature_template", &["entry", "vendor_id"])?;
    let mut template_users: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for row in templates.iter() {
        let entry: u64 = row.number("entry")?;
        let vendor: u64 = row.number("vendor_id")?;
        if entries.contains(&entry) && vendor != 0 {
            template_users.entry(vendor).or_default().push(entry);
        }
    }
    let mut findings: BTreeMap<&str, BTreeSet<(u64, u64)>> = BTreeMap::new();
    let mut conditions = None;
    for table in ["npc_vendor", "npc_vendor_template"] {
        for row in dump.rows(table)?.iter() {
            let entry: u64 = row.number("entry")?;
            let item: u64 = row.number("item")?;
            let condition: u32 = row.number("condition_id")?;
            if forbidden.contains(&item) || item == 0 || condition == 0 {
                continue;
            }
            let users = if table == "npc_vendor" {
                if entries.contains(&entry) {
                    vec![entry]
                } else {
                    Vec::new()
                }
            } else {
                template_users.get(&entry).cloned().unwrap_or_default()
            };
            let conditions = match &mut conditions {
                Some(conditions) => conditions,
                unread @ None => unread.insert(conditions::read(dump)?),
            };
            // The offer stays hidden and unsold whenever its condition cannot be answered.
            if conditions::unavailable(condition, conditions).is_some() {
                findings
                    .entry("items.vendor-condition")
                    .or_default()
                    .extend(users.iter().map(|&user| (user, item)));
            }
        }
    }
    let mut findings = findings.into_iter().filter(|(_, keys)| !keys.is_empty()).map(|(code, keys)| serde_json::json!({"code": code, "classification": "unsupported", "occurrences": keys.len(), "source_keys": keys})).collect::<Vec<_>>();
    findings.extend(loot_findings(
        dump,
        &["creature_loot_template", "reference_loot_template"],
    )?);
    Ok(
        serde_json::json!({"format_version": 1, "source": "vmangos", "family": "items", "patch": crate::source_selection::PATCH, "client_build": crate::source_selection::CLIENT_BUILD, "findings": findings}),
    )
}

// An item can name several alternative creatures, including both live and dead targets.
// Check against the source templates, not just placements retained by this world profile.
fn item_required_targets(
    dump: &impl TableRows,
    items: &std::collections::HashSet<u64>,
) -> Result<TableLoad> {
    let creatures = dump
        .columns("creature_template", &["entry"])?
        .iter()
        .map(|row| row.number::<u32>("entry"))
        .collect::<Result<std::collections::HashSet<_>>>()?;
    let mut rows = Vec::new();
    for row in dump.rows("item_required_target")?.iter() {
        let entry = row.number::<u32>("entry")?;
        let target = row.number::<u32>("target_entry")?;
        let dead = match row.number::<u32>("type")? {
            1 => false,
            2 => true,
            _ => continue,
        };
        if !items.contains(&u64::from(entry)) || target == 0 || !creatures.contains(&target) {
            continue;
        }
        rows.push(
            Row::new()
                .with("id", rows.len() as u32 + 1)
                .with("item_entry", entry)
                .with("creature_entry", target)
                .with("dead", dead),
        );
    }
    Ok(TableLoad::new(
        lyracore_package_delta::ITEM_FAMILY,
        "game_item_required_target",
        rows,
    ))
}

fn auction_bot_stock(dump: &impl TableRows) -> Result<TableLoad> {
    let mut rows = Vec::new();
    for row in dump
        .columns("auctionhousebot", &["item", "stack", "bid", "buyout"])?
        .iter()
    {
        rows.push(
            Row::new()
                .with("id", u32::try_from(rows.len() + 1)?)
                .with("item", row.number::<u32>("item")?)
                .with("stack", row.number::<u32>("stack")?)
                .with("bid", row.number::<u32>("bid")?)
                .with("buyout", row.number::<u32>("buyout")?),
        );
    }
    Ok(TableLoad::new(
        lyracore_package_delta::ITEM_FAMILY,
        "game_auction_house_bot",
        rows,
    ))
}

fn vmangos_items_plan(dump: &impl TableRows, args: &WorldImportArgs) -> Result<DumpPlan> {
    let entries = vmangos_creature_entries(dump, args)?;
    let mut loot_ids = HashMap::new();
    for row in dump
        .columns("creature_template", &["entry", "loot_id"])?
        .iter()
    {
        let entry = row.number::<u64>("entry")?;
        let loot = row.number::<u64>("loot_id")?;
        if entries.contains(&entry) && loot != 0 {
            loot_ids.insert(entry, loot);
        }
    }
    let spells = dump
        .columns("spell_template", &["entry"])?
        .iter()
        .map(|row| row.number::<u64>("entry"))
        .collect::<Result<std::collections::HashSet<_>>>()?;
    let items = build_items_and_loot_with_spells(
        dump,
        &loot_ids,
        &entries,
        &Default::default(),
        &Default::default(),
        Some(&spells),
    )?;
    let weights = item_property::pool_weights(dump, args.dbc.as_deref())?;
    let template_count = (items.templates.len() + items.queries.len()) as u64;
    let wrapper_count = items.wrappers.len() as u64;
    let set_item_count = items.set_items.len() as u64;
    let replacement = items.replacement.clone();
    let mut loads = item_loads(items);
    let stock = auction_bot_stock(dump)?;
    let stock_count = stock.rows.len() as u64;
    loads.push(stock);
    let targets = item_required_targets(dump, &replacement.entries)?;
    let target_count = targets.rows.len() as u64;
    loads.push(targets);
    let weight_count = weights.as_ref().map_or(0, |load| load.rows.len() as u64);
    loads.extend(weights);
    let pages = page_text_load(dump)?;
    let page_count = pages.rows.len() as u64;
    loads.push(pages);
    Ok(DumpPlan {
        loads,
        stamps: vec![(
            lyracore_package_delta::ITEM_FAMILY,
            template_count
                + stock_count
                + wrapper_count
                + set_item_count
                + weight_count
                + page_count
                + target_count,
        )],
        item_replacement: Some(replacement),
        world_source_manifest: Some(serde_json::to_string_pretty(&items_findings(
            dump, &entries,
        )?)?),
        ..Default::default()
    })
}

fn vmangos_loot_plan(dump: &impl TableRows, args: &WorldImportArgs) -> Result<DumpPlan> {
    let entries = vmangos_creature_entries(dump, args)?;
    let mut pickpocket = HashMap::new();
    let mut skinning = HashMap::new();
    for row in dump
        .columns(
            "creature_template",
            &["entry", "pickpocket_loot_id", "skinning_loot_id"],
        )?
        .iter()
    {
        let entry = row.number("entry")?;
        if entries.contains(&entry) {
            for (column, ids) in [
                ("pickpocket_loot_id", &mut pickpocket),
                ("skinning_loot_id", &mut skinning),
            ] {
                let id = row.number::<u64>(column)?;
                if id != 0 {
                    ids.insert(entry, id);
                }
            }
        }
    }
    let mut object_loot_ids = Vec::new();
    for row in dump
        .columns("gameobject_template", &["type", "data1"])?
        .iter()
    {
        if matches!(row.number::<u32>("type")?, 3 | 25) {
            let id = row.number::<u32>("data1")?;
            if id != 0 {
                object_loot_ids.push(id);
            }
        }
    }
    let loads = loot_loads(build_loot_family_rows(
        dump,
        &pickpocket,
        &skinning,
        &object_loot_ids,
    )?);
    Ok(DumpPlan {
        stamps: vec![(
            lyracore_package_delta::LOOT_FAMILY,
            crate::load::row_count(&loads),
        )],
        loads,
        world_source_manifest: Some(serde_json::to_string_pretty(
            &serde_json::json!({"format_version":1,"source":"vmangos","family":"loot","patch":crate::source_selection::PATCH,"client_build":crate::source_selection::CLIENT_BUILD,"findings":loot_findings(dump, &["creature_loot_template", "reference_loot_template", "pickpocketing_loot_template", "skinning_loot_template", "gameobject_loot_template", "fishing_loot_template", "item_loot_template", "disenchant_loot_template", "mail_loot_template"])?}),
        )?),
        ..Default::default()
    })
}

/// `loot.condition` counts the rows whose condition the Module can never answer, which never drop.
fn loot_findings(dump: &impl TableRows, tables: &[&str]) -> Result<Vec<serde_json::Value>> {
    let forbidden = forbidden_items(dump)?;
    let mut conditions = None;
    let mut findings = Vec::new();
    for &table in tables {
        let rows = dump.rows(table)?;
        let mut unavailable = 0;
        for row in rows.iter() {
            let minimum = row.number::<i64>("mincountOrRef")?;
            if minimum >= 0 && forbidden.contains(&row.number::<u64>("item")?) {
                continue;
            }
            let condition = row.number::<u32>("condition_id")?;
            if condition != 0 {
                let conditions = match &mut conditions {
                    Some(conditions) => conditions,
                    unread @ None => unread.insert(conditions::read(dump)?),
                };
                unavailable +=
                    usize::from(conditions::unavailable(condition, conditions).is_some());
            }
        }
        if unavailable != 0 {
            findings.push(serde_json::json!({"code":"loot.condition","classification":"unsupported","table":table,"occurrences":unavailable}));
        }
    }
    Ok(findings)
}

fn transport_load(dump: &impl TableRows, client: Option<&str>) -> Result<Option<TableLoad>> {
    let Some(client) = client else {
        return Ok(None);
    };
    let mut chain = dbc::open_chain(std::path::Path::new(client))?;
    let paths = dbc::read_table(&mut chain)?;
    let nodes = dbc::read_table(&mut chain)?;
    let catalogue = crate::transport::catalogue(
        Some(std::path::Path::new(client)),
        lyracore_package_delta::GAMEOBJECT_FAMILY,
        &paths,
        &nodes,
        dump,
    )?;
    for warning in catalogue.warnings {
        eprintln!("{warning}");
    }
    Ok(Some(catalogue.load))
}

fn gameobject_requirements(
    dump: &impl TableRows,
    placements: &[GoPlacement],
    pools: &gameobject_pools::GameobjectPools,
) -> Result<TableLoad> {
    let object_guid = |id| {
        if pools.owns(id) {
            gameobject_pools::point_guid(id)
        } else {
            go_guid(id)
        }
    };
    let mut requirements = Vec::new();
    let mut creatures = HashMap::new();
    for row in dump.rows("gameobject_requirement")?.iter() {
        let guid = row.number::<u32>("guid")?;
        if !placements.iter().any(|p| p.db_guid == guid) {
            continue;
        }
        let required = row.number::<u32>("reqGuid")?;
        match row.number::<u8>("reqType")? {
            0 => {
                creatures.insert(required, None);
                requirements.push((object_guid(guid), required, true));
            }
            1 => requirements.push((object_guid(guid), required, false)),
            kind => bail!("gameobject_requirement {guid}: unknown requirement {kind}"),
        }
    }
    // A creature's packed guid includes its entry. Resolve only referenced placements.
    if !creatures.is_empty() {
        for row in dump.columns("creature", &["guid", "id"])?.iter() {
            let id = row.number::<u32>("guid")?;
            if let Some(slot) = creatures.get_mut(&id) {
                *slot = Some(packed_creature_spawn_guid(row.number("id")?, id));
            }
        }
    }
    let rows = requirements
        .into_iter()
        .filter_map(|(guid, required, creature)| {
            let target = if creature {
                creatures[&required]?
            } else {
                object_guid(required)
            };
            Some(
                Row::new()
                    .with("go_guid", guid)
                    .with("required_guid", target),
            )
        })
        .collect();
    Ok(TableLoad::new(
        lyracore_package_delta::GAMEOBJECT_FAMILY,
        "game_gameobject_requirement",
        rows,
    ))
}

fn vmangos_gameobjects_plan(dump: &impl TableRows, args: &WorldImportArgs) -> Result<DumpPlan> {
    let spawns = collect_gameobject_spawns(dump, &args.scope)?;
    let pools = gameobject_pools::collect(dump, &spawns.placements)?;
    let templates = gameobject_template_rows(dump, &spawns, &Default::default())?;
    let mut loads = gameobject_loads(templates);
    loads.push(gameobject_requirements(dump, &spawns.placements, &pools)?);
    // A pooled placement spawns under its pool point's guid; the World Source pools no such spawn.
    loads.push(TableLoad::new(
        lyracore_package_delta::GAMEOBJECT_FAMILY,
        "game_gameobject_summoned_spawn",
        spawns
            .placements
            .iter()
            .filter(|placement| {
                (placement.summoned_only || placement.load_only) && !pools.owns(placement.db_guid)
            })
            .map(|placement| {
                Row::new()
                    .with("guid", go_guid(placement.db_guid))
                    // LoadFromDB(force) bypasses DISABLED, not a negative timer.
                    // The placement retains DISABLED in spawn_flags for both cases.
                    .with("load_only", placement.load_only && !placement.summoned_only)
            })
            .collect(),
    ));
    loads.push(TableLoad::new(
        lyracore_package_delta::GAMEOBJECT_FAMILY,
        "game_gameobject_sight",
        spawns
            .placements
            .iter()
            .filter(|p| p.visibility_yd > 0.0)
            .map(|p| {
                let spawn_guid = if pools.owns(p.db_guid) {
                    gameobject_pools::point_guid(p.db_guid)
                } else {
                    go_guid(p.db_guid)
                };
                Row::new()
                    .with("go_guid", spawn_guid)
                    .with("map_id", p.map)
                    .with("distance_yd", p.visibility_yd)
            })
            .collect(),
    ));
    loads.extend(pools.loads());
    loads.extend(transport_load(dump, args.dbc.as_deref())?);
    // The first batch clears the old objects, so it goes even when every placement is pooled.
    let placements = TableLoad::new(
        lyracore_package_delta::GAMEOBJECT_FAMILY,
        "game_gameobject",
        spawns
            .placements
            .iter()
            .filter(|placement| !pools.owns(placement.db_guid))
            .map(GoPlacement::load_row)
            .collect(),
    )
    .at_most(PLACEMENTS_PER_CALL);
    let count = crate::load::row_count(&loads) + placements.rows.len() as u64;
    Ok(DumpPlan {
        loads,
        placements: Some(placements),
        pool_roll_batches: pools.roll_batches,
        stamps: vec![(lyracore_package_delta::GAMEOBJECT_FAMILY, count)],
        world_source_manifest: Some(serde_json::to_string_pretty(&gameobject_findings(
            dump, args,
        )?)?),
        ..Default::default()
    })
}

fn gameobject_callback(entry: u32, script: &str) -> bool {
    let expected = match entry {
        1728 => "go_dusty_rug",
        1767 => "go_helcular_s_grave",
        164819 => "go_dark_keeper_portrait",
        175226 | 175227 | 175230 | 175233 | 176190 | 176191 | 176196..=176198 => "go_beached_quest",
        175245 => "go_father_flame",
        175357 => "go_gauntlet_gate",
        175584 => "go_urok_challenge",
        176346 | 176349..=176353 => "go_stratholme_postbox",
        176951..=176957 => "go_rune_MC",
        177526 => "go_darrowshire_trigger",
        177668 => "go_mark_of_detonation",
        177746 => "go_ghost_magnet",
        177807 => "go_oeuf_raz",
        178206 => "go_foulweald_totem_mound",
        179485 => "go_broken_trap",
        179512 => "go_fixed_trap",
        179701 => "go_pedestal_of_immol_thar",
        181356 => "go_sapphiron_birth",
        _ if lyracore_shared::battleground::alterac_beacon(entry).is_some() => "go_av_beacon",
        _ => return false,
    };
    expected == script
}

fn gameobject_findings(dump: &impl TableRows, args: &WorldImportArgs) -> Result<serde_json::Value> {
    let mut counts: std::collections::BTreeMap<&str, usize> = Default::default();
    let mut add = |code, present: bool| {
        if present {
            *counts.entry(code).or_default() += 1;
        }
    };
    for row in dump.rows("gameobject")?.iter() {
        if !args.scope.contains(
            row.number("map")?,
            row.number("position_x")?,
            row.number("position_y")?,
            row.number("position_z")?,
        ) {
            continue;
        }
        let flags = row.number::<u32>("spawn_flags")?;
        if flags & 2 != 0 {
            continue;
        }
        add("gameobjects.spawn-flags", flags & !0xf != 0);
    }
    for row in dump.rows("gameobject_template")?.iter() {
        let script = row.text("script_name")?;
        if gameobject_callback(row.number("entry")?, script) {
            continue;
        }
        add(
            "gameobjects.script",
            !matches!(
                script,
                "" | "go_warpwood_pod"
                    | "go_unforged_seal"
                    | "go_forged_seal"
                    | "go_putrid_shroom"
                    | "go_containment_coffer"
                    | "go_firework_rocket"
                    | "go_lunar_festival_firecracker"
                    | "go_bay_of_storms"
                    | "go_bells"
                    | "go_darkmoon_faire_music"
                    | "go_transpolyporter"
                    | "go_arathi_cannon_fire"
                    | "scourge_invasion_go_necropolis"
                    | "scourge_invasion_go_circle"
                    | "go_bar_ale_mug"
                    | "go_elemental_invasion_rift_fire"
                    | "go_elemental_invasion_rift_air"
                    | "go_elemental_invasion_rift_earth"
                    | "go_elemental_invasion_rift_water"
                    | "go_cheer_speaker"
                    | "go_supply_crate"
                    | "go_sandworm_base"
                    | "go_shadowforge_brazier"
                    | "go_relic_coffer_door"
                    | "go_panther_cage"
                    | "go_troll_cage"
                    | "go_fire_of_akumai"
                    | "go_wind_stone"
                    | "go_stone_of_binding"
                    | "go_gong"
                    | "go_gong_of_bethekk"
                    | "go_scarlet_cannon"
                    | "go_brazier_herald"
                    | "go_viewing_room_door"
                    | "go_anub_door"
                    | "go_gnomeface_button"
                    | "go_keystone_chamber"
                    | "go_herod_lever"
                    | "go_defias_cannon"
                    | "go_defias_gunpowder"
                    | "go_door_lever_dm"
                    | "go_shallow_grave"
                    | "go_inconspicuous_landmark"
                    | "go_lards_picnic_basket"
                    | "go_resonite_cask"
                    | "go_hand_of_iruxos_crystal"
                    | "go_field_repair_bot_74A"
                    | "go_book_celebras"
                    | "go_table_theka"
                    | "go_silithyste"
            ),
        );
    }
    let findings = counts.into_iter().map(|(code, occurrences)| serde_json::json!({"code":code,"classification":"unsupported","occurrences":occurrences})).collect::<Vec<_>>();
    Ok(
        serde_json::json!({"format_version":1,"source":"vmangos","family":"gameobjects","patch":crate::source_selection::PATCH,"client_build":crate::source_selection::CLIENT_BUILD,"findings":findings}),
    )
}

fn vmangos_creature_ai(
    dump: &impl TableRows,
    args: &WorldImportArgs,
) -> Result<(eventai::EventAiPlan, serde_json::Value)> {
    let mut source = eventai::vmangos::Source::read(dump)?;
    if let Some(client) = args.dbc.as_deref() {
        source.validate_displays(&dbc::load_display_scales(client)?);
    }
    let templates = dump
        .columns("creature_template", &["entry"])?
        .iter()
        .map(|row| row.number::<u64>("entry"))
        .collect::<Result<std::collections::HashSet<_>>>()?;
    let mut seeds = if args
        .world_profile
        .is_some_and(|profile| profile.name() == "full-world")
    {
        std::collections::HashSet::new()
    } else {
        vmangos_creature_seeds(dump, args)?
    };
    let mut entries = if args
        .world_profile
        .is_some_and(WorldImportProfile::imports_all_templates)
    {
        templates.clone()
    } else {
        expand_creature_entries(dump, args, seeds.clone())?
    };
    let mut world = script_world(dump, args, &entries)?;
    if !world.object_events.events.is_empty() {
        // The template catalogue also holds display-only entries and dependencies
        // of raw commands that may be refused. They are not EventAI starters.
        seeds.extend(world.creature_spawns.values().copied().map(u64::from));
        eventai::vmangos::include_native_summons(&mut seeds);
        vmangos_creatures::include_summoned_speakers(&mut seeds);
        world
            .object_events
            .actors
            .extend(seeds.into_iter().filter_map(|id| u32::try_from(id).ok()));
    }
    entries.extend(world.creature_spawns.values().copied().map(u64::from));
    source.set_script_world(dump, world)?;
    let (eventai, manifest) = loop {
        let (plan, manifest) = source.assemble(&entries, &templates);
        if plan
            .forced_template_entries
            .iter()
            .filter(|entry| entries.insert(**entry))
            .count()
            == 0
        {
            break (plan, manifest);
        }
    };
    Ok((eventai, manifest))
}

fn creature_spell_roots(
    dump: &impl TableRows,
) -> Result<std::collections::BTreeSet<(ScriptTable, u32)>> {
    let mut roots = std::collections::BTreeSet::new();
    for list in dump.rows("creature_spells")?.iter() {
        for slot in 1..=lyracore_shared::creature_spell_list::SLOTS_PER_LIST {
            let id = list.number::<u32>(&format!("scriptId_{slot}"))?;
            if id != 0 && list.number::<u32>(&format!("spellId_{slot}"))? != 0 {
                roots.insert((ScriptTable::CreatureSpell, id));
            }
        }
    }
    Ok(roots)
}

/// The spawns, GameObject templates and starting rows this import holds for its scripts.
fn script_world(
    dump: &impl TableRows,
    args: &WorldImportArgs,
    entries: &std::collections::HashSet<u64>,
) -> Result<eventai::vmangos::ScriptWorld> {
    let quests = vmangos_quests::script_roots(dump, args)?;
    let mut roots = quests
        .creature
        .union(&quests.gameobject)
        .copied()
        .collect::<std::collections::BTreeSet<_>>();
    let gossip = vmangos_gossip::script_roots(dump, entries)?;
    roots.extend(gossip.roots());
    // Full profiles share script definitions. Resolve references against their
    // common catalogue even when only one partition owns the actual placement.
    let catalogue;
    let scope = match args.world_profile {
        Some(profile) if profile.imports_all_templates() => {
            catalogue = WorldImportScope::quest_catalogue(profile)?;
            &catalogue
        }
        _ => &args.scope,
    };
    let loads = creature_population::script_loads(dump)?;
    let mut creature_spawns = std::collections::BTreeMap::new();
    for row in dump.rows("creature")?.iter() {
        let entry = row.number::<u32>("id")?;
        if entry != 0
            && (row.number::<u32>("spawn_flags")? & 2 == 0
                || loads.contains(&row.number::<u64>("guid")?))
            && creature_row_kept_in_scope(
                scope,
                row.number("map")?,
                row.number("position_x")?,
                row.number("position_y")?,
                row.number("position_z")?,
                u64::from(entry),
            )
        {
            creature_spawns.insert(row.number("guid")?, entry);
        }
    }
    let gameobjects = collect_gameobject_spawns(dump, scope)?;
    let pools = gameobject_pools::collect(dump, &gameobjects.placements)?;
    // Pool members have no permanent object. Resolve their point at execution.
    let placed: Vec<&GoPlacement> = gameobjects
        .placements
        .iter()
        .filter(|placement| !pools.owns(placement.db_guid))
        .collect();
    let of_type = |placement: &GoPlacement, types: &[u8]| {
        gameobjects
            .go_meta
            .get(&placement.entry)
            .is_some_and(|meta| types.contains(&meta.stored_type))
    };
    roots.extend(movement_script_roots(dump)?);
    roots.extend(creature_spell_roots(dump)?);
    roots.extend(gameobject_script_roots(dump, &gameobjects)?);
    let full_world = args
        .world_profile
        .is_some_and(|profile| profile.name() == "full-world");
    let object_events = object_event_roots(&gameobjects, full_world, &mut roots);
    for row in dump.columns("areatrigger_template", &["script_id"])?.iter() {
        let id = row.number::<u32>("script_id")?;
        if id != 0 {
            roots.insert((ScriptTable::AreaTrigger, id));
        }
    }
    Ok(eventai::vmangos::ScriptWorld {
        quests,
        gossip,
        roots,
        object_events,
        creature_spawns,
        fishing_holes: gameobjects
            .placements
            .iter()
            .filter(|p| of_type(p, &[GO_FISHINGHOLE]))
            .map(|p| p.db_guid)
            .collect(),
        pooled_gameobjects: gameobjects
            .placements
            .iter()
            .filter(|p| pools.owns(p.db_guid) && !of_type(p, &[GO_DOOR, 17]))
            .map(|p| (p.db_guid, gameobject_pools::point_guid(p.db_guid)))
            .collect(),
        summoned_gameobjects: placed
            .iter()
            .copied()
            .filter(|placement| placement.summoned_only && !of_type(placement, &[GO_DOOR, 17]))
            .map(|placement| placement.db_guid)
            .collect(),
        gameobject_spawns: placed
            .iter()
            .filter_map(|p| Some((p.db_guid, u32::try_from(p.entry).ok()?)))
            .collect(),
        // Activate and reset may resolve a summoned object by template
        // even when no permanent placement uses that template.
        object_types: gameobjects
            .go_meta
            .iter()
            .filter_map(|(entry, meta)| {
                Some((
                    u32::try_from(*entry).ok()?,
                    (meta.stored_type, meta.trap_spell_id),
                ))
            })
            .collect(),
        doors: placed
            .iter()
            .copied()
            .filter(|placement| of_type(placement, &[GO_DOOR]))
            .map(|placement| placement.db_guid)
            .collect(),
        // Command 76 can create a template with no permanent placement.
        gameobject_templates: gameobjects
            .go_meta
            .keys()
            .filter_map(|entry| u32::try_from(*entry).ok())
            .collect(),
    })
}

/// Command 60 can select any of the three waypoint stores, including another spawn's path.
fn movement_script_roots(dump: &impl TableRows) -> Result<Vec<(ScriptTable, u32)>> {
    let mut roots = Vec::new();
    for table in [
        "creature_movement",
        "creature_movement_template",
        "creature_movement_special",
    ] {
        for row in dump.columns(table, &["script_id"])?.iter() {
            let script = row.number::<u32>("script_id")?;
            if script != 0 {
                roots.push((ScriptTable::CreatureMovement, script));
            }
        }
    }
    Ok(roots)
}

/// Pool selection determines which placement is live, but any member can run its script.
fn gameobject_script_roots(
    dump: &impl TableRows,
    gameobjects: &GameobjectSpawns,
) -> Result<Vec<(ScriptTable, u32)>> {
    let scripted_spawns = dump
        .columns("gameobject_scripts", &["id"])?
        .iter()
        .map(|row| row.number::<u32>("id"))
        .collect::<Result<std::collections::BTreeSet<_>>>()?;
    Ok(gameobjects
        .placements
        .iter()
        .filter(|placement| scripted_spawns.contains(&placement.db_guid))
        .map(|placement| (ScriptTable::GameObject, placement.db_guid))
        .collect())
}

/// Event scripts referenced by object templates in scope, including capture points.
fn object_event_roots(
    gameobjects: &GameobjectSpawns,
    full_world: bool,
    roots: &mut std::collections::BTreeSet<(ScriptTable, u32)>,
) -> eventai::vmangos::ObjectEvents {
    let mut catalogue = eventai::vmangos::ObjectEvents::default();
    for (&entry, meta) in &gameobjects.go_meta {
        let events = std::iter::once(meta.script_start.event_id)
            .chain(meta.capture_events.into_iter().flatten())
            .filter(|event| *event != 0);
        // Full World can also create objects through native scripts.
        if full_world {
            roots.extend(events.map(|event| (ScriptTable::Event, event)));
            continue;
        }
        let Ok(id) = u32::try_from(entry) else {
            continue;
        };
        for event in events {
            catalogue.events.entry(id).or_default().insert(event);
        }
        let use_spells = [
            meta.trap_spell_id,
            meta.script_start.goober_spell,
            if meta.stored_type == GO_SPELLCASTER {
                meta.data0
            } else {
                0
            },
        ];
        for spell in use_spells
            .into_iter()
            .chain(
                meta.ritual
                    .iter()
                    .flat_map(|r| [r.spell_id, r.anim_spell_id]),
            )
            .filter(|spell| *spell != 0)
        {
            catalogue.casts.entry(id).or_default().insert(spell);
        }
        if gameobjects.used_go.contains(&entry)
            && (catalogue.events.contains_key(&id) || catalogue.casts.contains_key(&id))
        {
            catalogue.placed.insert(id);
        }
    }
    catalogue
}

fn vmangos_eventai_plan(dump: &impl TableRows, args: &WorldImportArgs) -> Result<DumpPlan> {
    let (mut eventai, manifest) = vmangos_creature_ai(dump, args)?;
    let requirements = vmangos_quests::event_requirement_rows(dump, args)?;
    let stamp = eventai.row_count() + requirements.len() as u64;
    let load =
        |table, rows| TableLoad::new(lyracore_package_delta::CREATURE_AI_FAMILY, table, rows);
    Ok(DumpPlan {
        loads: vec![
            load(
                "game_creature_ai_broadcast_text",
                std::mem::take(&mut eventai.broadcast_rows),
            ),
            load(
                "game_creature_ai_summon",
                std::mem::take(&mut eventai.summon_rows),
            ),
            load("game_quest_event_requirement", requirements),
        ],
        stamps: vec![(lyracore_package_delta::CREATURE_AI_FAMILY, stamp)],
        eventai_definition_count: eventai.definition_count(),
        eventai_instruction_count: eventai.instruction_count(),
        eventai_relay_definition_count: eventai.relay_definition_rows.len() as u64,
        eventai_definition_batches: eventai.definition_batches,
        eventai_relay_definition_batches: eventai.relay_definition_batches,
        world_source_manifest: Some(serde_json::to_string_pretty(&manifest)?),
        ..Default::default()
    })
}

fn build_vmangos_plan(dump: &impl TableRows, args: &WorldImportArgs) -> Result<DumpPlan> {
    if args.family.is_none() {
        combined_vmangos_plan(dump, args)
    } else {
        vmangos_family_plan(dump, args)
    }
}

fn vmangos_family_plan(dump: &impl TableRows, args: &WorldImportArgs) -> Result<DumpPlan> {
    match args.family.as_deref() {
        Some("dbc") => dbc::replacement_plan(dump, args.dbc.as_deref().context("dbc requires --dbc")?),
        Some("spellmeta") => {
            let client = args.dbc.as_deref().context(
                "spellmeta requires --dbc <client Data directory> for Talent.dbc rank links and proc masks",
            )?;
            vmangos_spellmeta::plan_with_client(dump, Some(client))
        }
        Some("spell") => spell::world_plan(dump, args.dbc.as_deref().context("spell requires --dbc")?),
        Some("creatures" | "casts") => vmangos_creatures::plan(dump, args),
        Some("creature-ai") => vmangos_eventai_plan(dump, args),
        Some("items") => vmangos_items_plan(dump, args),
        Some("loot") => vmangos_loot_plan(dump, args),
        Some("gameobjects") => vmangos_gameobjects_plan(dump, args),
        Some(game_events::FAMILY) => game_events::plan(dump, args),
        Some(vmangos_pets::FAMILY) => vmangos_pets::plan(dump),
        Some(battlegrounds::FAMILY) => battlegrounds::plan(dump, args),
        Some("trainers") => trainers::plan(dump, args),
        Some("quests") => vmangos_quests::plan(dump, args),
        Some("gossip") => vmangos_gossip::plan(dump, args),
        Some("globals") => {
            let loads = globals_loads(dump, args.dbc.as_deref())?;
            Ok(DumpPlan {
                stamps: vec![(
                    lyracore_package_delta::GLOBALS_FAMILY,
                    crate::load::row_count(&loads),
                )],
                loads,
                world_source_manifest: Some(serde_json::to_string_pretty(&globals_findings(
                    dump,
                )?)?),
                ..Default::default()
            })
        }
        _ => bail!(
            "vmangos currently supports --family battlegrounds, creatures, casts, creature-ai, dbc, events, globals, items, loot, gameobjects, pets, trainers, quests, gossip, spell or spellmeta"
        ),
    }
}

fn combined_vmangos_plan(source: &impl TableRows, args: &WorldImportArgs) -> Result<DumpPlan> {
    let client = args
        .dbc
        .as_deref()
        .context("a complete world import requires --dbc")?;
    let cached = crate::world_source::CachedSource::new(source);
    let source = &cached;
    let mut combined = spell::world_plan(source, client)?;
    let catalogues = dbc::catalogue_loads(client, source)?;
    combined.stamps.push((
        lyracore_package_delta::DBC_FAMILY,
        crate::load::row_count(&catalogues),
    ));
    combined.loads.extend(catalogues);
    let mut manifests = vec![dbc::findings(source)?];
    if let Some(manifest) = combined.world_source_manifest.take() {
        manifests.push(serde_json::from_str::<serde_json::Value>(&manifest)?);
    }
    for family in FAMILIES {
        let mut selected = args.clone();
        selected.family = Some((*family).into());
        let plan = vmangos_family_plan(source, &selected)?;
        if plan.item_replacement.is_some() {
            combined.item_replacement = plan.item_replacement;
        }
        combined.loads.extend(plan.loads);
        combined.stamps.extend(plan.stamps);
        append_rows(&mut combined.spawns, plan.spawns);
        append_rows(&mut combined.placements, plan.placements);
        combined.pool_roll_batches.extend(plan.pool_roll_batches);
        combined
            .eventai_definition_batches
            .extend(plan.eventai_definition_batches);
        combined
            .eventai_relay_definition_batches
            .extend(plan.eventai_relay_definition_batches);
        combined.eventai_definition_count += plan.eventai_definition_count;
        combined.eventai_relay_definition_count += plan.eventai_relay_definition_count;
        combined.eventai_instruction_count += plan.eventai_instruction_count;
        if let Some(manifest) = plan.world_source_manifest {
            manifests.push(serde_json::from_str::<serde_json::Value>(&manifest)?);
        }
    }
    combined.world_source_manifest = Some(serde_json::to_string_pretty(&manifests)?);
    Ok(combined)
}

/// Adds `from`'s rows to `into`, so two families' spawns load as one table, first batch clearing.
fn append_rows(into: &mut Option<TableLoad>, from: Option<TableLoad>) {
    match (into.as_mut(), from) {
        (Some(load), Some(more)) => load.rows.extend(more.rows),
        (None, more) => *into = more,
        (Some(_), None) => {}
    }
}

pub(crate) fn globals_findings(dump: &impl TableRows) -> Result<serde_json::Value> {
    let mut conditioned = Vec::new();
    let mut conditions = None;
    for row in dump.rows("areatrigger_teleport")?.iter() {
        let condition = row.number::<u32>(at::REQUIRED_CONDITION)?;
        if condition == 0 {
            continue;
        }
        if conditions.is_none() {
            conditions = Some(conditions::read(dump)?);
        }
        if conditions
            .as_ref()
            .is_some_and(|conditions| conditions::unavailable(condition, conditions).is_some())
        {
            conditioned.push(row.number::<u32>(at::ID)?);
        }
    }
    conditioned.sort_unstable();
    Ok(serde_json::json!({
        "format_version": 1,
        "source": "vmangos",
        "family": "globals",
        "patch": crate::source_selection::PATCH,
        "client_build": crate::source_selection::CLIENT_BUILD,
        "findings": [{
            "code": "globals.portal-condition",
            "classification": "unsupported",
            "occurrences": conditioned.len(),
            "source_ids": conditioned,
        }],
    }))
}

pub(crate) fn run(dump_path: &str, args: &WorldImportArgs) -> Result<()> {
    let dump = WorldSource::open(std::path::Path::new(dump_path))?;
    let mut plan = build_vmangos_plan(&dump, args)?;
    for family in companion_families(args) {
        let mut selected = args.clone();
        selected.family = Some((*family).into());
        plan.absorb(vmangos_family_plan(&dump, &selected)?)?;
    }
    emit_plan(&dump, args, &plan)?;
    eprintln!("{}", dump.findings_summary(&args.source_sha));
    Ok(())
}

/// The families an import of one family always writes with it, because their rows name its rows.
fn companion_families(args: &WorldImportArgs) -> &'static [&'static str] {
    match args.family.as_deref() {
        Some("creatures" | "gameobjects") => &[game_events::FAMILY],
        Some("creature-ai") => &["quests", "gossip"],
        _ => &[],
    }
}

/// Whether the import writes the family: the one named, a companion of it, or every family.
fn writes_family(args: &WorldImportArgs, family: &str) -> bool {
    family_active(args, family) || companion_families(args).contains(&family)
}

impl DumpPlan {
    /// Adds a companion family's plan; its loads run before this plan's reducer batches.
    fn absorb(&mut self, companion: DumpPlan) -> Result<()> {
        self.loads.extend(companion.loads);
        self.stamps.extend(companion.stamps);
        let mut manifests = Vec::new();
        for manifest in [
            self.world_source_manifest.take(),
            companion.world_source_manifest,
        ]
        .into_iter()
        .flatten()
        {
            match serde_json::from_str::<serde_json::Value>(&manifest)? {
                serde_json::Value::Array(listed) => manifests.extend(listed),
                manifest => manifests.push(manifest),
            }
        }
        self.world_source_manifest = Some(serde_json::to_string_pretty(&manifests)?);
        Ok(())
    }
}

fn item_replacement_rows<T: serde::de::DeserializeOwned>(
    shard: &Shard,
    query: &str,
) -> Result<Vec<T>> {
    #[derive(serde::Deserialize)]
    struct Rows<T> {
        rows: Vec<T>,
    }
    let output = shard.query_json("items reimport preflight", query)?;
    let mut results: Vec<Rows<T>> =
        serde_json::from_str(&output).context("decode items reimport preflight rows")?;
    ensure!(results.len() == 1, "items reimport expected one SQL result");
    Ok(results.remove(0).rows)
}

/// Refuses Property Pool weights that name a Random Property neither this plan's `dbc` catalogue
/// nor the Shard's stored catalogue holds; only the `dbc` family loads that catalogue.
fn require_weighted_properties(
    loads: &[TableLoad],
    stored: impl FnOnce() -> Result<std::collections::BTreeSet<u32>>,
) -> Result<()> {
    let property_ids = |family: &str, table: &str, column: &str| {
        loads
            .iter()
            .filter(|load| load.family == family && load.table == table)
            .flat_map(|load| &load.rows)
            .filter_map(|row| match row.get(column) {
                Some(Value::Int(id)) => u32::try_from(*id).ok(),
                _ => None,
            })
            .collect::<std::collections::BTreeSet<u32>>()
    };
    let weighted = property_ids(
        lyracore_package_delta::ITEM_FAMILY,
        "game_item_property_weight",
        "property_id",
    );
    if weighted.is_empty() {
        return Ok(());
    }
    let available = if loads
        .iter()
        .any(|load| load.table == "game_item_random_property")
    {
        property_ids(
            lyracore_package_delta::DBC_FAMILY,
            "game_item_random_property",
            "property_id",
        )
    } else {
        stored()?
    };
    let missing: Vec<u32> = weighted.difference(&available).copied().collect();
    ensure!(
        missing.is_empty(),
        "Property Pool weights name Random Properties the Shard does not hold ({missing:?}): run the standalone DBC pass (--dbc <client> --taxi-mounts <dump>) or a full import with the same client first"
    );
    Ok(())
}

/// A loot reimport keeps pickpocket rows that name an Operator template; the importer numbers its
/// rows from 1, so a kept row's id must lie above them, as the Operator Content API assigns it.
fn require_kept_pickpocket_ids_clear(
    loads: &[TableLoad],
    kept: impl FnOnce() -> Result<Vec<u64>>,
) -> Result<()> {
    let Some(imported) = loads
        .iter()
        .find(|load| {
            load.family == lyracore_package_delta::LOOT_FAMILY
                && load.table == "game_pickpocket_loot"
        })
        .map(|load| load.rows.len() as u64)
    else {
        return Ok(());
    };
    let colliding: Vec<u64> = kept()?
        .into_iter()
        .filter(|id| *id != 0 && *id <= imported)
        .collect();
    ensure!(
        colliding.is_empty(),
        "loot reimport: kept pickpocket rows {colliding:?} name an Operator template and collide with the {imported} imported rows; give them ids above {imported} through the Operator Content API first"
    );
    Ok(())
}

/// Requires a cold import; see docs/danger-zones.md#vendor-stock-migration.
fn preflight_item_replacement(args: &WorldImportArgs, items: &ItemReplacement) -> Result<()> {
    let shard = &args.shard;
    let replayed = args
        .packages
        .as_deref()
        .map(|root| package_delta::item_entries_after_replay(&args.scope, root))
        .transpose()?;
    let mut available = items.entries.clone();
    for [entry] in item_replacement_rows::<[u64; 1]>(
        shard,
        &format!(
            "SELECT entry FROM game_item_template WHERE entry >= {OPERATOR_TEMPLATE_ID_FLOOR}"
        ),
    )? {
        if let Some(replayed) = &replayed {
            if u32::try_from(entry).is_ok_and(lyracore_package_delta::ids::is_package_item_id)
                && !replayed.contains(&entry)
            {
                continue;
            }
        }
        available.insert(entry);
    }
    let missing: std::collections::BTreeSet<_> =
        item_replacement_rows::<[u64; 1]>(shard, "SELECT entry FROM game_item_instance")?
            .into_iter()
            .map(|[entry]| entry)
            .filter(|entry| !available.contains(entry))
            .collect();
    ensure!(
        missing.is_empty(),
        "items reimport refuses missing templates for owned Items: {missing:?}"
    );
    for (table, row_count) in [
        ("game_creature_loot", items.loot_row_count),
        ("game_npc_vendor", items.vendor_row_count),
    ] {
        for [id, _, item] in item_replacement_rows::<[u64; 3]>(shard, &format!(
            "SELECT id,creature_entry,item_entry FROM {table} WHERE item_entry >= {OPERATOR_TEMPLATE_ID_FLOOR} OR creature_entry >= {OPERATOR_TEMPLATE_ID_FLOOR}"
        ))? {
            ensure!(available.contains(&item), "items reimport: retained {table} row {id} references missing item template {item}");
            // Source loot and offer IDs are consecutive from one.
            ensure!(id == 0 || id > row_count, "items reimport: retained {table} row {id} collides with an imported row");
        }
    }
    Ok(())
}

/// A `Step` whose load is encoded and probed, so no write starts before every load can.
enum Ready<'a> {
    Load(Vec<crate::load::Batch>),
    Call(&'static str, &'a str),
}

pub(crate) fn emit_plan(
    dump: &impl TableRows,
    args: &WorldImportArgs,
    plan: &DumpPlan,
) -> Result<()> {
    if let Some(profile) = dump.source_profile_report() {
        eprintln!(
            "World Source Profile\n{}",
            serde_json::to_string_pretty(&profile)?
        );
    }
    if let Some(manifest) = &plan.world_source_manifest {
        eprintln!("World Source Compatibility Manifest\n{manifest}");
    }
    if !args.apply {
        println!(
            "-- DRY RUN: {} EventAI definition batch(es) for {} definitions and {} instructions, and {} relay definition batch(es) for {} definitions.\n",
            plan.eventai_definition_batches.len(),
            plan.eventai_definition_count,
            plan.eventai_instruction_count,
            plan.eventai_relay_definition_batches.len(),
            plan.eventai_relay_definition_count,
        );
        for load in plan
            .loads
            .iter()
            .chain(&plan.placements)
            .chain(&plan.spawns)
        {
            println!("{}\n", load.dry_run_line());
        }
        if family_active(args, "creature-ai") {
            println!(
                "-- load native EventAI definitions via reducer: batch 0 replaces the family, and later batches append.\n  e.g. spacetime call -s {} {} import_creature_ai_definitions '<batch>'\n  (sample definition: {})",
                args.shard.server,
                args.shard.db,
                plan.eventai_definition_batches
.first()
.and_then(|batch| batch.lines().next())
.unwrap_or("")
            );
            println!(
                "-- load the typed EventAI relay catalogue atomically through the reducer.\n  e.g. spacetime call -s {} {} import_creature_ai_relay_definitions '<catalogue>'",
                args.shard.server,
                args.shard.db,
            );
        }
        run_package_stages(args, plan)?;
        return Ok(());
    }

    if family_active(args, "creatures")
        && plan.spawns.as_ref().is_none_or(|load| load.rows.is_empty())
    {
        bail!("no spawns matched the filter — check --box / --radius / --center");
    }

    if let Some(items) = &plan.item_replacement {
        preflight_item_replacement(args, items)?;
    }
    require_weighted_properties(&plan.loads, || {
        Ok(item_replacement_rows::<[u32; 1]>(
            &args.shard,
            "SELECT property_id FROM game_item_random_property",
        )?
        .into_iter()
        .map(|[id]| id)
        .collect())
    })?;
    require_kept_pickpocket_ids_clear(&plan.loads, || {
        Ok(item_replacement_rows::<[u64; 1]>(
            &args.shard,
            &format!(
                "SELECT id FROM game_pickpocket_loot WHERE creature_entry >= {OPERATOR_TEMPLATE_ID_FLOOR} OR item_entry >= {OPERATOR_TEMPLATE_ID_FLOOR}"
            ),
        )?
        .into_iter()
        .map(|[id]| id)
        .collect())
    })?;
    vmangos_creatures::require_kept_display_ids_clear(&plan.loads, || {
        item_replacement_rows::<(u64, u32)>(
            &args.shard,
            &format!(
                "SELECT id, entry FROM game_creature_display WHERE entry >= {OPERATOR_TEMPLATE_ID_FLOOR}"
            ),
        )
    })?;
    let loads = args.shard.prepare_loads(&plan.loads)?;
    let steps = plan
        .steps(args)?
        .into_iter()
        .map(|step| match step {
            Step::Load(load) => Ok(Ready::Load(
                args.shard.prepare_loads(std::slice::from_ref(load))?,
            )),
            Step::Call(reducer, batch) => Ok(Ready::Call(reducer, batch)),
        })
        .collect::<Result<Vec<_>>>()?;
    args.shard.load(&loads)?;
    for step in steps {
        match step {
            Ready::Load(batches) => args.shard.load(&batches)?,
            Ready::Call(reducer, batch) => args
                .shard
                .call_reducer(reducer, batch)
                .with_context(|| format!("{reducer} batch"))?,
        }
    }
    // emit_plan also serves selected spells and partial imports. Only the
    // combined World plan replaces both routes and their complete node set.
    if plan.loads.iter().any(|load| load.table == "game_transport")
        && plan
            .loads
            .iter()
            .any(|load| load.table == "game_taxi_path_node")
    {
        args.shard
            .call_reducer_args("reconcile_world_transports", &[])
            .context(
                "reconcile transport crossings after loading all World routes and taxi nodes",
            )?;
    }
    eprintln!("import applied.");

    let file_hash = dump.source_hash()?;
    for (family, row_count) in &plan.stamps {
        args.shard
            .stamp_family(family, &args.source_sha, &file_hash, *row_count)
            .with_context(|| format!("stamp_import_meta({family})"))?;
    }

    run_package_stages(args, plan)?;
    Ok(())
}

/// One fixture load per table built by the world families in ADR 0011, step 5.
#[cfg(test)]
pub(crate) fn world_sample_loads() -> Vec<TableLoad> {
    let mut loads = loot_tests::sample_loads();
    loads.extend(vmangos_gossip::tests::sample_loads());
    loads.extend(vmangos_quests::tests::sample_loads());
    loads.extend(trainers::tests::sample_loads());
    loads.extend(vmangos_spellmeta::tests::sample_loads());
    loads.extend(vmangos_pets::tests::sample_loads());
    loads.extend(vmangos_creatures::tests::sample_loads());
    loads.extend(vmangos_creatures::tests::creature_sample_loads());
    loads.extend(gameobjects_tests::sample_loads());
    loads.extend(game_events::tests::sample_loads());
    loads.extend(crate::spell::tests::sample_loads());
    let (summon, broadcast) = crate::eventai::vmangos::sample_rows();
    let creature_ai =
        |table, row| TableLoad::new(lyracore_package_delta::CREATURE_AI_FAMILY, table, vec![row]);
    loads.push(creature_ai("game_creature_ai_summon", summon));
    loads.push(creature_ai("game_creature_ai_broadcast_text", broadcast));
    loads
}

#[cfg(test)]
#[path = "world_import_gameobjects_tests.rs"]
pub(crate) mod gameobjects_tests;

#[cfg(test)]
#[path = "world_import_reimport_tests.rs"]
mod reimport_tests;

#[cfg(test)]
#[path = "world_import_loot_tests.rs"]
pub(crate) mod loot_tests;

#[cfg(test)]
#[path = "world_import_items_tests.rs"]
pub(crate) mod items_tests;

struct GameobjectTemplateRows {
    visibility: Vec<Row>,
    queries: Vec<Row>,
    templates: Vec<Row>,
    traps: Vec<Row>,
    meeting_stones: Vec<Row>,
    capture_points: Vec<Row>,
    rituals: Vec<Row>,
    script_starts: Vec<Row>,
}

#[cfg(test)]
#[path = "world_import_source_tests.rs"]
pub(crate) mod source_tests;

#[cfg(test)]
#[path = "spell_power_tests.rs"]
mod spell_power_tests;
