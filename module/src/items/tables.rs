use lyracore_protocol::messages::vanilla::{NewItemChatAlert, NewItemCreationType, NewItemSource};
use lyracore_shared::item::ItemSlot;
use spacetimedb::{table, Identity, ReducerContext, Table, Timestamp};

use crate::quest::{delivery_changed, DeliveryChange};
use crate::{game_pending_cast, game_spell};

// Playable class IDs skip 6 and 10; Druid is bit 10.
pub const ALL_PLAYABLE_CLASS_MASK: u32 = 0x5df;
pub const ALL_PLAYABLE_RACE_MASK: u32 = 0xff;

#[table(
    accessor = game_item_template,
    public,
    index(accessor = by_start_quest, btree(columns = [start_quest]))
)]
pub struct ItemTemplate {
    #[primary_key]
    pub entry: u32,
    pub class: u8,
    pub subclass: u8,
    pub name: String,
    pub display_id: u32,
    pub quality: u8,
    pub inventory_type: u8,
    pub item_level: u8,
    pub required_level: u8,
    pub max_durability: u32,
    pub buy_price: u32,  // Copper.
    pub sell_price: u32, // Copper.
    pub max_stack: u32,
    pub damage_min: f32,
    pub damage_max: f32,
    pub delay_ms: u32,

    #[default(0)]
    pub stat_strength: i32,
    #[default(0)]
    pub stat_agility: i32,
    #[default(0)]
    pub stat_stamina: i32,
    #[default(0)]
    pub stat_intellect: i32,
    #[default(0)]
    pub stat_spirit: i32,
    #[default(0)]
    pub stat_crit: i32, // Attack-table basis points.
    #[default(0)]
    pub stat_hit: i32, // Attack-table basis points.
    #[default(0)]
    pub stat_armor: i32,
    // Item contribution only; combat::effective_block_value adds Strength.
    #[default(0)]
    pub block_value: i32,
    #[default(false)]
    pub restores_power: bool,
    // Spell triggers: 0 = on use, 1 = on equip, 2 = chance on hit.
    #[default(0)]
    pub spellid_1: u32,
    #[default(0)]
    pub spelltrigger_1: u8,
    #[default(0)]
    pub spellid_2: u32,
    #[default(0)]
    pub spelltrigger_2: u8,
    #[default(0)]
    pub container_slots: u8,
    // Preserve raw sheath values; gtker variant names do not describe the rendered posture.
    #[default(0)]
    pub sheath: u8,
    #[default(0)]
    pub bonding: u8,
    #[default(0)]
    pub holy_res: i32,
    #[default(0)]
    pub fire_res: i32,
    #[default(0)]
    pub nature_res: i32,
    #[default(0)]
    pub frost_res: i32,
    #[default(0)]
    pub shadow_res: i32,
    #[default(0)]
    pub arcane_res: i32,
    #[default(0)]
    pub spellid_3: u32,
    #[default(0)]
    pub spelltrigger_3: u8,
    #[default(0)]
    pub spellid_4: u32,
    #[default(0)]
    pub spelltrigger_4: u8,
    #[default(0)]
    pub spellid_5: u32,
    #[default(0)]
    pub spelltrigger_5: u8,
    #[default(0)]
    pub required_skill: u32,
    #[default(0)]
    pub required_skill_rank: u32,
    #[default(0)]
    pub required_reputation_faction: u32,
    #[default(0)]
    pub required_reputation_rank: u32,
    // Zero means unlimited; the cap includes carried and banked copies.
    #[default(0)]
    pub max_count: u32,
    #[default(0)]
    pub item_flags: u32,
    #[default(0)]
    pub page_text: u32,
    #[default(0)]
    pub start_quest: u32,
    #[default(0)]
    pub bag_family: u32,
    #[default(1u32)]
    pub buy_count: u32,
    // Zero means no pet food; 1..=8 select a bit in pet_food_mask.
    #[default(0)]
    pub food_type: u8,
    // Imported -1 preserves every bit for item queries. Zero remains restrictive.
    #[default(ALL_PLAYABLE_CLASS_MASK)]
    pub allowed_class: u32,
    #[default(ALL_PLAYABLE_RACE_MASK)]
    pub allowed_race: u32,
    #[default(0)]
    pub random_property: u32,
    // Chance on Hit procs per minute for each spell slot; zero rolls the spell's proc chance.
    #[default(0.0f32)]
    pub spellppmrate_1: f32,
    #[default(0.0f32)]
    pub spellppmrate_2: f32,
    #[default(0.0f32)]
    pub spellppmrate_3: f32,
    #[default(0.0f32)]
    pub spellppmrate_4: f32,
    #[default(0.0f32)]
    pub spellppmrate_5: f32,
    #[default(0u32)]
    pub spellcategory_1: u32,
    #[default(0u32)]
    pub spellcategory_2: u32,
    #[default(0u32)]
    pub spellcategory_3: u32,
    #[default(0u32)]
    pub spellcategory_4: u32,
    #[default(0u32)]
    pub spellcategory_5: u32,
    #[default(0)]
    pub damage_school: u8,
    #[default(0u32)]
    pub lock_id: u32,
    // Copper an opened lootable item rolls between, as vmangos min_money_loot..max_money_loot.
    #[default(0u32)]
    pub money_min: u32,
    #[default(0u32)]
    pub money_max: u32,
    // vmangos SpellCharges per spell slot: negative is expendable, zero is unlimited.
    #[default(0i32)]
    pub spellcharges_1: i32,
    #[default(0i32)]
    pub spellcharges_2: i32,
    #[default(0i32)]
    pub spellcharges_3: i32,
    #[default(0i32)]
    pub spellcharges_4: i32,
    #[default(0i32)]
    pub spellcharges_5: i32,
    // The spell a Character must know to use the item, as vmangos required_spell.
    #[default(0u32)]
    pub required_spell: u32,
    // The honor rank a Character needs to use the item, as vmangos required_honor_rank.
    #[default(0u32)]
    pub required_honor_rank: u32,
    // Initial lifetime from item_template.duration. Zero means the item never expires.
    #[default(0u32)]
    pub duration_secs: u32,
    #[default(0u32)]
    pub extra_flags: u32,
    // Operator or Package override. Zero selects the imported game_item_wrapper row.
    #[default(0u32)]
    pub wrapped_gift: u32,
}

impl ItemTemplate {
    // ItemPrototype::HasSignature, applied by Spell::DoCreateItem.
    fn has_signature(&self) -> bool {
        const ITEM_FLAG_NO_CREATOR: u32 = 0x0002_0000;
        self.max_stack == 1
            && !matches!(self.class, 0 | 12)
            && self.item_flags & ITEM_FLAG_NO_CREATOR == 0
            && self.entry != 6948
    }

    pub(crate) fn blank(entry: u32, name: &str) -> Self {
        Self {
            name: name.to_string(),
            ..crate::world_rows::defaulted(entry)
        }
    }
}

#[table(
    accessor = game_item_instance,
    public,
    index(accessor = by_owner_guid, btree(columns = [owner_guid])),
    index(accessor = by_owner_slot, btree(columns = [owner_guid, slot]))
)]
#[derive(Clone)]
pub struct ItemInstance {
    #[primary_key]
    pub guid: u64,
    pub entry: u32,
    pub owner_identity: Identity,
    pub owner_guid: u64,
    pub slot: u8,
    pub stack_count: u32,
    pub durability: u32,
    pub created_at: Timestamp,
    #[default(0)]
    pub enchant_id: u32,
    #[default(false)]
    pub soulbound: bool,
    #[default(0)]
    pub random_property_id: u32,
    // ITEM_FIELD_ITEM_TEXT_ID; zero except on a Letter Copy.
    #[default(0u32)]
    pub item_text_id: u32,
    #[default(0u8)]
    pub bank_position: u8,
}

/// How the client's item push describes a new item: where it came from, whether it was created
/// and whether it prints a chat line.
#[derive(Clone, Copy)]
pub(crate) struct ItemPush {
    pub(crate) source: NewItemSource,
    pub(crate) creation_type: NewItemCreationType,
    pub(crate) alert_chat: NewItemChatAlert,
    /// False when the caller already sent the quest progress toast.
    pub(crate) quest_toast: bool,
}

impl ItemPush {
    pub(crate) const LOOTED: Self = Self {
        source: NewItemSource::Looted,
        creation_type: NewItemCreationType::Received,
        alert_chat: NewItemChatAlert::Show,
        quest_toast: true,
    };
    pub(crate) const TAKEN_FROM_LOOT: Self = Self {
        quest_toast: false,
        ..Self::LOOTED
    };
    pub(crate) const FROM_NPC: Self = Self {
        source: NewItemSource::FromNpc,
        creation_type: NewItemCreationType::Received,
        alert_chat: NewItemChatAlert::Show,
        quest_toast: true,
    };
    pub(crate) const SPELL_CREATED: Self = Self {
        source: NewItemSource::FromNpc,
        creation_type: NewItemCreationType::Created,
        alert_chat: NewItemChatAlert::Show,
        quest_toast: true,
    };
    pub(crate) const QUEST_REWARD: Self = Self {
        source: NewItemSource::FromNpc,
        creation_type: NewItemCreationType::Received,
        alert_chat: NewItemChatAlert::DoNotShow,
        quest_toast: true,
    };
}

impl ItemInstance {
    pub(crate) fn address(&self) -> ItemSlot {
        ItemSlot {
            slot: self.slot,
            bank_position: self.bank_position,
        }
    }

    pub(super) fn relocate(&mut self, address: ItemSlot) {
        self.slot = address.slot;
        self.bank_position = address.bank_position;
    }

    pub(crate) fn insert(ctx: &ReducerContext, row: Self) -> Self {
        Self::insert_as(ctx, row, Some(ItemPush::LOOTED))
    }

    /// Inserts a stack split off the character's own, without the item push or quest toast.
    pub(crate) fn insert_split(ctx: &ReducerContext, row: Self) -> Self {
        Self::insert_stack(ctx, row, None, None, &[])
    }

    pub(super) fn insert_as(ctx: &ReducerContext, row: Self, source: Option<ItemPush>) -> Self {
        Self::insert_grant(ctx, row, source, &[])
    }

    pub(super) fn insert_grant(
        ctx: &ReducerContext,
        row: Self,
        source: Option<ItemPush>,
        merged: &[u64],
    ) -> Self {
        // StoreNewItem sends the unsigned CREATE. DoCreateItem sets the
        // signature afterwards, so the client sees it in a separate update.
        let row = Self::insert_stack(ctx, row, source, None, merged);
        if source.is_some_and(|push| matches!(push.creation_type, NewItemCreationType::Created))
            && ctx
                .db
                .game_item_template()
                .entry()
                .find(row.entry)
                .is_some_and(|t| t.has_signature())
        {
            super::dynflags::store(
                ctx,
                super::dynflags::ItemDynFlags {
                    item_guid: row.guid,
                    owner_guid: row.owner_guid,
                    crafter_guid: row.owner_guid,
                    unlocked: false,
                    wrapped_entry: 0,
                    wrapped_unlocked: false,
                    gift_creator_guid: 0,
                },
            );
            crate::native::inventory::item_signed(ctx, &row);
        }
        delivery_changed(ctx, &row, DeliveryChange::Added(row.stack_count));
        row
    }

    pub(super) fn split_from(ctx: &ReducerContext, row: Self, original: u64) {
        Self::insert_stack(ctx, row, None, Some(original), &[]);
    }

    fn insert_stack(
        ctx: &ReducerContext,
        row: Self,
        source: Option<ItemPush>,
        original: Option<u64>,
        merged: &[u64],
    ) -> Self {
        let row = ctx.db.game_item_instance().insert(row);
        super::equipped::forget(row.owner_guid);
        crate::native::query::discovery::mark(ctx, row.entry);
        super::lifetime::inserted(ctx, &row, original.unwrap_or(row.guid));
        crate::native::inventory::item_changed(ctx, None, Some(&row), source, None, merged);
        written(ctx, None, Some(&row));
        row
    }

    /// A bag move changes only the stored address. The normal slot notification
    /// would look up the old container by its now reassigned equipment slot.
    pub(super) fn move_with_bag(
        mut self,
        ctx: &ReducerContext,
        target: super::inventory::BagTarget,
    ) {
        use super::inventory::BagTarget;

        let slot = match target {
            BagTarget::SameBag(slot) => slot,
            BagTarget::Replacement { old, new, position } => {
                let (bag, previous) = self.address().container().unwrap();
                crate::native::inventory::bag_replaced(ctx, &self, old, previous, new, position);
                ItemSlot::in_bag(bag, position).unwrap()
            }
        };
        if self.address() != slot {
            self.relocate(slot);
            let row = ctx.db.game_item_instance().guid().update(self);
            super::equipped::forget(row.owner_guid);
        }
    }

    pub(crate) fn update(self, ctx: &ReducerContext) -> Self {
        self.update_as(ctx, Some(ItemPush::LOOTED))
    }

    /// A split or merge redistributes an existing stack without changing delivery credit.
    pub(crate) fn update_merged(self, ctx: &ReducerContext) -> Self {
        self.update_stack(ctx, None, &[]).0
    }

    pub(super) fn update_as(self, ctx: &ReducerContext, source: Option<ItemPush>) -> Self {
        self.update_grant(ctx, source, &[])
    }

    pub(super) fn update_grant(
        self,
        ctx: &ReducerContext,
        source: Option<ItemPush>,
        merged: &[u64],
    ) -> Self {
        let (row, previous) = self.update_stack(ctx, source, merged);
        if let Some(old) = previous {
            if old.owner_guid != row.owner_guid || old.entry != row.entry {
                delivery_changed(ctx, &old, DeliveryChange::Removed(old.stack_count));
                delivery_changed(ctx, &row, DeliveryChange::Added(row.stack_count));
            } else if old.stack_count > row.stack_count {
                delivery_changed(
                    ctx,
                    &old,
                    DeliveryChange::Removed(old.stack_count - row.stack_count),
                );
            } else if old.stack_count < row.stack_count {
                delivery_changed(
                    ctx,
                    &row,
                    DeliveryChange::Added(row.stack_count - old.stack_count),
                );
            }
        }
        row
    }

    fn update_stack(
        self,
        ctx: &ReducerContext,
        source: Option<ItemPush>,
        merged: &[u64],
    ) -> (Self, Option<Self>) {
        let items = ctx.db.game_item_instance();
        let previous = items.guid().find(self.guid);
        let before = previous
            .as_ref()
            .and_then(|old| crate::native::inventory::before_move(ctx, old, &self));
        let row = items.guid().update(self);
        forget_owners(previous.as_ref(), &row);
        if let Some(old) = &previous {
            super::lifetime::changed(ctx, old, &row);
        }
        crate::native::inventory::item_changed(
            ctx,
            previous.as_ref(),
            Some(&row),
            source,
            before,
            merged,
        );
        written(ctx, previous.as_ref(), Some(&row));
        (row, previous)
    }

    pub(super) fn sell(
        self,
        ctx: &ReducerContext,
        remaining: Option<Self>,
        sold: &super::buyback::BuybackItem,
        evicted: Option<&super::buyback::BuybackItem>,
    ) {
        if let Some(remaining) = &remaining {
            ctx.db.game_item_instance().guid().update(remaining.clone());
            forget_owners(Some(&self), remaining);
        } else {
            ctx.db.game_item_instance().guid().delete(self.guid);
            super::equipped::forget(self.owner_guid);
            release_cast_item(ctx, &self);
        }
        // Sale preserves Petitions and pauses enchantments; see docs/schema.md when changing buyback.
        crate::native::inventory::item_sold(ctx, &self, remaining.as_ref(), sold, evicted);
        let change = match &remaining {
            Some(rest) => DeliveryChange::PartialSale(self.stack_count - rest.stack_count),
            None => DeliveryChange::Removed(self.stack_count),
        };
        delivery_changed(ctx, &self, change);
        written(ctx, Some(&self), remaining.as_ref());
    }

    pub(super) fn insert_restored(self, ctx: &ReducerContext) {
        let row = ctx.db.game_item_instance().insert(self);
        super::equipped::forget(row.owner_guid);
        crate::native::query::discovery::mark(ctx, row.entry);
        super::lifetime::inserted(ctx, &row, row.guid);
        crate::native::inventory::item_restored(ctx, &row, true, row.stack_count);
        delivery_changed(ctx, &row, DeliveryChange::Added(row.stack_count));
        written(ctx, None, Some(&row));
    }

    pub(super) fn update_restored(self, ctx: &ReducerContext) {
        let previous = ctx.db.game_item_instance().guid().find(self.guid);
        let row = ctx.db.game_item_instance().guid().update(self);
        forget_owners(previous.as_ref(), &row);
        let count = row
            .stack_count
            .saturating_sub(previous.as_ref().map_or(0, |item| item.stack_count));
        crate::native::inventory::item_restored(ctx, &row, false, count);
        delivery_changed(ctx, &row, DeliveryChange::Added(count));
        written(ctx, previous.as_ref(), Some(&row));
    }

    /// Deleting a worn item rewrites its owner's Character row; re-read a row held across it.
    pub(crate) fn delete(ctx: &ReducerContext, guid: u64) -> bool {
        Self::delete_for_exchange(ctx, guid, false)
    }

    pub(super) fn delete_for_exchange(ctx: &ReducerContext, guid: u64, slot_reused: bool) -> bool {
        let Some(row) = Self::remove_stack_inner(ctx, guid, slot_reused) else {
            return false;
        };
        delivery_changed(ctx, &row, DeliveryChange::Removed(row.stack_count));
        true
    }

    /// A merge removes the emptied stack without taking its units from the owner.
    pub(super) fn remove_stack(ctx: &ReducerContext, guid: u64) -> Option<Self> {
        Self::remove_stack_inner(ctx, guid, false)
    }

    fn remove_stack_inner(ctx: &ReducerContext, guid: u64, slot_reused: bool) -> Option<Self> {
        let items = ctx.db.game_item_instance();
        let previous = items.guid().find(guid);
        items.guid().delete(guid);
        if let Some(row) = &previous {
            super::equipped::forget(row.owner_guid);
        }
        super::lifetime::forget(ctx, guid);
        if let Some(item) = previous
            .as_ref()
            .filter(|item| super::equip::equipped(item))
        {
            super::properties::temporary_defense_changed(
                ctx,
                item,
                super::temporary_enchant_id(ctx, guid),
                0,
            );
        }
        super::forget_temporary_enchantment(ctx, guid);
        super::spell_charges::forget_item(ctx, guid);
        super::dynflags::forget_item(ctx, guid);
        crate::loot::forget_item_loot(ctx, guid);
        if let Some(row) = &previous {
            release_cast_item(ctx, row);
            crate::native::realm_petition::item_removed(ctx, row);
            if slot_reused {
                crate::native::inventory::destroy_replaced_stack(ctx, row);
            } else {
                crate::native::inventory::item_changed(ctx, Some(row), None, None, None, &[]);
            }
            written(ctx, Some(row), None);
        }
        previous
    }
}

// A row write drops the equipped summaries of the Item's owners before anything reads them.
fn forget_owners(previous: Option<&ItemInstance>, current: &ItemInstance) {
    if let Some(previous) = previous {
        super::equipped::forget(previous.owner_guid);
    }
    super::equipped::forget(current.owner_guid);
}

fn written(ctx: &ReducerContext, previous: Option<&ItemInstance>, current: Option<&ItemInstance>) {
    super::equip::changed(ctx, previous, current);
    super::properties::defense_changed(ctx, previous, current);
    if let Some(previous) = previous {
        crate::trade::offered_item_written(ctx, previous, current);
    }
}

/// vmangos `Player::InterruptSpellsWithCastItem`: a timed cast stops, a channel forgets the item.
fn release_cast_item(ctx: &ReducerContext, item: &ItemInstance) {
    let pending = ctx.db.game_pending_cast();
    let Some(mut cast) = pending
        .by_caster()
        .filter(&item.owner_guid)
        .find(|cast| cast.cast_item_guid == item.guid)
    else {
        return;
    };
    let channeled = ctx
        .db
        .game_spell()
        .spell_id()
        .find(cast.spell_id)
        .is_some_and(|spell| spell.cast_flags & crate::spell::CAST_FLAG_CHANNELED != 0);
    if channeled {
        cast.cast_item_guid = 0;
        if cast.item_target_guid == item.guid {
            cast.item_target_guid = 0;
        }
        pending.scheduled_id().update(cast);
    } else {
        crate::spell::interrupt_cast(ctx, item.owner_guid);
    }
}

crate::character_owned!(delete, fn sweep_delete_game_item_instance(ctx, character_guid) {
    let items = ctx.db.game_item_instance();
    for r in items.by_owner_guid().filter(&character_guid).collect::<Vec<_>>() {
        crate::ItemInstance::delete(ctx, r.guid);
    }
});
// Transfer preserves item GUIDs; legacy formats still need collision checks.
crate::character_owned!(transfer, fn sweep_transfer_game_item_instance(ctx, character_guid, io) {
    crate::transfer::move_rows(
        ctx,
        io,
        || ctx.db.game_item_instance().by_owner_guid().filter(&character_guid).collect::<Vec<_>>(),
        |ctx: &ReducerContext, row: ItemInstance| {
            let row = ctx.db.game_item_instance().insert(row);
            super::equipped::forget(row.owner_guid);
            crate::native::query::discovery::mark(ctx,row.entry);
        },
    );
});

pub(crate) fn item_in_slot(
    ctx: &ReducerContext,
    owner_guid: u64,
    slot: impl Into<ItemSlot>,
) -> Option<ItemInstance> {
    let address = slot.into();
    ctx.db
        .game_item_instance()
        .by_owner_slot()
        .filter((owner_guid, address.slot))
        .find(|item| item.bank_position == address.bank_position)
}

pub(crate) fn slot_occupied(ctx: &ReducerContext, owner_guid: u64, slot: u8) -> bool {
    item_in_slot(ctx, owner_guid, slot).is_some()
}

pub(crate) fn items_in_slots(
    ctx: &ReducerContext,
    owner_guid: u64,
    slots: std::ops::RangeInclusive<u8>,
) -> impl Iterator<Item = ItemInstance> + '_ {
    ctx.db
        .game_item_instance()
        .by_owner_slot()
        .filter((owner_guid, slots))
}

/// The Items in `owner_guid`'s equipment slots, 0 to 18.
pub(crate) fn equipped_items(
    ctx: &ReducerContext,
    owner_guid: u64,
) -> impl Iterator<Item = ItemInstance> + '_ {
    items_in_slots(ctx, owner_guid, 0..=super::equip_slot::END)
}

pub(crate) fn item_is_broken(tmpl: &ItemTemplate, inst: &ItemInstance) -> bool {
    tmpl.max_durability > 0 && inst.durability == 0
}

#[table(accessor = game_npc_vendor, public, index(accessor = by_vendor, btree(columns = [creature_entry])))]
pub struct NpcVendor {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub creature_entry: u32,
    pub item_entry: u32,
    pub slot: u32,
    pub max_count: u32, // Zero means unlimited stock.
    #[default(0u32)]
    pub restock_seconds: u32,
    #[default(0u32)]
    pub stock_flags: u32,
    /// vmangos `npc_vendor.condition_id`, held by the buyer with the vendor as source; 0 for none.
    #[default(0u32)]
    pub condition_id: u32,
    /// Gossip can offer npc_vendor_template independently of this creature's own items.
    #[default(false)]
    pub from_template: bool,
}

#[table(accessor = game_vendor_stock, index(accessor = by_vendor, btree(columns = [vendor_guid])))]
pub struct VendorStock {
    #[primary_key]
    pub key: u128,
    pub vendor_guid: u64,
    pub count: u32,
    pub last_increment_seconds: i64,
    pub restock_seconds: u32,
}

#[table(accessor = game_vendor_stock_runtime)]
pub struct VendorStockRuntime {
    #[primary_key]
    pub id: u8,
    pub runtime_id: u128,
}

crate::outside_table_catalog!(game_vendor_stock, game_vendor_stock_runtime);

/// One page of a book, plaque or letter, as vmangos `page_text` holds it; a chain follows
/// `next_page` until it is 0.
#[table(accessor = game_page_text)]
pub struct PageText {
    #[primary_key]
    pub page_id: u32,
    pub text: String,
    pub next_page: u32,
}

crate::outside_table_catalog!(game_page_text);

/// A wrapping paper and the gift it makes, as vmangos `item_template.wrapped_gift`.
#[table(accessor = game_item_wrapper)]
pub struct ItemWrapper {
    #[primary_key]
    pub entry: u32,
    pub gift_entry: u32,
}

crate::outside_table_catalog!(game_item_wrapper);

#[table(accessor = game_item_required_target, index(accessor = by_item, btree(columns = [item_entry])))]
pub struct ItemRequiredTarget {
    #[primary_key]
    pub id: u32,
    pub item_entry: u32,
    pub creature_entry: u32,
    pub dead: bool,
}

crate::outside_table_catalog!(game_item_required_target);

/// Client-facing fields that gameplay aggregates or does not need on the hot item path.
#[table(accessor = game_item_query)]
pub struct ItemQuery {
    #[primary_key]
    pub entry: u32,
    pub description: String,
    pub page_language: u32,
    pub page_material: u32,
    pub material: i32,
    pub required_city_rank: u32,
    pub ammo_type: u32,
    pub range_mod: f32,
    pub area_bound: u32,
    pub map_bound: u32,
    pub stat_types: Vec<u8>,
    pub stat_values: Vec<i32>,
    pub damage_min: Vec<f32>,
    pub damage_max: Vec<f32>,
    pub damage_school: Vec<u8>,
    pub cooldowns: Vec<i32>,
    pub category_cooldowns: Vec<i32>,
}

crate::outside_table_catalog!(game_item_query);

/// An item that belongs to an item set, as vmangos `item_template.set_id`.
#[table(accessor = game_item_set_item)]
pub struct ItemSetItem {
    #[primary_key]
    pub entry: u32,
    pub set_id: u32,
}

/// An `ItemSet.dbc` bonus: `spell_id` holds while `item_count` Items of the set are worn.
#[table(
    accessor = game_item_set_bonus,
    index(accessor = by_set, btree(columns = [set_id])),
    index(accessor = by_spell, btree(columns = [spell_id]))
)]
pub struct ItemSetBonus {
    #[primary_key]
    pub id: u32,
    pub set_id: u32,
    pub spell_id: u32,
    pub item_count: u8,
    pub required_skill: u32,
    pub required_skill_rank: u32,
}

crate::outside_table_catalog!(game_item_set_item, game_item_set_bonus);

// DurabilityCosts.dbc: one repair price multiplier per item level and column.
// Column 0..=20 is a weapon subclass and 21..=28 an armor subclass; id is item_level * 32 + column.
#[table(accessor = game_durability_cost, index(accessor = by_level_multiplier, btree(columns = [item_level, multiplier_id])))]
pub struct DurabilityCost {
    #[primary_key]
    pub id: u32,
    pub item_level: u32,
    pub multiplier_id: u8,
    pub cost: u32,
}

// DurabilityQuality.dbc: an item quality reads row (quality + 1) * 2.
#[table(accessor = game_durability_quality)]
pub struct DurabilityQuality {
    #[primary_key]
    pub id: u32,
    pub quality_mod: f32,
}

crate::outside_table_catalog!(game_durability_cost, game_durability_quality);

#[table(accessor = game_character_buyback, index(accessor = by_player_guid, btree(columns = [player_guid])))]
pub struct BuybackEntry {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub player_guid: u64,
    pub item_entry: u32,
    pub stack_count: u32,
    pub price: u32, // Copper paid at sell time.
    // Buyback must preserve an already-bound BoE item independently of template binding.
    #[default(false)]
    pub soulbound: bool,
    #[default(0)]
    pub random_property_id: u32,
}

crate::character_owned!(delete, fn sweep_delete_game_character_buyback(ctx, character_guid) {
    let buybacks = ctx.db.game_character_buyback();
    for r in buybacks.by_player_guid().filter(&character_guid).collect::<Vec<_>>() {
        buybacks.id().delete(r.id);
    }
});
// Legacy snapshots cannot restore an Item identity; see docs/schema.md when upgrading buyback.
crate::character_owned!(not_transported, fn sweep_transfer_game_character_buyback());

#[test]
fn only_eligible_nonstackable_products_bear_the_crafters_signature() {
    let mut template = ItemTemplate::blank(123, "Craft");
    template.max_stack = 1;
    template.class = 4;
    assert!(template.has_signature());
    template.max_stack = 2;
    assert!(!template.has_signature());
    template.max_stack = 1;
    for class in [0, 12] {
        template.class = class;
        assert!(!template.has_signature());
    }
    template.class = 4;
    template.item_flags = 0x20000;
    assert!(!template.has_signature());
    template.item_flags = 0;
    template.entry = 6948;
    assert!(!template.has_signature());
}
