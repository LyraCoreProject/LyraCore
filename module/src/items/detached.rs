use spacetimedb::{table, ReducerContext, Table};

use super::{temporary_enchantment, StoredItem};
use crate::{game_item_template, ItemInstance, ItemTemplate};

/// An Item outside inventory belongs to one Listing or Mail. Their public rows
/// retain the fields used for display and by Listings from before this table.
#[table(accessor = game_detached_item)]
pub struct DetachedItem {
    #[primary_key]
    pub item_guid: u64,
    pub item: StoredItem,
    pub temporary_enchantment: Option<temporary_enchantment::PausedEnchantment>,
}

crate::outside_table_catalog!(game_detached_item);

impl DetachedItem {
    // Wrapping changes the entry but leaves ITEM_FIELD_DURATION on the original Item.
    pub(crate) fn has_duration(
        ctx: &ReducerContext,
        template: Option<&ItemTemplate>,
        flags: Option<super::dynflags::DynFlags>,
    ) -> bool {
        if let Some(flags) = flags.filter(|flags| flags.wrapped_entry != 0) {
            return ctx
                .db
                .game_item_template()
                .entry()
                .find(flags.wrapped_entry)
                .is_some_and(|t| t.duration_secs != 0);
        }
        template.is_some_and(|t| t.duration_secs != 0)
    }

    pub(crate) fn detach(ctx: &ReducerContext, item: ItemInstance) -> Self {
        let item_guid = item.guid;
        let temporary_enchantment = temporary_enchantment::pause(ctx, item_guid);
        ItemInstance::delete(ctx, item_guid);
        Self {
            item_guid,
            item: item.into(),
            temporary_enchantment,
        }
    }

    pub(crate) fn hold(
        mut self,
        ctx: &ReducerContext,
        guid: u64,
        owner: u64,
        text: u32,
    ) -> Result<(), String> {
        if self.item_guid != guid || self.item.guid != guid || guid == 0 {
            return Err("Detached Item GUID changed".into());
        }
        self.item.owner_guid = owner;
        self.item.item_text_id = text;
        ctx.db.game_detached_item().insert(self);
        Ok(())
    }

    pub(crate) fn get(ctx: &ReducerContext, guid: u64) -> Option<Self> {
        if guid == 0 {
            return None;
        }
        ctx.db.game_detached_item().item_guid().find(guid)
    }

    pub(crate) fn take(ctx: &ReducerContext, guid: u64) -> Option<Self> {
        let row = Self::get(ctx, guid)?;
        ctx.db.game_detached_item().item_guid().delete(guid);
        Some(row)
    }
}
