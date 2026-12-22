use spacetimedb::{ReducerContext, SpacetimeType, Table};

use super::transport::{decode_rows, encode_rows, TableRows};
use crate::loot::{
    game_corpse_loot, game_loot_money, game_loot_quest_slots, CorpseLoot, QuestSlots,
};

// Only opened items have an owner on game_loot_money. Never export a corpse or chest.
const TABLE: &str = "game_corpse_loot";

#[derive(SpacetimeType)]
struct ItemDrop {
    row: CorpseLoot,
    slots: Option<QuestSlots>,
}

impl ItemDrop {
    fn restore(self, insert: impl FnOnce(CorpseLoot) -> u64) -> Option<QuestSlots> {
        let id = insert(CorpseLoot { id: 0, ..self.row });
        self.slots.map(|slots| QuestSlots {
            loot_id: id,
            ..slots
        })
    }
}

pub(super) fn export(
    ctx: &ReducerContext,
    owner: u64,
    payload: &mut Vec<TableRows>,
) -> Result<(), String> {
    let mut drops = Vec::new();
    for purse in ctx.db.game_loot_money().by_owner().filter(owner) {
        for row in ctx
            .db
            .game_corpse_loot()
            .by_corpse()
            .filter(purse.source_guid)
        {
            let slots = ctx.db.game_loot_quest_slots().loot_id().find(row.id);
            drops.push(ItemDrop { row, slots });
        }
    }
    if !drops.is_empty() {
        payload.push(TableRows {
            table: TABLE.into(),
            rows: encode_rows(drops)?,
        });
    }
    Ok(())
}

pub(super) fn take(payload: &mut Vec<TableRows>) -> Option<TableRows> {
    let index = payload.iter().position(|entry| entry.table == TABLE)?;
    Some(payload.remove(index))
}

pub(super) fn import(
    ctx: &ReducerContext,
    owner: u64,
    items: &std::collections::BTreeSet<u64>,
    entry: TableRows,
) -> Result<(), String> {
    let mut outcome = Ok(());
    let drops = decode_rows::<ItemDrop>(&entry.rows, &mut outcome);
    outcome?;
    for drop in drops {
        if !items.contains(&drop.row.corpse_guid)
            || ctx
                .db
                .game_loot_money()
                .source_guid()
                .find(drop.row.corpse_guid)
                .is_none_or(|purse| purse.owner_guid != owner)
        {
            return Err("Transfer carries item loot without its owner's purse".into());
        }
        if let Some(slots) = drop.restore(|row| ctx.db.game_corpse_loot().insert(row).id) {
            ctx.db.game_loot_quest_slots().insert(slots);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loot::QuestSlot;

    #[test]
    fn transferred_item_loot_keeps_the_roll_and_rekeys_quest_slots() {
        let bytes = encode_rows(vec![ItemDrop {
            row: CorpseLoot {
                id: 42,
                corpse_guid: 700,
                slot: 3,
                item_entry: 123,
                count: 2,
                quest_only: true,
                reserved_for: 9,
                designated_looter_guid: 0,
                master_only: false,
                withheld: false,
                random_property_id: 17,
                condition_id: 61,
                under_threshold: false,
                won: false,
            },
            slots: Some(QuestSlots {
                loot_id: 42,
                ordinary: 2,
                viewers: vec![QuestSlot { viewer: 9, slot: 2 }],
            }),
        }])
        .unwrap();
        let mut outcome = Ok(());
        let drop = decode_rows::<ItemDrop>(&bytes, &mut outcome).pop().unwrap();
        outcome.unwrap();
        let slots = drop
            .restore(|row| {
                assert_eq!((row.id, row.corpse_guid, row.slot), (0, 700, 3));
                assert_eq!(
                    (row.item_entry, row.count, row.random_property_id),
                    (123, 2, 17)
                );
                assert_eq!((row.reserved_for, row.condition_id), (9, 61));
                101
            })
            .unwrap();
        assert_eq!((slots.loot_id, slots.ordinary), (101, 2));
        assert_eq!((slots.viewers[0].viewer, slots.viewers[0].slot), (9, 2));
    }
}
