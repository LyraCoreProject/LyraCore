use spacetimedb::{ReducerContext, Table};

use super::{
    game_disenchant_loot, game_item_disenchant, game_item_loot, game_loot_money, LootMoney, LootRow,
};
use crate::{game_corpse_loot, game_item_instance, game_item_template, game_lock};
use crate::{ItemInstance, ItemTemplate, WorldEntity};

const ITEM_FLAG_LOOTABLE: u32 = 0x4;
const INVTYPE_NON_EQUIP: u8 = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OpenItemRefusal {
    ItemMissing,
    LooterDead,
    ItemLocked,
    NotLootable,
}

impl OpenItemRefusal {
    pub(crate) fn as_tag(self) -> &'static str {
        match self {
            Self::ItemMissing => "loot:item_missing",
            Self::LooterDead => "loot:looter_dead",
            Self::ItemLocked => "loot:item_locked",
            Self::NotLootable => "loot:item_not_lootable",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OpenedItem {
    Loot,
    Unwrapped,
}

/// vmangos `HandleOpenItemOpcode` and the item branch of `Player::SendLoot`. The first open rolls
/// the item's loot and money, which stay on the item until it is emptied.
pub(crate) fn open_item(
    ctx: &ReducerContext,
    looter: &WorldEntity,
    item: Option<ItemInstance>,
) -> Result<OpenedItem, OpenItemRefusal> {
    let item = item.ok_or(OpenItemRefusal::ItemMissing)?;
    let template = ctx
        .db
        .game_item_template()
        .entry()
        .find(item.entry)
        .ok_or(OpenItemRefusal::ItemMissing)?;
    if looter.dead {
        return Err(OpenItemRefusal::LooterDead);
    }
    if needs_lockpicking(ctx, template.lock_id)
        && !crate::items::dynflags::is_unlocked(ctx, item.guid)
    {
        return Err(OpenItemRefusal::ItemLocked);
    }
    crate::spell::interrupt_cast(ctx, looter.guid);
    if crate::items::unwrap_gift(ctx, &item) {
        return Ok(OpenedItem::Unwrapped);
    }
    if !is_lootable(&template) {
        return Err(OpenItemRefusal::NotLootable);
    }
    generate_loot(ctx, looter.guid, &item, &template);
    Ok(OpenedItem::Loot)
}

/// An Item that is not lootable only stays unlocked; see the item_use Feature Ledger deviation.
pub(crate) fn open_picked_item(ctx: &ReducerContext, looter_guid: u64, item: &ItemInstance) {
    let Some(template) = ctx
        .db
        .game_item_template()
        .entry()
        .find(item.entry)
        .filter(is_lootable)
    else {
        return;
    };
    generate_loot(ctx, looter_guid, item, &template);
    crate::native::loot::show_private_window(ctx, looter_guid, item.guid);
}

// vmangos keeps ITEM_FLAG_LOOTABLE only on items that cannot be equipped.
fn is_lootable(template: &ItemTemplate) -> bool {
    template.item_flags & ITEM_FLAG_LOOTABLE != 0 && template.inventory_type == INVTYPE_NON_EQUIP
}

fn generate_loot(
    ctx: &ReducerContext,
    looter_guid: u64,
    item: &ItemInstance,
    template: &ItemTemplate,
) {
    if has_generated_loot(ctx, item.guid) {
        return;
    }
    let rows = ctx
        .db
        .game_item_loot()
        .by_lootable()
        .filter(&item.entry)
        .map(LootRow::from);
    roll_item(ctx, looter_guid, item.guid, rows);
    super::stock_purse(
        ctx,
        item.guid,
        item.owner_guid,
        (template.money_min, template.money_max),
    );
}

fn roll_item(
    ctx: &ReducerContext,
    looter_guid: u64,
    source: u64,
    rows: impl Iterator<Item = LootRow>,
) {
    let mut conditions = super::LootConditions::new(ctx, None, &[looter_guid]);
    let winners = super::roll_loot_rows(ctx, source, rows, &mut conditions);
    super::insert_corpse_rows(
        ctx,
        source,
        winners,
        &[looter_guid],
        super::UnneededQuestDrop::Drop,
        &mut conditions,
    );
}

// ObjectMgr::LoadItemPrototypes and Spell::CheckItems restrict disenchanting to
// uncommon through epic weapons and armor with a loot ID.
fn can_disenchant(template: &ItemTemplate) -> bool {
    const ITEM_FLAG_NO_DISENCHANT: u32 = 0x8000;
    matches!(template.class, 2 | 4)
        && (2..=4).contains(&template.quality)
        && template.item_flags & ITEM_FLAG_NO_DISENCHANT == 0
}

pub(crate) fn disenchant_id(
    ctx: &ReducerContext,
    guid: u64,
    item: &ItemInstance,
) -> Result<u32, String> {
    if item.owner_guid != guid
        || has_generated_loot(ctx, item.guid)
        || !ctx
            .db
            .game_item_template()
            .entry()
            .find(item.entry)
            .is_some_and(|template| can_disenchant(&template))
    {
        return Err("item cannot be disenchanted".into());
    }
    let link = ctx
        .db
        .game_item_disenchant()
        .entry()
        .find(item.entry)
        .filter(|link| link.disenchant_id != 0)
        .ok_or("item has no disenchant ID")?;
    Ok(link.disenchant_id)
}

pub(crate) fn disenchant(
    ctx: &ReducerContext,
    guid: u64,
    mut item: ItemInstance,
) -> Result<(), String> {
    let disenchant_id = disenchant_id(ctx, guid, &item)?;
    let rows = ctx
        .db
        .game_disenchant_loot()
        .by_disenchant()
        .filter(disenchant_id)
        .map(LootRow::from);
    // Player::SendLoot opens even an empty disenchant table. Release consumes the source.
    let source = item.guid;
    item.soulbound = true;
    item.update_merged(ctx);
    roll_item(ctx, guid, source, rows);
    ctx.db.game_loot_money().insert(LootMoney {
        source_guid: source,
        owner_guid: guid,
        money: 0,
        disenchant: true,
    });
    if !crate::native::loot::show_disenchant(ctx, guid, source) {
        // Reducer callers without a client window cannot send a release.
        release_item(ctx, guid, source);
    }
    Ok(())
}

/// Item::HasTemporaryLoot excludes persistent container loot and empty disenchant rolls.
pub(crate) fn has_temporary_loot(ctx: &ReducerContext, item_guid: u64) -> bool {
    ctx.db
        .game_loot_money()
        .source_guid()
        .find(item_guid)
        .is_some_and(|purse| {
            purse.disenchant
                && (purse.money != 0
                    || ctx
                        .db
                        .game_corpse_loot()
                        .by_corpse()
                        .filter(item_guid)
                        .next()
                        .is_some())
        })
}

/// vmangos `Item::HasGeneratedLoot`: the item was opened and still holds its rolled loot. Such an
/// item cannot be mailed, traded, auctioned, split or merged into.
pub(crate) fn has_generated_loot(ctx: &ReducerContext, item_guid: u64) -> bool {
    ctx.db
        .game_loot_money()
        .source_guid()
        .find(item_guid)
        .is_some()
}

// vmangos refuses a lock whose first two openers need a skill, until the Item is unlocked.
fn needs_lockpicking(ctx: &ReducerContext, lock_id: u32) -> bool {
    if lock_id == 0 {
        return false;
    }
    let mut openers = ctx.db.game_lock().by_lock().filter(&lock_id).peekable();
    openers.peek().is_none() || openers.any(|row| row.index < 2 && row.required_skill != 0)
}

/// vmangos `DoLootRelease` destroys an opened item once nothing is left for its owner.
pub(crate) fn release_item(ctx: &ReducerContext, looter_guid: u64, item_guid: u64) {
    let held = ctx
        .db
        .game_item_instance()
        .guid()
        .find(item_guid)
        .is_some_and(|item| item.owner_guid == looter_guid);
    let Some(purse) = ctx.db.game_loot_money().source_guid().find(item_guid) else {
        return;
    };
    if !held || purse.money != 0 {
        return;
    }
    if purse.disenchant {
        // DoLootRelease auto-stores remaining materials, then destroys the source
        // even if a full inventory prevented storage.
        use lyracore_shared::item::ItemRefusal;
        let mut rows: Vec<_> = ctx
            .db
            .game_corpse_loot()
            .by_corpse()
            .filter(item_guid)
            .collect();
        rows.sort_unstable_by_key(|row| row.slot);
        for row in rows {
            let refusal = match super::take::store_row(ctx, looter_guid, &row, false, |_| {
                crate::items::ItemPush::LOOTED
            }) {
                Ok(()) | Err(super::LootRefusal::ItemUnavailable) => continue,
                Err(super::LootRefusal::InventoryFull) => ItemRefusal::InventoryFull,
                Err(super::LootRefusal::UniqueItemHeld) => ItemRefusal::CantCarryMore,
                Err(_) => ItemRefusal::Internal,
            };
            crate::native::inventory::item_refused(ctx, looter_guid, refusal);
        }
        ItemInstance::delete(ctx, item_guid);
        return;
    }
    if ctx
        .db
        .game_corpse_loot()
        .by_corpse()
        .filter(&item_guid)
        .any(|row| row.takeable_by(ctx, looter_guid))
    {
        return;
    }
    ItemInstance::delete(ctx, item_guid);
}

pub(crate) fn forget_item_loot(ctx: &ReducerContext, item_guid: u64) {
    ctx.db.game_loot_money().source_guid().delete(item_guid);
    super::clear_drops(ctx, item_guid);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_uncommon_through_epic_gear_without_the_prohibition_can_be_disenchanted() {
        let mut template = ItemTemplate::blank(10829, "Dragon's Eye");
        for class in [2, 4, 7] {
            template.class = class;
            for quality in 0..=5 {
                template.quality = quality;
                template.item_flags = 0;
                assert_eq!(
                    can_disenchant(&template),
                    class != 7 && (2..=4).contains(&quality)
                );
                template.item_flags = 0x8000;
                assert!(!can_disenchant(&template));
            }
        }
    }
}
