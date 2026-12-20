use crate::actor::{ActionRefusal, ActionRefusalKind};
use spacetimedb::{ReducerContext, Timestamp};

use super::inventory::{
    fill_slots, free_ordinary_slots, in_named_bag, is_carried_slot, is_keyring_slot, item_fits_bag,
    placement_in, stack_in, Placement, BAG_FAMILY_KEYS,
};
use super::ItemPush;
use super::{allocate_item_guids, binds_on_grant, merge_amount, select_property};
use crate::{game_item_instance, game_item_template, ItemInstance, ItemTemplate};

// A final stack count alone cannot describe a payment followed by a refill.
// Record only changed stacks at each step, before any live inventory writes.
fn changed_stacks(items: &[ItemInstance], counts: &mut Vec<u32>) -> Vec<(usize, ItemInstance)> {
    counts.resize(items.len(), 0);
    items
        .iter()
        .zip(counts)
        .enumerate()
        .filter_map(|(index, (item, count))| {
            if *count == item.stack_count {
                return None;
            }
            *count = item.stack_count;
            Some((index, item.clone()))
        })
        .collect()
}

struct Grant {
    receipt: (ItemInstance, u32),
    writes: Vec<(usize, ItemInstance)>,
    merged_into: Option<usize>,
}

// Refusals leave items unchanged; GUID reservations may still advance the range.
pub(crate) fn exchange_items(
    ctx: &ReducerContext,
    character_guid: u64,
    consumed: &[(u32, u32)],
    granted: &[(u32, u32)],
    push: ItemPush,
    before_write: impl FnOnce(),
) -> Result<(), ActionRefusal> {
    let _ = crate::helpers::live_entity(ctx, character_guid)
        .map_err(|_| "player not in world".to_string())?;
    let mut plan = ItemStoragePlan::read(ctx, character_guid);
    let mut counts = plan.items.iter().map(|item| item.stack_count).collect();
    let mut payments = Vec::new();
    for &(entry, count) in consumed {
        plan.consume_untraded(ctx, entry, count)?;
        let mut spent = changed_stacks(&plan.items, &mut counts);
        spent.sort_by_key(|(_, item)| consumption_order(item.slot));
        payments.extend(spent);
    }
    let mut grants = Vec::with_capacity(granted.len());
    for &(entry, count) in granted {
        let template = ctx
            .db
            .game_item_template()
            .entry()
            .find(entry)
            .ok_or_else(|| format!("no such item {entry}"))?;
        let count = count.max(1);
        let last = plan
            .plan_grant(
                &template,
                count,
                false,
                None,
                || select_property(ctx, &template),
                |items, property| {
                    placement_in(ctx, character_guid, items, &template, Some(property))
                },
            )?
            .expect("a nonempty grant has a destination");
        // SendNewItem describes the final destination of the whole grant,
        // even if it filled several stacks or a later grant adds to it.
        grants.push(Grant {
            receipt: (plan.items[last].clone(), count),
            // A final merge destroys one temporary item, even if the
            // destination was itself created by an earlier reward.
            merged_into: (last < counts.len()).then_some(last),
            writes: changed_stacks(&plan.items, &mut counts),
        });
    }

    let mut guids = plan.reserve_guids(ctx, false)?.into_iter();
    before_write();
    for (_, item) in payments {
        if item.stack_count == 0 {
            let reused = item.slot >= 23
                && plan.items[plan.original_stacks.len()..]
                    .iter()
                    .any(|new| new.address() == item.address());
            ItemInstance::delete_for_exchange(ctx, item.guid, reused);
        } else {
            item.update_grant(ctx, None, &[]);
        }
    }
    for grant in grants {
        let receipt = std::slice::from_ref(&grant.receipt);
        crate::native::inventory::exchange_progress(ctx, character_guid, receipt);
        for (index, mut item) in grant.writes {
            let guid = &mut plan.items[index].guid;
            if *guid == 0 {
                *guid = guids.next().expect("reserved new stack");
                item.guid = *guid;
                ItemInstance::insert_grant(ctx, item, None, &[]);
            } else {
                item.guid = *guid;
                let merged = (grant.merged_into == Some(index))
                    .then(|| guids.next().expect("reserved merge"));
                item.update_grant(ctx, None, merged.as_slice());
            }
        }
        crate::native::inventory::exchange_receipts(ctx, character_guid, receipt, push);
    }
    debug_assert_eq!(guids.len(), 0);
    Ok(())
}

pub(super) fn consume_item_stacks(
    items: &mut [ItemInstance],
    entry: u32,
    count: u32,
) -> Result<(), ActionRefusal> {
    consume_matching_stacks(items, entry, count, |_| true)
}

/// Consumes like [`consume_item_stacks`] but takes from `spared` stacks only for what the others
/// cannot cover. A refusal leaves every stack unchanged.
pub(super) fn consume_item_stacks_sparing(
    items: &mut [ItemInstance],
    entry: u32,
    count: u32,
    spared: impl Fn(&ItemInstance) -> bool,
) -> Result<(), ActionRefusal> {
    let carried = |item: &&ItemInstance| is_carried_slot(item.slot) && item.entry == entry;
    let total: u64 = items
        .iter()
        .filter(carried)
        .map(|item| u64::from(item.stack_count))
        .sum();
    if total < u64::from(count) {
        return Err(format!("missing {} of item {entry}", u64::from(count) - total).into());
    }
    let unspared: u64 = items
        .iter()
        .filter(carried)
        .filter(|item| !spared(item))
        .map(|item| u64::from(item.stack_count))
        .sum();
    let from_unspared = count.min(u32::try_from(unspared).unwrap_or(u32::MAX));
    consume_matching_stacks(items, entry, from_unspared, |item| !spared(item))?;
    consume_matching_stacks(items, entry, count - from_unspared, spared)
}

// vmangos Player::DestroyItemCount, d9173eca: backpack, keyring and bag contents before equipment.
pub(crate) fn consumption_order(slot: u8) -> (u8, u8, u8) {
    match slot {
        23..=38 => (0, 0, slot),
        81..=112 => (1, 0, slot),
        _ => lyracore_shared::item::bag_content_parts(slot)
            .map_or((3, 0, slot), |(bag_slot, position)| (2, bag_slot, position)),
    }
}

fn consume_matching_stacks(
    items: &mut [ItemInstance],
    entry: u32,
    mut count: u32,
    usable: impl Fn(&ItemInstance) -> bool,
) -> Result<(), ActionRefusal> {
    let mut matching: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| is_carried_slot(item.slot) && item.entry == entry && usable(item))
        .map(|(index, _)| index)
        .collect();
    let available: u64 = matching
        .iter()
        .map(|&index| u64::from(items[index].stack_count))
        .sum();
    if available < u64::from(count) {
        return Err(format!("missing {} of item {entry}", u64::from(count) - available).into());
    }
    matching.sort_by_key(|&index| consumption_order(items[index].slot));
    for index in matching {
        let item = &mut items[index];
        let take = count.min(item.stack_count);
        item.stack_count -= take;
        count -= take;
        if count == 0 {
            break;
        }
    }
    Ok(())
}

// Reserve every new GUID before committing any inventory change.
pub(crate) struct ItemStoragePlan {
    character_guid: u64,
    created_at: Timestamp,
    items: Vec<ItemInstance>,
    original_stacks: Vec<(u8, u32, bool)>,
    // Player::_StoreItem destroys the original on a final merge. Earlier
    // partial destinations take copies and never destroy the original.
    merged: std::collections::BTreeMap<usize, usize>,
}

impl ItemStoragePlan {
    pub(crate) fn read(ctx: &ReducerContext, character_guid: u64) -> Self {
        Self::new(
            character_guid,
            crate::time::now(ctx),
            ctx.db
                .game_item_instance()
                .by_owner_guid()
                .filter(&character_guid)
                .collect(),
        )
    }

    fn new(character_guid: u64, created_at: Timestamp, mut items: Vec<ItemInstance>) -> Self {
        items.sort_by_key(|item| item.slot);
        let original_stacks = items
            .iter()
            .map(|item| (item.slot, item.stack_count, item.soulbound))
            .collect();
        Self {
            character_guid,
            created_at,
            items,
            original_stacks,
            merged: Default::default(),
        }
    }

    pub(crate) fn consume(&mut self, entry: u32, count: u32) -> Result<(), ActionRefusal> {
        consume_item_stacks(&mut self.items, entry, count)
    }

    /// Consumes like [`Self::consume`] but skips stacks offered in a Trade Session.
    pub(crate) fn consume_untraded(
        &mut self,
        ctx: &ReducerContext,
        entry: u32,
        count: u32,
    ) -> Result<(), ActionRefusal> {
        let character_guid = self.character_guid;
        consume_matching_stacks(&mut self.items, entry, count, |item| {
            !crate::trade::item_is_offered(ctx, character_guid, item.guid)
        })
    }

    // Player::DestroyItemCount removes what is available and skips stacks in trade.
    pub(crate) fn destroy_up_to(&mut self, ctx: &ReducerContext, entry: u32, count: u32) {
        let offered = crate::trade::offered_items(ctx, self.character_guid);
        let usable = |item: &ItemInstance| !offered.contains(&item.guid);
        let available = self
            .items
            .iter()
            .filter(|item| item.entry == entry && is_carried_slot(item.slot) && usable(item))
            .fold(0u32, |total, item| total.saturating_add(item.stack_count));
        consume_matching_stacks(&mut self.items, entry, count.min(available), usable)
            .expect("count capped to matching untraded stacks");
    }

    pub(crate) fn owned_count(&self, entry: u32) -> u32 {
        self.items
            .iter()
            .filter(|item| item.entry == entry)
            .map(|item| item.stack_count)
            .fold(0, u32::saturating_add)
    }

    pub(crate) fn remove_starter(&mut self, guid: u64) -> Result<(), ActionRefusal> {
        let item = self
            .items
            .iter_mut()
            .find(|item| item.guid == guid && item.stack_count > 0)
            .ok_or_else(|| ActionRefusal::from(format!("quest starter {guid} is gone")))?;
        item.stack_count = 0;
        Ok(())
    }

    pub(crate) fn use_up_one(&mut self, item_guid: u64) -> Result<(), ActionRefusal> {
        let item = self
            .items
            .iter_mut()
            .find(|item| item.guid == item_guid && item.stack_count > 0)
            .ok_or_else(|| ActionRefusal::from(format!("item {item_guid} is gone")))?;
        item.stack_count -= 1;
        Ok(())
    }

    /// StoreNewItem completes all stack writes before NotifyItemRemoved.
    /// SendNewItem then describes the whole grant at its final destination.
    pub(crate) fn store_loot(
        mut self,
        ctx: &ReducerContext,
        template: &ItemTemplate,
        count: u32,
        property: u32,
        notify_removed: impl FnOnce(),
    ) -> Result<(), ActionRefusal> {
        let owner = self.character_guid;
        let last = self
            .grant_destination(ctx, template, count, false, Some(property))?
            .expect("loot grants at least one item");
        let receipt = [(self.items[last].clone(), count)];
        self.commit_planned(ctx, None, false, None, || {
            crate::native::inventory::exchange_progress(ctx, owner, &receipt);
        })?;
        notify_removed();
        crate::native::inventory::exchange_receipts(ctx, owner, &receipt, ItemPush::LOOTED);
        Ok(())
    }

    pub(crate) fn grant(
        &mut self,
        ctx: &ReducerContext,
        template: &ItemTemplate,
        count: u32,
        force_soulbound: bool,
        preselected_property: Option<u32>,
    ) -> Result<(), ActionRefusal> {
        self.grant_destination(ctx, template, count, force_soulbound, preselected_property)
            .map(drop)
    }

    fn grant_destination(
        &mut self,
        ctx: &ReducerContext,
        template: &ItemTemplate,
        count: u32,
        force_soulbound: bool,
        preselected_property: Option<u32>,
    ) -> Result<Option<usize>, ActionRefusal> {
        let character_guid = self.character_guid;
        self.plan_grant(
            template,
            count,
            force_soulbound,
            preselected_property,
            || select_property(ctx, template),
            |items, property| placement_in(ctx, character_guid, items, template, Some(property)),
        )
    }

    /// Spell::DoCreateItem rolls independently of CheckItems. Only the part of
    /// that roll that fits is stored, up to a single stack.
    pub(crate) fn create_item(
        &mut self,
        ctx: &ReducerContext,
        entry: u32,
        points: i32,
    ) -> Result<(), ActionRefusal> {
        let template = ctx
            .db
            .game_item_template()
            .entry()
            .find(entry)
            .ok_or_else(|| ActionRefusal::from(format!("no such item {entry}")))?;
        let property = select_property(ctx, &template)?;
        let placement = placement_in(
            ctx,
            self.character_guid,
            &self.items,
            &template,
            Some(property),
        );
        self.plan_creation(&template, points.max(1) as u32, property, placement)
    }

    fn plan_creation(
        &mut self,
        template: &ItemTemplate,
        count: u32,
        property: u32,
        placement: Placement,
    ) -> Result<(), ActionRefusal> {
        let stack = template.max_stack.max(1);
        let mut count = count.min(stack);
        if template.max_count != 0 {
            let room = template
                .max_count
                .saturating_sub(self.owned_count(template.entry));
            count = count.min(room);
        }
        if placement.empty.is_empty() {
            let excess =
                self.stacks_in(&placement.partial)
                    .into_iter()
                    .fold(count, |left, index| {
                        left.saturating_sub(stack.saturating_sub(self.items[index].stack_count))
                    });
            count -= excess;
        }
        // Preserve the ordinary refusal when even one copy cannot fit.
        self.plan_grant(
            template,
            count.max(1),
            false,
            Some(property),
            || Ok(property),
            |_, _| placement,
        )
        .map(|_| ())
    }

    /// vmangos `Player::CanStoreNewItem`: whether `count` new items fit, drawing no Random Property.
    pub(crate) fn can_store_new(
        mut self,
        ctx: &ReducerContext,
        template: &ItemTemplate,
        count: u32,
    ) -> Result<(), lyracore_shared::item::ItemRefusal> {
        use lyracore_shared::item::ItemRefusal;
        self.grant(ctx, template, count, false, Some(0))
            .map_err(|refusal| match refusal.kind {
                ActionRefusalKind::DuplicateItem => ItemRefusal::CantCarryMore,
                _ => ItemRefusal::InventoryFull,
            })
    }

    /// The size of vmangos `CanStoreNewItem`'s `dest`: the stacks `count` new items would fill.
    pub(crate) fn positions_for_new(
        mut self,
        ctx: &ReducerContext,
        template: &ItemTemplate,
        count: u32,
    ) -> Result<usize, ActionRefusal> {
        self.grant(ctx, template, count, false, Some(0))?;
        let topped_up = self
            .items
            .iter()
            .zip(&self.original_stacks)
            .filter(|(item, original)| item.stack_count != original.1)
            .count();
        Ok(topped_up + self.items.len() - self.original_stacks.len())
    }

    pub(crate) fn free_ordinary_slots(&self, ctx: &ReducerContext) -> usize {
        free_ordinary_slots(ctx, &self.items).len()
    }

    // Player::_CanTakeMoreSimilarItems counts copies in the bank too.
    fn check_limit(&self, template: &ItemTemplate, count: u32) -> Result<(), ActionRefusal> {
        if template.max_count == 0 {
            return Ok(());
        }
        let owned_count: u64 = self
            .items
            .iter()
            .filter(|item| item.entry == template.entry)
            .map(|item| u64::from(item.stack_count))
            .sum();
        if owned_count + u64::from(count) > u64::from(template.max_count) {
            return Err(ActionRefusal::new(
                ActionRefusalKind::DuplicateItem,
                format!(
                    "unique item limit {} for item {}",
                    template.max_count, template.entry
                ),
            ));
        }
        Ok(())
    }

    pub(crate) fn purchase(
        &mut self,
        ctx: &ReducerContext,
        template: &ItemTemplate,
        count: u32,
        bag: u8,
        slot: u8,
    ) -> Result<u8, super::economy::BuyRefusal> {
        use lyracore_protocol::messages::vanilla::InventoryResult;
        if bag == 255 && !((0..39).contains(&slot) || (81..113).contains(&slot) || slot == 255) {
            return Err(InventoryResult::ItemDoesntGoToSlot.into());
        }
        if bag == 255 && slot < 23 && count != 1 {
            return Err(InventoryResult::ItemCantBeEquipped.into());
        }
        self.check_limit(template, count)
            .map_err(|_| InventoryResult::CantCarryMoreOfThis)?;
        if bag == 255 && slot < 23 {
            self.purchase_equipment(ctx, template, slot)
        } else {
            self.purchase_inventory(ctx, template, count, bag, slot)
        }
    }

    fn purchase_equipment(
        &mut self,
        ctx: &ReducerContext,
        template: &ItemTemplate,
        slot: u8,
    ) -> Result<u8, super::economy::BuyRefusal> {
        use lyracore_protocol::messages::vanilla::InventoryResult;
        crate::helpers::live_entity(ctx, self.character_guid)?;
        super::inventory::validate_equipment(ctx, self.character_guid, template, slot, None)
            .map_err(|result| super::economy::BuyRefusal::Equipment {
                result,
                required_level: template.required_level,
            })?;
        if self.items.iter().any(|item| item.slot == slot) {
            return Err(InventoryResult::ItemCantBeEquipped.into());
        }
        if slot == 16
            && matches!(template.inventory_type, 13 | 22)
            && !crate::spell::knows_spell(
                ctx,
                self.character_guid,
                lyracore_shared::constants::dual_wield::SPELL_ID,
            )
        {
            return Err(InventoryResult::CantDualWield.into());
        }
        if slot == 16
            && self
                .items
                .iter()
                .find(|item| item.slot == 15)
                .and_then(|item| ctx.db.game_item_template().entry().find(item.entry))
                .is_some_and(|main| main.inventory_type == 17)
        {
            return Err(InventoryResult::CantEquipWithTwohanded.into());
        }
        self.items.push(self.new_stack(
            template,
            slot,
            1,
            select_property(ctx, template)?,
            binds_on_grant(template.bonding) || super::rules::binds_on_equip(template.bonding),
        ));
        if template.inventory_type == 17 {
            if let Some(offhand) =
                super::inventory::displaced_off_hand(ctx, self.items.clone(), &[Some(0), None])
                    .map_err(|_| InventoryResult::InventoryFull)?
            {
                self.items
                    .iter_mut()
                    .find(|item| item.guid == offhand.guid)
                    .expect("the off-hand item belongs to the plan")
                    .slot = offhand.slot;
            }
        }
        Ok(slot)
    }

    fn purchase_inventory(
        &mut self,
        ctx: &ReducerContext,
        template: &ItemTemplate,
        count: u32,
        bag: u8,
        slot: u8,
    ) -> Result<u8, super::economy::BuyRefusal> {
        use lyracore_protocol::messages::vanilla::InventoryResult;
        let property = select_property(ctx, template)?;
        let slots = self.purchase_slots(ctx, template, bag, slot)?;
        let destinations = fill_slots(
            slots,
            |slot| stack_in(&self.items, slot),
            count,
            template.max_stack,
        )
        .ok_or(InventoryResult::InventoryFull)?;
        let last_slot = destinations.last().ok_or(InventoryResult::InventoryFull)?.0;
        for (slot, count) in destinations {
            self.add_stack(
                template,
                slot,
                count,
                property,
                binds_on_grant(template.bonding),
            );
        }
        Ok(last_slot)
    }

    fn purchase_slots(
        &self,
        ctx: &ReducerContext,
        template: &ItemTemplate,
        bag: u8,
        slot: u8,
    ) -> Result<Vec<u8>, super::economy::BuyRefusal> {
        use lyracore_protocol::{codec, messages::vanilla::InventoryResult};
        let explicit = if bag == 255 {
            if is_keyring_slot(slot)
                && template.bag_family != BAG_FAMILY_KEYS
                && !self.items.iter().any(|item| item.slot == slot)
            {
                return Err(InventoryResult::ItemDoesntGoIntoBag2.into());
            }
            (slot != 255).then_some(slot)
        } else {
            let bag_item = self
                .items
                .iter()
                .find(|item| item.slot == bag)
                .ok_or(InventoryResult::IntBagError)?;
            let bag_template = ctx
                .db
                .game_item_template()
                .entry()
                .find(bag_item.entry)
                .ok_or(InventoryResult::IntBagError)?;
            let occupied = codec::inventory_slot(bag, slot)
                .is_some_and(|slot| self.items.iter().any(|item| item.slot == slot));
            if !occupied && slot != 255 && slot >= bag_template.container_slots {
                return Err(InventoryResult::IntBagError.into());
            }
            if !occupied && !item_fits_bag(template, &bag_template) {
                return Err(InventoryResult::ItemDoesntGoIntoBag2.into());
            }
            if slot == 255 {
                None
            } else {
                Some(codec::inventory_slot(bag, slot).ok_or(InventoryResult::IntBagError)?)
            }
        };
        if let Some(slot) = explicit {
            if let Some(current) = self.items.iter().find(|item| item.slot == slot) {
                if current.entry != template.entry
                    || current.stack_count >= template.max_stack.max(1)
                {
                    return Err(InventoryResult::ItemCantStack.into());
                }
                // vmangos Item::CanBeMergedPartlyWith.
                if current.guid != 0 && crate::loot::has_generated_loot(ctx, current.guid) {
                    return Err(InventoryResult::AlreadyLooted.into());
                }
            }
        }
        let placement = placement_in(ctx, self.character_guid, &self.items, template, None);
        Ok(explicit
            .into_iter()
            .chain(placement.named_first(|slot| in_named_bag(bag, slot)))
            .collect())
    }

    fn add_stack(
        &mut self,
        template: &ItemTemplate,
        slot: u8,
        count: u32,
        property: u32,
        soulbound: bool,
    ) {
        if let Some(item) = self
            .items
            .iter_mut()
            .find(|item| item.slot == slot && item.stack_count > 0)
        {
            item.stack_count += count;
            item.soulbound |= soulbound;
        } else {
            self.items
                .push(self.new_stack(template, slot, count, property, soulbound));
        }
    }

    fn new_stack(
        &self,
        template: &ItemTemplate,
        slot: u8,
        count: u32,
        random_property_id: u32,
        soulbound: bool,
    ) -> ItemInstance {
        ItemInstance {
            guid: 0,
            entry: template.entry,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            owner_guid: self.character_guid,
            slot,
            stack_count: count,
            durability: template.max_durability,
            created_at: self.created_at,
            enchant_id: 0,
            soulbound,
            random_property_id,
            bank_position: 0,
            item_text_id: 0,
        }
    }

    // Returns whether a restored attachment or buyback item keeps its GUID after stacking.
    pub(crate) fn restore(
        &mut self,
        ctx: &ReducerContext,
        template: &ItemTemplate,
        item: &ItemInstance,
    ) -> Result<bool, ActionRefusal> {
        let owner = self.character_guid;
        self.plan_restore(template, item, |items| {
            // vmangos Item::CanBeMergedPartlyWith compares no random property.
            placement_in(ctx, owner, items, template, None)
        })
    }

    fn plan_restore(
        &mut self,
        template: &ItemTemplate,
        item: &ItemInstance,
        placement: impl FnOnce(&[ItemInstance]) -> Placement,
    ) -> Result<bool, ActionRefusal> {
        self.check_limit(template, item.stack_count)?;
        let max_stack = template.max_stack.max(1);
        let placement = placement(&self.items);
        let partials = self.stacks_in(&placement.partial);
        let mut count = item.stack_count;
        let remaining = partials.iter().fold(count, |left, &index| {
            left.saturating_sub(max_stack - self.items[index].stack_count)
        });
        let new_stacks = remaining.div_ceil(max_stack) as usize;
        let slots = placement.empty;
        if new_stacks > slots.len() {
            return Err(ActionRefusal::new(
                ActionRefusalKind::InventoryFull,
                lyracore_shared::mail::INVENTORY_FULL,
            ));
        }
        for index in partials {
            let current = &mut self.items[index];
            let add = merge_amount(count, current.stack_count, max_stack);
            current.stack_count += add;
            current.soulbound |= binds_on_grant(template.bonding);
            count -= add;
            if count == 0 {
                break;
            }
        }
        for (index, slot) in slots.into_iter().take(new_stacks).enumerate() {
            let last = index + 1 == new_stacks;
            let mut restored = item.clone();
            restored.slot = slot;
            restored.stack_count = count.min(max_stack);
            restored.soulbound |= binds_on_grant(template.bonding);
            if !last {
                restored.guid = 0;
                restored.durability = template.max_durability;
                restored.enchant_id = 0;
                restored.item_text_id = 0;
                restored.created_at = self.created_at;
            }
            count -= restored.stack_count;
            self.items.push(restored);
        }
        Ok(new_stacks != 0)
    }

    // The non-empty stacks in `slots`, in their order.
    fn stacks_in(&self, slots: &[u8]) -> Vec<usize> {
        slots
            .iter()
            .filter_map(|slot| {
                self.items
                    .iter()
                    .position(|item| item.slot == *slot && item.stack_count > 0)
            })
            .collect()
    }

    fn plan_grant(
        &mut self,
        template: &ItemTemplate,
        mut count: u32,
        force_soulbound: bool,
        preselected_property: Option<u32>,
        mut property: impl FnMut() -> Result<u32, String>,
        placement: impl FnOnce(&[ItemInstance], u32) -> Placement,
    ) -> Result<Option<usize>, ActionRefusal> {
        if count == 0 {
            return Ok(None);
        }
        self.check_limit(template, count)?;
        let max_stack = template.max_stack.max(1);
        let random_property_id = match preselected_property {
            Some(property) => property,
            None => property()?,
        };
        let placement = placement(&self.items, random_property_id);
        let partials = self.stacks_in(&placement.partial);
        let remaining = partials.iter().fold(count, |left, &index| {
            left.saturating_sub(max_stack - self.items[index].stack_count)
        });
        let new_stacks = remaining.div_ceil(max_stack) as usize;
        let slots = placement.empty;
        if new_stacks > slots.len() {
            return Err(ActionRefusal::new(
                ActionRefusalKind::InventoryFull,
                lyracore_shared::mail::INVENTORY_FULL,
            ));
        }
        let properties: Vec<u32> = (0..new_stacks)
            .map(|index| {
                if index == 0 || preselected_property.is_some() {
                    Ok(random_property_id)
                } else {
                    property()
                }
            })
            .collect::<Result<_, _>>()?;
        let soulbound = force_soulbound || binds_on_grant(template.bonding);
        for index in partials {
            let item = &self.items[index];
            let add = merge_amount(count, item.stack_count, max_stack);
            self.add_stack(template, item.slot, add, random_property_id, soulbound);
            count -= add;
            if count == 0 {
                *self.merged.entry(index).or_default() += 1;
                return Ok(Some(index));
            }
        }
        for (slot, random_property_id) in slots.into_iter().zip(properties) {
            let take = count.min(max_stack);
            self.add_stack(template, slot, take, random_property_id, soulbound);
            count -= take;
        }
        Ok(self.items.len().checked_sub(1))
    }

    pub(crate) fn check_trade_offers(&self, ctx: &ReducerContext) -> Result<(), ActionRefusal> {
        for (item, &(slot, count, _)) in self.items.iter().zip(&self.original_stacks) {
            if (item.stack_count < count || item.slot != slot)
                && crate::trade::item_is_offered(ctx, self.character_guid, item.guid)
            {
                return Err(super::refused(lyracore_shared::item::ItemRefusal::NotRightNow).into());
            }
        }
        Ok(())
    }

    pub(crate) fn commit(self, ctx: &ReducerContext) -> Result<(), ActionRefusal> {
        self.commit_with_source(ctx, ItemPush::LOOTED)
    }

    pub(crate) fn commit_with_source(
        self,
        ctx: &ReducerContext,
        source: ItemPush,
    ) -> Result<(), ActionRefusal> {
        self.commit_planned(ctx, Some(source), false, None, || {})
    }

    pub(crate) fn commit_restored(self, ctx: &ReducerContext) -> Result<(), ActionRefusal> {
        self.commit_planned(ctx, None, true, None, || {})
    }

    pub(crate) fn commit_purchase(
        self,
        ctx: &ReducerContext,
        last_slot: u8,
        count: u32,
    ) -> Result<(), ActionRefusal> {
        let character_guid = self.character_guid;
        let purchased = self
            .items
            .iter()
            .find(|item| item.slot == last_slot)
            .expect("the purchase plan has a final destination");
        crate::native::inventory::item_purchase_started(ctx, purchased, count);
        self.commit_planned(ctx, None, false, None, || {})?;
        let item = super::item_in_slot(ctx, character_guid, last_slot)
            .expect("the purchase plan committed its final destination");
        crate::native::inventory::item_purchased(ctx, &item, count);
        if last_slot < 19 {
            crate::spell::recompute_vitals(ctx, character_guid);
            crate::spell::recompute_sheet(ctx, character_guid);
        }
        Ok(())
    }

    pub(crate) fn commit_craft(
        self,
        ctx: &ReducerContext,
        cast_item: Option<u64>,
        launch: &mut dyn FnMut(),
    ) -> Result<(), ActionRefusal> {
        self.commit_planned(
            ctx,
            Some(ItemPush::SPELL_CREATED),
            false,
            Some((cast_item, launch)),
            || {},
        )
    }

    fn reserve_guids(
        &self,
        ctx: &ReducerContext,
        restored: bool,
    ) -> Result<Vec<u64>, ActionRefusal> {
        self.check_trade_offers(ctx)?;
        if ctx
            .db
            .game_item_instance()
            .by_owner_guid()
            .filter(self.character_guid)
            .count()
            != self.original_stacks.len()
        {
            return Err(super::refused(lyracore_shared::item::ItemRefusal::NotRightNow).into());
        }
        for (item, &(slot, count, soulbound)) in self.items.iter().zip(&self.original_stacks) {
            let current = ctx.db.game_item_instance().guid().find(item.guid);
            if !current.is_some_and(|current| {
                current.owner_guid == self.character_guid
                    && current.slot == slot
                    && current.bank_position == item.bank_position
                    && current.entry == item.entry
                    && current.stack_count == count
                    && current.soulbound == soulbound
                    && current.durability == item.durability
                    && current.enchant_id == item.enchant_id
                    && current.random_property_id == item.random_property_id
                    && current.item_text_id == item.item_text_id
            }) {
                return Err(super::refused(lyracore_shared::item::ItemRefusal::NotRightNow).into());
            }
        }
        let new_guids = self
            .items
            .iter()
            .skip(self.original_stacks.len())
            .filter(|item| item.guid == 0)
            .count();
        let merged_count = if restored {
            0
        } else {
            self.merged.values().sum()
        };
        Ok(allocate_item_guids(ctx, new_guids + merged_count)?)
    }

    fn commit_planned(
        self,
        ctx: &ReducerContext,
        source: Option<ItemPush>,
        restored: bool,
        after_consumption: Option<(Option<u64>, &mut dyn FnMut())>,
        before_write: impl FnOnce(),
    ) -> Result<(), ActionRefusal> {
        let mut guids = self.reserve_guids(ctx, restored)?.into_iter();
        before_write();
        // A single exchange commits one final inventory image. Do not clear a
        // consumed backpack or bag position on the wire if a new stack takes it.
        let filled: Vec<_> = self
            .items
            .iter()
            .skip(self.original_stacks.len())
            .filter(|item| item.stack_count != 0)
            .map(ItemInstance::address)
            .collect();
        // Validate the complete exchange and reserve the product GUIDs first.
        // Reagent decreases precede CAST_RESULT and GO. The separate cast item
        // and all product increases follow them, even in a reused bag slot.
        let is_reagent = |index: usize, item: &ItemInstance, cast_item: Option<u64>| {
            Some(item.guid) != cast_item
                && self
                    .original_stacks
                    .get(index)
                    .is_some_and(|&(_, count, _)| item.stack_count < count)
        };
        let mut commit = |index: usize, mut item: ItemInstance| {
            let count = if restored {
                0
            } else {
                self.merged.get(&index).copied().unwrap_or_default()
            };
            let merged: Vec<_> = guids.by_ref().take(count).collect();
            match self.original_stacks.get(index) {
                Some(&(slot, count, soulbound))
                    if (slot, count, soulbound)
                        != (item.slot, item.stack_count, item.soulbound) =>
                {
                    if item.stack_count == 0 {
                        let reused = item.slot >= 23 && filled.contains(&item.address());
                        crate::ItemInstance::delete_for_exchange(ctx, item.guid, reused);
                    } else if restored {
                        item.update_restored(ctx);
                    } else {
                        item.update_grant(ctx, source, &merged);
                    }
                }
                Some(_) => {}
                None => {
                    if item.guid == 0 {
                        item.guid = guids.next().expect("item plan reserved every new GUID");
                    }
                    if restored {
                        item.insert_restored(ctx);
                    } else {
                        crate::ItemInstance::insert_grant(ctx, item, source, &merged);
                    }
                }
            }
        };
        let items = self.items.into_iter().enumerate();
        if let Some((cast_item, notify)) = after_consumption {
            let mut later = Vec::new();
            for (index, item) in items {
                if is_reagent(index, &item, cast_item) {
                    commit(index, item);
                } else {
                    later.push((index, item));
                }
            }
            notify();
            for (index, item) in later {
                commit(index, item);
            }
        } else {
            for (index, item) in items {
                commit(index, item);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::inventory::{free_inventory_slots, placement_for};
    use super::*;

    fn item(slot: u8, entry: u32, count: u32) -> ItemInstance {
        ItemInstance {
            guid: u64::from(slot) + 1,
            entry,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            owner_guid: 1,
            slot,
            stack_count: count,
            durability: 50,
            created_at: Timestamp::UNIX_EPOCH,
            enchant_id: 0,
            soulbound: false,
            random_property_id: 0,
            bank_position: 0,
            item_text_id: 0,
        }
    }

    fn plan(items: Vec<ItemInstance>) -> ItemStoragePlan {
        ItemStoragePlan::new(1, Timestamp::UNIX_EPOCH, items)
    }

    fn grant(
        plan: &mut ItemStoragePlan,
        template: &ItemTemplate,
        count: u32,
    ) -> Result<(), ActionRefusal> {
        plan.plan_grant(
            template,
            count,
            false,
            None,
            || Ok(0),
            |items, property| no_bags(items, template, property),
        )
        .map(|_| ())
    }

    fn no_bags(items: &[ItemInstance], template: &ItemTemplate, property: u32) -> Placement {
        placement_for(items, template, Some(property), 1, |_| None)
    }

    #[test]
    fn spell_creation_keeps_only_the_roll_that_fits_one_stack_and_the_unique_limit() {
        let mut template = crate::ItemTemplate::blank(1, "Dynamite");
        template.max_stack = 5;
        let mut full = plan(
            (23..39)
                .map(|slot| item(slot, 1, if slot == 23 { 4 } else { 5 }))
                .collect(),
        );
        assert!(grant(&mut full, &template, 3).is_err());
        let placement = no_bags(&full.items, &template, 0);
        full.plan_creation(&template, 3, 0, placement).unwrap();
        assert_eq!(full.owned_count(1), 80);
        let mut bag = plan(vec![]);
        let placement = no_bags(&bag.items, &template, 0);
        bag.plan_creation(&template, 9, 0, placement).unwrap();
        assert_eq!(bag.owned_count(1), 5);
        template.max_count = 7;
        let placement = no_bags(&bag.items, &template, 0);
        bag.plan_creation(&template, 4, 0, placement).unwrap();
        assert_eq!(bag.owned_count(1), 7);
        let placement = no_bags(&bag.items, &template, 0);
        assert_eq!(
            bag.plan_creation(&template, 1, 0, placement)
                .unwrap_err()
                .kind,
            ActionRefusalKind::DuplicateItem
        );
    }

    #[test]
    fn only_the_selected_starter_stack_releases_its_position() {
        let mut bag = plan(vec![item(23, 1, 2), item(24, 1, 3)]);
        let selected = bag.items[1].guid;
        bag.remove_starter(selected).unwrap();
        grant(&mut bag, &crate::ItemTemplate::blank(2, "source"), 1).unwrap();
        assert_eq!(bag.owned_count(1), 2);
        assert_eq!(bag.items.last().unwrap().slot, 24);
    }

    #[test]
    fn consumption_frees_capacity_for_the_complete_reward_set() {
        let mut plan = plan((23..39).map(|slot| item(slot, 1, 1)).collect());
        plan.consume(1, 2).unwrap();
        grant(&mut plan, &crate::ItemTemplate::blank(2, "reward"), 1).unwrap();
        grant(&mut plan, &crate::ItemTemplate::blank(3, "choice"), 1).unwrap();
        let rewards: Vec<_> = plan
            .items
            .iter()
            .filter(|item| item.entry != 1)
            .map(|item| (item.slot, item.entry, item.stack_count))
            .collect();
        assert_eq!(rewards, vec![(23, 2, 1), (24, 3, 1)]);
        assert!(plan
            .items
            .iter()
            .filter(|item| item.entry == 1 && item.slot < 25)
            .all(|item| item.stack_count == 0));
    }

    #[test]
    fn reward_set_refuses_when_only_the_first_reward_fits() {
        let mut plan = plan((23..39).map(|slot| item(slot, 1, 1)).collect());
        plan.consume(1, 1).unwrap();
        grant(&mut plan, &crate::ItemTemplate::blank(2, "reward"), 1).unwrap();
        let refusal = grant(&mut plan, &crate::ItemTemplate::blank(3, "choice"), 1).unwrap_err();
        assert_eq!(refusal.kind, ActionRefusalKind::InventoryFull);
        assert_eq!(refusal.detail, lyracore_shared::mail::INVENTORY_FULL);
    }

    #[test]
    fn repeated_collect_objectives_cannot_consume_the_same_units_twice() {
        let mut plan = plan(vec![item(23, 1, 5), item(39, 1, 20)]);
        plan.consume(1, 3).unwrap();
        let refusal = plan.consume(1, 3).unwrap_err();
        assert_eq!(refusal.detail, "missing 1 of item 1");
        assert_eq!(plan.items[1].stack_count, 20, "bank copies stay owned");
    }

    #[test]
    fn consumption_takes_backpack_keyring_and_bag_copies_before_equipped_ones() {
        let slots = [15, 120, 81, 24, 23];
        let remaining_after = |taken| {
            let mut items: Vec<_> = slots.iter().map(|&slot| item(slot, 1, 1)).collect();
            consume_item_stacks(&mut items, 1, taken).unwrap();
            let mut left: Vec<_> = items
                .iter()
                .filter(|item| item.stack_count > 0)
                .map(|item| item.slot)
                .collect();
            left.sort_unstable();
            left
        };
        assert_eq!(remaining_after(1), vec![15, 24, 81, 120]);
        assert_eq!(remaining_after(2), vec![15, 81, 120]);
        assert_eq!(remaining_after(3), vec![15, 120]);
        assert_eq!(remaining_after(4), vec![15]);
        assert_eq!(remaining_after(5), Vec::<u8>::new());
    }

    #[test]
    fn a_spared_stack_gives_up_items_only_when_the_others_run_out() {
        let counts = |taken| {
            let mut items = vec![item(23, 1, 3), item(24, 1, 2), item(25, 1, 4)];
            consume_item_stacks_sparing(&mut items, 1, taken, |item| item.slot == 23).unwrap();
            items
                .iter()
                .map(|item| item.stack_count)
                .collect::<Vec<_>>()
        };
        assert_eq!(counts(1), vec![3, 1, 4]);
        assert_eq!(counts(6), vec![3, 0, 0]);
        assert_eq!(counts(7), vec![2, 0, 0]);
        assert_eq!(counts(9), vec![0, 0, 0]);
    }

    #[test]
    fn a_short_sparing_consumption_leaves_every_stack_unchanged() {
        let mut items = vec![item(23, 1, 3), item(24, 1, 2)];
        let refusal =
            consume_item_stacks_sparing(&mut items, 1, 6, |item| item.slot == 23).unwrap_err();
        assert_eq!(refusal.detail, "missing 1 of item 1");
        let counts: Vec<_> = items.iter().map(|item| item.stack_count).collect();
        assert_eq!(counts, vec![3, 2]);
    }

    #[test]
    fn insufficient_carried_quantity_leaves_every_stack_unchanged() {
        let mut items = vec![item(23, 1, 2), item(24, 2, 3), item(39, 1, 99)];
        let before: Vec<_> = items
            .iter()
            .map(|item| (item.guid, item.slot, item.entry, item.stack_count))
            .collect();
        let refusal = consume_item_stacks(&mut items, 1, 3).unwrap_err();
        assert_eq!(refusal.detail, "missing 1 of item 1");
        let after: Vec<_> = items
            .iter()
            .map(|item| (item.guid, item.slot, item.entry, item.stack_count))
            .collect();
        assert_eq!(after, before);
    }

    #[test]
    fn repeated_payments_and_refills_keep_each_change_even_when_the_total_is_unchanged() {
        let mut plan = plan(vec![item(23, 1, 5), item(24, 2, 1)]);
        let mut counts = vec![5, 1];
        for (entry, take, remaining) in [(1, 2, 3), (2, 1, 0), (1, 1, 2)] {
            consume_matching_stacks(&mut plan.items, entry, take, |_| true).unwrap();
            let spent = changed_stacks(&plan.items, &mut counts);
            assert_eq!(spent.len(), 1);
            assert_eq!(
                (spent[0].1.entry, spent[0].1.stack_count),
                (entry, remaining)
            );
        }
        let template = stackable(5);
        for (add, total) in [(1, 3), (2, 5)] {
            grant(&mut plan, &template, add).unwrap();
            let writes = changed_stacks(&plan.items, &mut counts);
            assert_eq!(writes.len(), 1);
            assert_eq!((writes[0].0, writes[0].1.stack_count), (0, total));
        }
        assert_eq!(plan.merged.get(&0), Some(&2));
    }

    #[test]
    fn repeated_rewards_share_partial_stacks_without_exceeding_the_cap() {
        let mut plan = plan(vec![item(23, 1, 8)]);
        let mut template = crate::ItemTemplate::blank(1, "stackable reward");
        template.max_stack = 10;
        template.bonding = super::super::rules::bonding::BIND_ON_PICKUP;
        grant(&mut plan, &template, 7).unwrap();
        grant(&mut plan, &template, 8).unwrap();
        let stacks: Vec<_> = plan
            .items
            .iter()
            .map(|item| (item.slot, item.stack_count))
            .collect();
        assert_eq!(stacks, vec![(23, 10), (24, 10), (25, 3)]);
        assert!(plan.items.iter().all(|item| item.soulbound));
    }

    #[test]
    fn restoring_an_attachment_checks_bank_and_carried_copies_before_merging() {
        let mut template = stackable(10);
        template.max_count = 5;
        let mut plan = plan(vec![item(39, 1, 2), item(23, 1, 2)]);
        let refusal = plan
            .plan_restore(&template, &item(0, 1, 2), |_| {
                panic!("limit precedes placement")
            })
            .unwrap_err();
        assert_eq!(refusal.kind, ActionRefusalKind::DuplicateItem);
        assert_eq!(plan.items[0].stack_count, 2);
        assert!(!plan
            .plan_restore(&template, &item(0, 1, 1), |items| no_bags(
                items, &template, 0
            ))
            .unwrap());
        assert_eq!(plan.items[0].stack_count, 3);
        assert_eq!(plan.items[1].stack_count, 2);
    }

    #[test]
    fn bank_ownership_counts_toward_a_unique_reward_limit() {
        let mut plan = plan(vec![item(39, 1, 1)]);
        let mut template = crate::ItemTemplate::blank(1, "unique reward");
        template.max_count = 1;
        let refusal = grant(&mut plan, &template, 1).unwrap_err();
        assert_eq!(refusal.kind, ActionRefusalKind::DuplicateItem);
        assert_eq!(refusal.detail, "unique item limit 1 for item 1");
    }

    #[test]
    fn duplicate_rewards_share_one_unique_limit() {
        let mut plan = plan(Vec::new());
        let mut template = crate::ItemTemplate::blank(1, "unique reward");
        template.max_count = 1;
        grant(&mut plan, &template, 1).unwrap();
        assert!(grant(&mut plan, &template, 1).is_err());
    }

    #[test]
    fn consuming_a_unique_item_allows_its_replacement() {
        let mut plan = plan(vec![item(23, 1, 1)]);
        let mut template = crate::ItemTemplate::blank(1, "unique reward");
        template.max_count = 1;
        plan.consume(1, 1).unwrap();
        grant(&mut plan, &template, 1).unwrap();
        assert_eq!(
            plan.items.iter().map(|item| item.stack_count).sum::<u32>(),
            1
        );
    }

    #[test]
    fn every_new_stack_resolves_its_property_before_a_grant_changes_items() {
        let mut plan = plan(vec![item(23, 1, 8)]);
        let mut template = crate::ItemTemplate::blank(1, "stackable reward");
        template.max_stack = 10;
        let mut properties = [Ok(0), Err("invalid property pool".to_string())].into_iter();
        let refusal = plan
            .plan_grant(
                &template,
                20,
                false,
                None,
                || properties.next().unwrap(),
                |items, property| no_bags(items, &template, property),
            )
            .unwrap_err();
        assert_eq!(refusal.detail, "invalid property pool");
        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].stack_count, 8);
    }

    #[test]
    fn property_mismatch_does_not_fill_an_existing_stack() {
        let mut plan = plan(vec![item(23, 1, 8)]);
        let mut template = crate::ItemTemplate::blank(1, "stackable reward");
        template.max_stack = 10;
        plan.plan_grant(
            &template,
            5,
            true,
            Some(7),
            || unreachable!(),
            |items, property| no_bags(items, &template, property),
        )
        .unwrap();
        assert_eq!(plan.items[0].stack_count, 8);
        assert_eq!(plan.items[1].stack_count, 5);
        assert_eq!(plan.items[1].random_property_id, 7);
        assert!(plan.items[1].soulbound);
    }

    #[test]
    fn equipped_bag_slots_follow_a_full_backpack() {
        let mut owned: Vec<_> = (23..39).map(|slot| item(slot, 1, 1)).collect();
        owned.push(item(19, 2, 1));
        owned.push(item(120, 3, 1));
        let mut plan = plan(owned);
        plan.plan_grant(
            &crate::ItemTemplate::blank(4, "reward"),
            1,
            false,
            None,
            || Ok(0),
            |items, _| Placement {
                partial: Vec::new(),
                empty: free_inventory_slots(items, |entry| {
                    assert_eq!(entry, 2);
                    2
                }),
            },
        )
        .unwrap();
        assert_eq!(plan.items.last().unwrap().slot, 121);
    }

    fn stackable(max_stack: u32) -> ItemTemplate {
        let mut template = crate::ItemTemplate::blank(1, "throwing knife");
        template.max_stack = max_stack;
        template
    }

    #[test]
    fn a_grant_never_tops_up_an_equipped_stack() {
        let mut plan = plan(vec![item(17, 1, 150)]);
        grant(&mut plan, &stackable(200), 20).unwrap();
        let stacks: Vec<_> = plan
            .items
            .iter()
            .map(|item| (item.slot, item.stack_count))
            .collect();
        assert_eq!(stacks, vec![(17, 150), (23, 20)]);
    }

    #[test]
    fn a_grant_tops_up_the_keyring_then_the_backpack_then_bag_contents() {
        let mut plan = plan(vec![
            item(19, 9, 1),
            item(120, 1, 5),
            item(30, 1, 5),
            item(81, 1, 5),
        ]);
        let template = stackable(10);
        let bag = |entry: u32| {
            (entry == 9).then(|| {
                let mut bag = crate::ItemTemplate::blank(9, "bag");
                (bag.class, bag.subclass, bag.container_slots) = (1, 0, 4);
                bag
            })
        };
        plan.plan_grant(
            &template,
            12,
            false,
            None,
            || Ok(0),
            |items, property| placement_for(items, &template, Some(property), 1, bag),
        )
        .unwrap();
        let counts: Vec<_> = plan
            .items
            .iter()
            .map(|item| (item.slot, item.stack_count))
            .collect();
        assert_eq!(counts, vec![(19, 1), (30, 10), (81, 10), (120, 7)]);
    }
}
