use std::fmt::Display;

use lyracore_package_delta::ids::CREATEINFO_START_ITEM_ID_FLOOR;
use lyracore_package_delta::ids::OPERATOR_TEMPLATE_ID_FLOOR;
use lyracore_package_delta::{
    CAST_FAMILY, DBC_FAMILY, GAMEOBJECT_FAMILY, GLOBALS_FAMILY, GOSSIP_FAMILY, ITEM_FAMILY,
    QUEST_FAMILY,
};
use lyracore_shared::battleground::IMPORT_FAMILY as BATTLEGROUND_FAMILY;
use spacetimedb::table::TableInternal;
use spacetimedb::{DeserializeOwned, Local, ReducerContext, Table};

use super::{decode_rows, LoadMode};
use crate::battleground::tables::{
    game_battleground_entrance, game_battleground_spawn, game_battleground_template,
    game_battleground_text, game_battlemaster,
};
use crate::gossip::game_gossip_script;
use crate::items::tables::{game_durability_cost, game_durability_quality, game_vendor_stock};
use crate::quest::game_quest_script;
use crate::stats::game_crit_per_agility;
use crate::transport::game_transport;
use crate::{
    game_area, game_area_trigger, game_areatrigger_teleport, game_auction_house,
    game_char_base_info, game_class_level_stats, game_createinfo_action, game_createinfo_spell,
    game_creature_family, game_creature_loot, game_creature_spell_list,
    game_creature_spell_list_slot, game_faction, game_faction_template, game_graveyard,
    game_graveyard_zone, game_item_enchantment, game_item_property_weight,
    game_item_random_property, game_item_template, game_level_stats, game_lock, game_mail_template,
    game_map, game_npc_vendor, game_race_info, game_skill_ability, game_skill_availability,
    game_skill_line, game_start_item, game_start_position, game_talent, game_talent_tab,
    game_tavern_area_trigger, game_taxi_node, game_taxi_path, game_taxi_path_node,
};
/// One arm: `$table` keyed by `$key`, owning the stored rows `$owned` admits.
macro_rules! keyed {
    ($db:ident, $mode:ident, $rows:ident, $table:ident . $key:ident, |$row:pat_param| $owned:expr) => {
        write(
            $db.$table(),
            $mode,
            $rows,
            |$row| $owned,
            |row| row.$key,
            |key| $db.$table().$key().delete(key),
        )
    };
}

/// Each arm names the stored rows a base import of `family` owns in `table`: a `Clear` deletes
/// only those, and a batch row outside them is refused. Rows that name an Operator template or a
/// Package item lie outside them; `docs/data-ingestion.md` lists what a reimport replaces.
pub(super) fn load(
    ctx: &ReducerContext,
    family: &str,
    table: &str,
    mode: LoadMode,
    rows: &[u8],
) -> Result<(), String> {
    let db = &ctx.db;
    match (family, table) {
        (ITEM_FAMILY, "game_item_template") => write(
            db.game_item_template(),
            mode,
            rows,
            |row| row.entry > 0 && row.entry < OPERATOR_TEMPLATE_ID_FLOOR,
            |row| row.entry,
            |entry| db.game_item_template().entry().delete(entry),
        ),
        (ITEM_FAMILY, "game_creature_loot") => write(
            db.game_creature_loot(),
            mode,
            rows,
            |row| names_only_base_templates(row.creature_entry, row.item_entry),
            |row| row.id,
            |id| db.game_creature_loot().id().delete(id),
        ),
        (ITEM_FAMILY, "game_npc_vendor") => {
            if mode == LoadMode::Clear {
                clear_vendor_stock(db);
            }
            write(
                db.game_npc_vendor(),
                mode,
                rows,
                |row| names_only_base_templates(row.creature_entry, row.item_entry),
                |row| row.id,
                |id| db.game_npc_vendor().id().delete(id),
            )
        }
        (ITEM_FAMILY, "game_item_property_weight") => write(
            db.game_item_property_weight(),
            mode,
            rows,
            |row| row.id > 0,
            |row| row.id,
            |id| db.game_item_property_weight().id().delete(id),
        ),
        (QUEST_FAMILY, "game_quest_script") => write(
            db.game_quest_script(),
            mode,
            rows,
            |row| row.quest_entry > 0,
            |row| row.quest_entry,
            |entry| db.game_quest_script().quest_entry().delete(entry),
        ),
        (GOSSIP_FAMILY, "game_gossip_script") => write(
            db.game_gossip_script(),
            mode,
            rows,
            |row| row.id > 0,
            |row| row.id,
            |id| db.game_gossip_script().id().delete(id),
        ),
        (CAST_FAMILY, "game_creature_spell_list") => write(
            db.game_creature_spell_list(),
            mode,
            rows,
            |_| true,
            |row| row.creature_entry,
            |entry| db.game_creature_spell_list().creature_entry().delete(entry),
        ),
        (CAST_FAMILY, "game_creature_spell_list_slot") => write(
            db.game_creature_spell_list_slot(),
            mode,
            rows,
            |_| true,
            |row| row.id,
            |id| db.game_creature_spell_list_slot().id().delete(id),
        ),
        (BATTLEGROUND_FAMILY, "game_battleground_template") => write(
            db.game_battleground_template(),
            mode,
            rows,
            |_| true,
            |row| row.kind,
            |kind| db.game_battleground_template().kind().delete(kind),
        ),
        (BATTLEGROUND_FAMILY, "game_battlemaster") => write(
            db.game_battlemaster(),
            mode,
            rows,
            |_| true,
            |row| row.creature_entry,
            |entry| db.game_battlemaster().creature_entry().delete(entry),
        ),
        (BATTLEGROUND_FAMILY, "game_battleground_spawn") => write(
            db.game_battleground_spawn(),
            mode,
            rows,
            |_| true,
            |row| row.id,
            |id| db.game_battleground_spawn().id().delete(id),
        ),
        (BATTLEGROUND_FAMILY, "game_battleground_entrance") => write(
            db.game_battleground_entrance(),
            mode,
            rows,
            |_| true,
            |row| row.trigger_id,
            |id| db.game_battleground_entrance().trigger_id().delete(id),
        ),
        (BATTLEGROUND_FAMILY, "game_battleground_text") => write(
            db.game_battleground_text(),
            mode,
            rows,
            |_| true,
            |row| row.id,
            |id| db.game_battleground_text().id().delete(id),
        ),
        (DBC_FAMILY, "game_start_item") => keyed!(db, mode, rows, game_start_item.id, |row| {
            row.id < CREATEINFO_START_ITEM_ID_FLOOR
        }),
        (GLOBALS_FAMILY, "game_start_item") => {
            keyed!(db, mode, rows, game_start_item.id, |row| {
                row.id >= CREATEINFO_START_ITEM_ID_FLOOR
            })
        }
        (DBC_FAMILY, "game_item_random_property") => {
            keyed!(
                db,
                mode,
                rows,
                game_item_random_property.property_id,
                |row| { row.property_id > 0 }
            )
        }
        (DBC_FAMILY, "game_item_enchantment") => {
            keyed!(db, mode, rows, game_item_enchantment.id, |row| row.id > 0)
        }
        (GAMEOBJECT_FAMILY, "game_transport") => {
            keyed!(db, mode, rows, game_transport.entry, |_| true)
        }
        (DBC_FAMILY, table) => whole_dbc_table(db, table, mode, rows),
        (GLOBALS_FAMILY, table) => whole_globals_table(db, table, mode, rows),
        _ => Err(format!(
            "`{table}` is not a table the `{family}` Import Family loads"
        )),
    }
}

/// A `dbc` table the family owns whole: a reload replaces every stored row.
fn whole_dbc_table(db: &Local, table: &str, mode: LoadMode, rows: &[u8]) -> Result<(), String> {
    match table {
        "game_area" => keyed!(db, mode, rows, game_area.id, |_| true),
        "game_area_trigger" => keyed!(db, mode, rows, game_area_trigger.id, |_| true),
        "game_auction_house" => keyed!(db, mode, rows, game_auction_house.id, |_| true),
        "game_char_base_info" => keyed!(db, mode, rows, game_char_base_info.race_class, |_| true),
        "game_creature_family" => keyed!(db, mode, rows, game_creature_family.family_id, |_| true),
        "game_durability_cost" => keyed!(db, mode, rows, game_durability_cost.id, |_| true),
        "game_durability_quality" => keyed!(db, mode, rows, game_durability_quality.id, |_| true),
        "game_faction" => keyed!(db, mode, rows, game_faction.faction_id, |_| true),
        "game_faction_template" => keyed!(db, mode, rows, game_faction_template.id, |_| true),
        "game_graveyard" => keyed!(db, mode, rows, game_graveyard.id, |_| true),
        "game_lock" => keyed!(db, mode, rows, game_lock.id, |_| true),
        "game_mail_template" => keyed!(db, mode, rows, game_mail_template.id, |_| true),
        "game_map" => keyed!(db, mode, rows, game_map.id, |_| true),
        "game_race_info" => keyed!(db, mode, rows, game_race_info.race, |_| true),
        "game_skill_ability" => keyed!(db, mode, rows, game_skill_ability.id, |_| true),
        "game_skill_availability" => keyed!(db, mode, rows, game_skill_availability.id, |_| true),
        "game_skill_line" => keyed!(db, mode, rows, game_skill_line.skill_line, |_| true),
        "game_talent" => keyed!(db, mode, rows, game_talent.talent_id, |_| true),
        "game_talent_tab" => keyed!(db, mode, rows, game_talent_tab.tab_id, |_| true),
        "game_taxi_node" => keyed!(db, mode, rows, game_taxi_node.id, |_| true),
        "game_taxi_path" => keyed!(db, mode, rows, game_taxi_path.id, |_| true),
        "game_taxi_path_node" => keyed!(db, mode, rows, game_taxi_path_node.id, |_| true),
        "game_transport" => keyed!(db, mode, rows, game_transport.entry, |_| true),
        _ => Err(format!(
            "`{table}` is not a table the `{DBC_FAMILY}` Import Family loads"
        )),
    }
}

/// A `globals` table the family owns whole: a reload replaces every stored row.
fn whole_globals_table(db: &Local, table: &str, mode: LoadMode, rows: &[u8]) -> Result<(), String> {
    match table {
        "game_areatrigger_teleport" => {
            keyed!(db, mode, rows, game_areatrigger_teleport.trigger_id, |_| {
                true
            })
        }
        "game_class_level_stats" => {
            keyed!(db, mode, rows, game_class_level_stats.class_level, |_| true)
        }
        "game_createinfo_action" => keyed!(db, mode, rows, game_createinfo_action.row_id, |_| true),
        "game_createinfo_spell" => keyed!(db, mode, rows, game_createinfo_spell.id, |_| true),
        "game_crit_per_agility" => {
            keyed!(db, mode, rows, game_crit_per_agility.class_level, |_| true)
        }
        "game_graveyard_zone" => keyed!(db, mode, rows, game_graveyard_zone.row_id, |_| true),
        "game_level_stats" => keyed!(db, mode, rows, game_level_stats.race_class_level, |_| true),
        "game_start_position" => keyed!(db, mode, rows, game_start_position.race_class, |_| true),
        "game_tavern_area_trigger" => {
            keyed!(db, mode, rows, game_tavern_area_trigger.trigger_id, |_| {
                true
            })
        }
        _ => Err(format!(
            "`{table}` is not a table the `{GLOBALS_FAMILY}` Import Family loads"
        )),
    }
}

fn names_only_base_templates(creature_entry: u32, item_entry: u32) -> bool {
    creature_entry < OPERATOR_TEMPLATE_ID_FLOOR && item_entry < OPERATOR_TEMPLATE_ID_FLOOR
}

/// Stock belongs to the offers a reimport replaces, so every vendor's stock restarts, an Operator
/// NPC's included.
fn clear_vendor_stock(db: &Local) {
    let stock = db.game_vendor_stock();
    let keys: Vec<u128> = stock
        .iter()
        .map(|row| row.key)
        .filter(|&key| key > 0)
        .collect();
    for key in keys {
        stock.key().delete(key);
    }
}

fn write<T: Table, K: Copy + Display>(
    table: T,
    mode: LoadMode,
    bytes: &[u8],
    owned: impl Fn(&T::Row) -> bool,
    key: impl Fn(&T::Row) -> K,
    delete: impl Fn(K) -> bool,
) -> Result<(), String>
where
    T::Row: DeserializeOwned,
{
    let name = <T as TableInternal>::TABLE_NAME;
    let rows: Vec<T::Row> = decode_rows(bytes).map_err(|e| format!("`{name}`: {e}"))?;
    if let Some(row) = rows.iter().find(|row| !owned(row)) {
        return Err(format!(
            "`{name}` row {}: lies outside the rows a base import owns",
            key(row)
        ));
    }
    if mode == LoadMode::Clear {
        let stored: Vec<K> = table
            .iter()
            .filter(|row| owned(row))
            .map(|row| key(&row))
            .collect();
        for stored in stored {
            delete(stored);
        }
    }
    for row in rows {
        let at = key(&row);
        table
            .try_insert(row)
            .map_err(|e| format!("`{name}` row {at}: {e}"))?;
    }
    Ok(())
}
