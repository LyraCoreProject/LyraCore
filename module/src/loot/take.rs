use spacetimedb::ReducerContext;

use super::{refuse, CorpseLoot, LootRefusal, LootSource};
use crate::actor::{ActionRefusal, ActionRefusalKind};
use crate::game_corpse_loot;
use crate::game_item_template;
use crate::items::ItemPush;

/// `taken` runs before the item reaches the bags. A refusal must roll back the transaction.
pub(crate) fn take_item(
    ctx: &ReducerContext,
    looter_guid: u64,
    source_guid: u64,
    loot_slot: u8,
    taken: impl FnOnce(&CorpseLoot) -> ItemPush,
) -> Result<(), LootRefusal> {
    let (_, source) = super::reach(ctx, looter_guid, source_guid)?;
    let source_is_corpse = matches!(source, LootSource::Corpse(_));
    let loot = ctx.db.game_corpse_loot();
    // Several personal claims can share this slot. Keep a foreign reservation as a
    // fallback so an unavailable roll winner's item still gives the usual refusal.
    let row = loot
        .by_corpse()
        .filter(&source_guid)
        .filter(|row| row.window_slot(ctx, looter_guid) == Some(loot_slot))
        .min_by_key(|row| row.reserved_for != 0 && row.reserved_for != looter_guid)
        .ok_or_else(|| refuse(LootRefusal::NothingToLoot, "no loot in that slot"))?;
    store_row(ctx, looter_guid, &row, source_is_corpse, taken)
}

// Disenchant release has already verified ownership and can also run on death,
// when a fresh client loot request would fail the reach check.
pub(super) fn store_row(
    ctx: &ReducerContext,
    looter_guid: u64,
    row: &CorpseLoot,
    source_is_corpse: bool,
    taken: impl FnOnce(&CorpseLoot) -> ItemPush,
) -> Result<(), LootRefusal> {
    let source_guid = row.corpse_guid;
    if !row.takeable_by(ctx, looter_guid) {
        let detail = if row.reserved_for != 0 && row.reserved_for != looter_guid {
            if ctx
                .db
                .game_item_template()
                .entry()
                .find(row.item_entry)
                .is_some_and(|item| item.item_flags & super::ITEM_FLAG_PARTY_LOOT != 0)
            {
                return Err(refuse(
                    LootRefusal::NothingToLoot,
                    "no personal claim in that slot",
                ));
            }
            "this item is reserved for another player"
        } else if row.quest_only {
            "you do not need this quest item"
        } else if row.master_only {
            "this item requires the master looter to distribute it"
        } else {
            "this item belongs to another looter right now"
        };
        return Err(refuse(LootRefusal::ItemUnavailable, detail));
    }
    let tmpl = ctx
        .db
        .game_item_template()
        .entry()
        .find(row.item_entry)
        .ok_or_else(|| {
            refuse(
                LootRefusal::NothingToLoot,
                &format!("no template for item entry {}", row.item_entry),
            )
        })?;
    let count = row.count.max(1);
    // Grant before deleting the loot row; failed storage leaves it available for retry.
    let mut plan = crate::items::ItemStoragePlan::read(ctx, looter_guid);
    plan.grant(ctx, &tmpl, count, false, Some(row.random_property_id))
        .and_then(|()| plan.commit_with_source(ctx, taken(row)))
        .map_err(|cause| {
            let refusal = match cause.kind {
                ActionRefusalKind::InventoryFull => LootRefusal::InventoryFull,
                ActionRefusalKind::DuplicateItem => LootRefusal::UniqueItemHeld,
                _ => LootRefusal::StorageRefused,
            };
            refuse(refusal, &cause.detail)
        })?;
    row.remove(ctx);
    if source_is_corpse {
        super::refresh_lootable(ctx, source_guid);
    }
    crate::hooks::fire_on_loot(
        ctx,
        &crate::hooks::LootPayload {
            looter_guid,
            corpse_guid: source_guid,
            item_entry: row.item_entry,
            count,
        },
    );
    Ok(())
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn request_take_loot(
    ctx: &ReducerContext,
    looter_guid: u64,
    source_guid: u64,
    loot_slot: u8,
) -> Result<(), ActionRefusal> {
    take_item(ctx, looter_guid, source_guid, loot_slot, |_| {
        ItemPush::LOOTED
    })?;
    Ok(())
}

pub(crate) fn apply_take_loot(
    ctx: &ReducerContext,
    looter_guid: u64,
    source_guid: u64,
    loot_slot: u8,
) -> Result<(), String> {
    take_item(ctx, looter_guid, source_guid, loot_slot, |_| {
        ItemPush::LOOTED
    })?;
    Ok(())
}
