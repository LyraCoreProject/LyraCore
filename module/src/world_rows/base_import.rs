use lyracore_package_delta::ids::OPERATOR_TEMPLATE_ID_FLOOR;
use lyracore_package_delta::ITEM_FAMILY;
use spacetimedb::table::TableInternal;
use spacetimedb::{DeserializeOwned, ReducerContext, Table};

use super::{decode_rows, LoadMode};
use crate::items::tables::game_vendor_stock;
use crate::{game_creature_loot, game_item_property_weight, game_item_template, game_npc_vendor};

/// Each arm names the stored rows a base import of `family` owns in `table`: `Clear` deletes
/// those, and a batch row outside them is refused, so Operator and Package rows survive.
pub(super) fn load(
    ctx: &ReducerContext,
    family: &str,
    table: &str,
    mode: LoadMode,
    rows: &[u8],
) -> Result<(), String> {
    let db = &ctx.db;
    match (family, table) {
        (ITEM_FAMILY, "game_item_template") => write(db.game_item_template(), mode, rows, |row| {
            row.entry > 0 && row.entry < OPERATOR_TEMPLATE_ID_FLOOR
        }),
        (ITEM_FAMILY, "game_creature_loot") => write(db.game_creature_loot(), mode, rows, |row| {
            base_offer(row.creature_entry, row.item_entry)
        }),
        (ITEM_FAMILY, "game_npc_vendor") => write(db.game_npc_vendor(), mode, rows, |row| {
            base_offer(row.creature_entry, row.item_entry)
        }),
        (ITEM_FAMILY, "game_vendor_stock") => {
            write(db.game_vendor_stock(), mode, rows, |row| row.key > 0)
        }
        (ITEM_FAMILY, "game_item_property_weight") => {
            write(db.game_item_property_weight(), mode, rows, |row| row.id > 0)
        }
        _ => Err(format!(
            "`{table}` is not a table the `{family}` Import Family loads"
        )),
    }
}

fn base_offer(creature_entry: u32, item_entry: u32) -> bool {
    creature_entry < OPERATOR_TEMPLATE_ID_FLOOR && item_entry < OPERATOR_TEMPLATE_ID_FLOOR
}

fn write<T: Table>(
    table: T,
    mode: LoadMode,
    bytes: &[u8],
    owned: impl Fn(&T::Row) -> bool,
) -> Result<(), String>
where
    T::Row: DeserializeOwned,
{
    let name = <T as TableInternal>::TABLE_NAME;
    let rows: Vec<T::Row> = decode_rows(bytes).map_err(|e| format!("`{name}`: {e}"))?;
    if let Some(at) = rows.iter().position(|row| !owned(row)) {
        return Err(format!(
            "`{name}`: batch row {at} lies outside the rows a base import owns"
        ));
    }
    if mode == LoadMode::Clear {
        let stored: Vec<T::Row> = table.iter().filter(|row| owned(row)).collect();
        for row in stored {
            table.delete(row);
        }
    }
    for row in rows {
        table.try_insert(row).map_err(|e| e.to_string())?;
    }
    Ok(())
}
