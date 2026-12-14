use spacetimedb::{table, ReducerContext, SpacetimeType, Table};

use crate::ItemInstance;

/// vmangos `ITEM_DYNFLAG_UNLOCKED` and `ITEM_DYNFLAG_WRAPPED` of one Item; no row means neither.
#[table(accessor = game_item_dynflags, index(accessor = by_owner, btree(columns = [owner_guid])))]
#[derive(Clone)]
pub struct ItemDynFlags {
    #[primary_key]
    pub item_guid: u64,
    pub owner_guid: u64,
    pub unlocked: bool,
    // The entry a gift becomes again when it is opened; zero for an Item that is no gift.
    pub wrapped_entry: u32,
    // `unlocked` as the wrapped Item had it.
    pub wrapped_unlocked: bool,
    pub gift_creator_guid: u64,
    #[default(0)]
    pub crafter_guid: u64,
}

crate::outside_table_catalog!(game_item_dynflags);

// Keep the nested product in existing Mail and Auction rows and Peer Calls
// unchanged. A signed attachment already carries ITEM_FIELD_CREATOR separately.
#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredFlags {
    pub unlocked: bool,
    pub wrapped_entry: u32,
    pub wrapped_unlocked: bool,
    pub gift_creator_guid: u64,
}

impl StoredFlags {
    pub(crate) fn with_crafter(self, crafter_guid: u64) -> DynFlags {
        DynFlags {
            unlocked: self.unlocked,
            wrapped_entry: self.wrapped_entry,
            wrapped_unlocked: self.wrapped_unlocked,
            gift_creator_guid: self.gift_creator_guid,
            crafter_guid,
        }
    }
}

impl DynFlags {
    pub(crate) fn stored(self) -> StoredFlags {
        StoredFlags {
            unlocked: self.unlocked,
            wrapped_entry: self.wrapped_entry,
            wrapped_unlocked: self.wrapped_unlocked,
            gift_creator_guid: self.gift_creator_guid,
        }
    }
}

/// An `ItemDynFlags` row without its Item, for an Item that is between two Item rows.
#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub struct DynFlags {
    pub unlocked: bool,
    pub wrapped_entry: u32,
    pub wrapped_unlocked: bool,
    pub gift_creator_guid: u64,
    pub crafter_guid: u64,
}

impl DynFlags {
    /// As vmangos `HandleAcceptTradeOpcode`, a traded gift names its giver.
    pub(crate) fn given_by(self, giver_guid: u64) -> Self {
        let gift_creator_guid = if self.wrapped_entry == 0 {
            0
        } else {
            giver_guid
        };
        Self {
            gift_creator_guid,
            ..self
        }
    }
}

crate::character_owned!(delete, fn sweep_delete_game_item_dynflags(ctx, character_guid) {
    let items: Vec<u64> = ctx
        .db
        .game_item_dynflags()
        .by_owner()
        .filter(&character_guid)
        .map(|row| row.item_guid)
        .collect();
    for item_guid in items {
        forget_item(ctx, item_guid);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_item_dynflags(ctx, character_guid, io) {
    table = game_item_dynflags,
    by = by_owner,
    keep_key,
});

pub(crate) fn of(ctx: &ReducerContext, item_guid: u64) -> Option<ItemDynFlags> {
    ctx.db.game_item_dynflags().item_guid().find(item_guid)
}

pub(crate) fn is_unlocked(ctx: &ReducerContext, item_guid: u64) -> bool {
    of(ctx, item_guid).is_some_and(|flags| flags.unlocked)
}

pub(crate) fn carried(ctx: &ReducerContext, item_guid: u64) -> Option<DynFlags> {
    of(ctx, item_guid).map(|row| DynFlags {
        unlocked: row.unlocked,
        wrapped_entry: row.wrapped_entry,
        wrapped_unlocked: row.wrapped_unlocked,
        gift_creator_guid: row.gift_creator_guid,
        crafter_guid: row.crafter_guid,
    })
}

/// Call before the Item row is written, so its create block shows the flags.
pub(crate) fn restore(
    ctx: &ReducerContext,
    item_guid: u64,
    owner_guid: u64,
    carried: Option<DynFlags>,
) {
    if let Some(flags) = carried {
        store(
            ctx,
            ItemDynFlags {
                item_guid,
                owner_guid,
                unlocked: flags.unlocked,
                wrapped_entry: flags.wrapped_entry,
                wrapped_unlocked: flags.wrapped_unlocked,
                gift_creator_guid: flags.gift_creator_guid,
                crafter_guid: flags.crafter_guid,
            },
        );
    }
}

/// A row that would say nothing is removed.
pub(super) fn store(ctx: &ReducerContext, flags: ItemDynFlags) {
    forget_item(ctx, flags.item_guid);
    if flags.unlocked || flags.wrapped_entry != 0 || flags.crafter_guid != 0 {
        ctx.db.game_item_dynflags().insert(flags);
    }
}

pub(crate) fn unlock(ctx: &ReducerContext, item: &ItemInstance) {
    let mut flags = of(ctx, item.guid).unwrap_or(ItemDynFlags {
        item_guid: item.guid,
        owner_guid: item.owner_guid,
        unlocked: false,
        wrapped_entry: 0,
        wrapped_unlocked: false,
        gift_creator_guid: 0,
        crafter_guid: 0,
    });
    flags.unlocked = true;
    store(ctx, flags);
    crate::native::inventory::item_flags_changed(ctx, item);
}

pub(crate) fn forget_item(ctx: &ReducerContext, item_guid: u64) {
    ctx.db.game_item_dynflags().item_guid().delete(item_guid);
}
