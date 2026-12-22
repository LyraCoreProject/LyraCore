use spacetimedb::{table, ReducerContext, Table};

use lyracore_shared::constants::starter_item;
use lyracore_shared::item::{
    bag_content_parts, bag_content_runs, bag_content_slot, ItemRefusal, ItemSlot, BANK_BAGS,
    MAX_BAG_POSITIONS,
};
use lyracore_shared::race_class::{mask_admits, ZeroMask};

use super::{next_item_guid, refuse, refused};

use super::rules::{
    binds_on_equip, can_equip_into, equip_slot, invtype, meets_required_honor_rank,
    meets_required_level, meets_required_reputation, meets_required_skill, merge_amount,
    resolve_equip_slot, Proficiency,
};
use super::tables::{
    game_item_instance, game_item_query, game_item_template, item_in_slot, slot_occupied,
    ItemInstance,
};

// The reference stores logout and login times in whole seconds. A logout before the Shard started
// counts from the start, or the downtime would use up the Items.
fn conjured_items_expired(logout_micros: u64, started_secs: u64, now_micros: i64) -> bool {
    let offline_since = (logout_micros / 1_000_000).max(started_secs);
    logout_micros != 0
        && (now_micros.max(0) as u64 / 1_000_000).saturating_sub(offline_since) > 15 * 60
}

pub(crate) fn expire_conjured_items(ctx: &ReducerContext, owner: u64, logout_micros: u64) -> bool {
    if !conjured_items_expired(
        logout_micros,
        crate::native::admission::started_secs(ctx),
        crate::time::now(ctx).to_micros_since_unix_epoch(),
    ) {
        return false;
    }
    let templates = ctx.db.game_item_template();
    let expired: Vec<_> = ctx
        .db
        .game_item_instance()
        .by_owner_guid()
        .filter(owner)
        .filter(|item| is_carried_slot(item.slot) || is_bank_slot(item.slot))
        .filter(|item| {
            templates
                .entry()
                .find(item.entry)
                .is_some_and(|template| super::is_conjured(template.item_flags))
        })
        .map(|item| (item.guid, item.item_text_id))
        .collect();
    let changed = !expired.is_empty();
    for (guid, text) in expired {
        ItemInstance::delete(ctx, guid);
        crate::mail_text::drop_letter_text(ctx, text);
    }
    changed
}

/// vmangos `Item::IsLimitedToAnotherMapOrZone`.
fn limited_to_another_place(area_bound: u32, map_bound: u32, map_id: u32, zone_id: u32) -> bool {
    (map_bound != 0 && map_bound != map_id) || (area_bound != 0 && area_bound != zone_id)
}

/// vmangos `Player::DestroyZoneLimitedItem`: a living Character loses the carried items bound to
/// another map or zone, including equipment. Player::_LoadInventory checks the bank too.
pub(crate) fn destroy_zone_limited_items(
    ctx: &ReducerContext,
    owner: u64,
    map_id: u32,
    zone_id: u32,
    include_bank: bool,
) -> bool {
    let queries = ctx.db.game_item_query();
    let doomed: Vec<_> = ctx
        .db
        .game_item_instance()
        .by_owner_guid()
        .filter(owner)
        .filter(|item| is_carried_slot(item.slot) || (include_bank && is_bank_slot(item.slot)))
        .filter(|item| {
            queries.entry().find(item.entry).is_some_and(|query| {
                limited_to_another_place(query.area_bound, query.map_bound, map_id, zone_id)
            })
        })
        .map(|item| (item.guid, item.item_text_id))
        .collect();
    let changed = !doomed.is_empty();
    for (guid, text) in doomed {
        ItemInstance::delete(ctx, guid);
        crate::mail_text::drop_letter_text(ctx, text);
    }
    changed
}

pub(crate) fn bag_contents(
    ctx: &ReducerContext,
    owner: u64,
    bag: u8,
) -> impl Iterator<Item = ItemInstance> + '_ {
    bag_content_runs(bag)
        .chain(BANK_BAGS.contains(&bag).then_some(bag..=bag))
        .flat_map(move |run| super::items_in_slots(ctx, owner, run))
        .filter(|item| item.address().container().is_some())
}

pub(super) fn bag_has_contents(ctx: &ReducerContext, character_guid: u64, slot: u8) -> bool {
    bag_contents(ctx, character_guid, slot).next().is_some()
}

fn mounted(slot: ItemSlot) -> bool {
    is_equipped_bag_slot(slot.slot) || slot.bank_socket()
}

/// CanStoreItem and CanBankItem also refuse loose items holding temporary loot.
/// CanUnequipItem checks worn items even for a partial destroy.
pub(crate) fn check_unequip(
    ctx: &ReducerContext,
    item: &ItemInstance,
    swapping_bags: bool,
) -> Result<(), ItemRefusal> {
    if crate::loot::has_temporary_loot(ctx, item.guid) {
        return Err(ItemRefusal::AlreadyLooted);
    }
    if item.slot > BAG_SLOT_END_INCL && !item.address().bank_socket() {
        return Ok(());
    }
    let owner = item.owner_guid;
    if item.slot == equip_slot::MAINHAND && crate::spell::is_disarmed(ctx, owner) {
        return Err(ItemRefusal::NotWhileDisarmed);
    }
    if crate::helpers::live_entity(ctx, owner).is_ok_and(|actor| actor.combat_active) {
        let template = ctx
            .db
            .game_item_template()
            .entry()
            .find(item.entry)
            .ok_or(ItemRefusal::ItemNotFound)?;
        if !changes_equip_state_in_combat(&template) {
            return Err(ItemRefusal::NotInCombat);
        }
    }
    if crate::native::logout::is_logging_out(ctx, owner) {
        return Err(ItemRefusal::YouAreStunned);
    }
    if !swapping_bags && bag_has_contents(ctx, owner, item.slot) {
        return Err(ItemRefusal::BagNotEmpty);
    }
    Ok(())
}

pub(crate) fn apply_item_destroy(
    ctx: &ReducerContext,
    character_guid: u64,
    slot: impl Into<ItemSlot>,
    count: u32,
) -> Result<(), ItemRefusal> {
    crate::helpers::live_entity(ctx, character_guid)
        .map_err(|_| refuse(ItemRefusal::Internal, "Character is not in world"))?;
    let slot = slot.into();
    if is_bank_slot(slot.slot) {
        bank_access(ctx, character_guid)?;
    }
    let mut item = item_in_slot(ctx, character_guid, slot).ok_or(ItemRefusal::ItemNotFound)?;
    if crate::trade::item_is_offered(ctx, character_guid, item.guid) {
        return Err(ItemRefusal::NotRightNow);
    }
    let template = ctx
        .db
        .game_item_template()
        .entry()
        .find(item.entry)
        .ok_or(ItemRefusal::ItemNotFound)?;
    if item.slot <= BAG_SLOT_END_INCL || item.address().bank_socket() {
        check_unequip(ctx, &item, false)?;
    }
    if template.item_flags & 0x20 != 0 {
        return Err(ItemRefusal::Indestructible);
    }
    if count == 0 || count >= item.stack_count {
        crate::ItemInstance::delete(ctx, item.guid);
        crate::mail_text::drop_letter_text(ctx, item.item_text_id);
    } else {
        item.stack_count -= count;
        item.update(ctx);
    }
    Ok(())
}

pub(crate) fn apply_item_split(
    ctx: &ReducerContext,
    player_guid: u64,
    slot: impl Into<ItemSlot>,
    count: u32,
    to_slot: impl Into<ItemSlot>,
) -> Result<(), ItemRefusal> {
    let (slot, to_slot) = (slot.into(), to_slot.into());
    if slot == to_slot || count == 0 {
        return Ok(());
    }
    if !valid_dest_slot(to_slot.slot) || to_slot.bank_socket() {
        return Err(ItemRefusal::WrongSlot);
    }
    validate_bag_dest_slot(ctx, player_guid, to_slot)?;
    let source = item_in_slot(ctx, player_guid, slot).ok_or(ItemRefusal::ItemNotFound)?;
    let bag = to_slot.container().map_or(u8::MAX, |(bag, _)| bag);
    split_item(ctx, source, count, Some(to_slot), bag)
}

impl ItemInstance {
    /// CMSG_SPLIT_ITEM can name a bag and leave the position to CanStoreItem.
    pub(crate) fn split_into_bag(
        self,
        ctx: &ReducerContext,
        count: u32,
        bag: u8,
    ) -> Result<(), ItemRefusal> {
        if bag != u8::MAX {
            let first = ItemSlot::in_bag(bag, 0).ok_or(ItemRefusal::WrongSlot)?;
            validate_bag_dest_slot(ctx, self.owner_guid, first)?;
        }
        split_item(ctx, self, count, None, bag)
    }
}

fn split_item(
    ctx: &ReducerContext,
    mut inst: ItemInstance,
    count: u32,
    target: Option<ItemSlot>,
    bag: u8,
) -> Result<(), ItemRefusal> {
    if count == 0 {
        return Ok(());
    }
    let player_guid = inst.owner_guid;
    if is_bank_slot(inst.slot)
        || target.is_some_and(|slot| is_bank_slot(slot.slot))
        || BANK_BAGS.contains(&bag)
    {
        bank_access(ctx, player_guid)?;
    }
    if crate::trade::item_is_offered(ctx, player_guid, inst.guid) {
        return Err(ItemRefusal::NotRightNow);
    }
    if crate::loot::has_generated_loot(ctx, inst.guid) || count == inst.stack_count {
        return Err(ItemRefusal::CouldntSplitItems);
    }
    if count > inst.stack_count {
        return Err(ItemRefusal::TriedToSplitMoreThanCount);
    }
    let template = ctx
        .db
        .game_item_template()
        .entry()
        .find(inst.entry)
        .ok_or(ItemRefusal::ItemNotFound)?;
    if target.is_none() && bag != u8::MAX {
        let first = ItemSlot::in_bag(bag, 0).ok_or(ItemRefusal::WrongSlot)?;
        check_slot_family(ctx, player_guid, inst.entry, first)?;
    }
    let original = inst.guid;
    inst.stack_count -= count;
    if let Some(slot) = target.filter(|&slot| slot.slot <= BAG_SLOT_END_INCL) {
        if crate::helpers::live_entity(ctx, player_guid)
            .is_ok_and(|actor| actor.dead || actor.health == 0)
        {
            return Err(ItemRefusal::PlayerDead);
        }
        if slot_occupied(ctx, player_guid, slot.slot) || count > template.max_stack.max(1) {
            return Err(ItemRefusal::CannotEquip);
        }
        check_equip(ctx, player_guid, &template, slot.slot, None)?;
        let mut equipped = split_stack(ctx, &inst, slot, count)?;
        equipped.soulbound |= binds_on_equip(template.bonding);
        let off_hand = if matches!(slot.slot, equip_slot::MAINHAND | equip_slot::OFFHAND) {
            let mut owned = owned_items(ctx, player_guid);
            owned.push(equipped.clone());
            displaced_off_hand(ctx, owned, &[Some(equipped.guid), None])?
        } else {
            None
        };
        inst.update_merged(ctx);
        ItemInstance::split_from(ctx, equipped, original);
        if let Some(item) = off_hand {
            item.update(ctx);
        }
        crate::spell::recompute_vitals(ctx, player_guid);
        crate::spell::recompute_sheet(ctx, player_guid);
        return Ok(());
    }
    let destinations = split_placement(ctx, &inst, &template, target, bag, count)?;
    if destinations
        .iter()
        .map(|&(slot, _)| slot)
        .eq([inst.address()])
    {
        return Ok(());
    }
    let mut updates = Vec::new();
    let mut inserts = Vec::new();
    for (slot, amount) in destinations {
        if slot == inst.address() {
            inst.stack_count += amount;
        } else if let Some(mut dst) = item_in_slot(ctx, player_guid, slot) {
            dst.stack_count += amount;
            updates.push(dst);
        } else {
            inserts.push(split_stack(ctx, &inst, slot, amount)?);
        }
    }
    inst.update_merged(ctx);
    for dst in updates {
        dst.update_merged(ctx);
    }
    for new_stack in inserts {
        ItemInstance::split_from(ctx, new_stack, original);
    }
    Ok(())
}

fn split_stack(
    ctx: &ReducerContext,
    source: &ItemInstance,
    slot: ItemSlot,
    stack_count: u32,
) -> Result<ItemInstance, ItemRefusal> {
    Ok(ItemInstance {
        guid: next_item_guid(ctx).map_err(|detail| refuse(ItemRefusal::Internal, detail))?,
        owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
        slot: slot.slot,
        bank_position: slot.bank_position,
        stack_count,
        created_at: crate::time::now(ctx),
        enchant_id: 0,
        ..source.clone()
    })
}

/// Player::SplitItem reduces the source before planning, so spill can return to that stack.
fn split_placement(
    ctx: &ReducerContext,
    source: &ItemInstance,
    template: &crate::ItemTemplate,
    target: Option<ItemSlot>,
    bag: u8,
    count: u32,
) -> Result<Vec<(ItemSlot, u32)>, ItemRefusal> {
    let owner = source.owner_guid;
    if let Some(slot) = target {
        let held = if let Some(dst) = item_in_slot(ctx, owner, slot) {
            if !same_stack(source, &dst) || dst.stack_count >= template.max_stack {
                return Err(ItemRefusal::ItemCantStack);
            }
            if crate::loot::has_generated_loot(ctx, dst.guid) {
                return Err(ItemRefusal::AlreadyLooted);
            }
            dst.stack_count
        } else {
            check_slot_family(ctx, owner, source.entry, slot)?;
            0
        };
        if count <= template.max_stack.max(1) - held {
            return Ok(vec![(slot, count)]);
        }
    }
    let mut owned = owned_items(ctx, owner);
    owned.retain(|item| item.guid != source.guid);
    owned.push(source.clone());
    let room = if target.is_some_and(|slot| is_bank_slot(slot.slot)) || BANK_BAGS.contains(&bag) {
        Room::Bank(bag)
    } else {
        Room::Bag(bag)
    };
    let available = storage_order(ctx, &owned, source, template, room);
    fill_slots(
        target.into_iter().chain(available),
        |slot| stack_in(&owned, slot),
        count,
        template.max_stack,
    )
    .ok_or(if matches!(room, Room::Bank(_)) {
        ItemRefusal::BankFull
    } else {
        ItemRefusal::InventoryFull
    })
}

pub(crate) fn apply_item_move(
    ctx: &ReducerContext,
    player_guid: u64,
    from_slot: impl Into<ItemSlot>,
    to_slot: impl Into<ItemSlot>,
) -> Result<(), ItemRefusal> {
    apply_item_swap(ctx, player_guid, from_slot, to_slot, &mut false)
}

/// `apply_item_move` that also says, on a refusal, whether it came from moving the displaced item
/// back into the source slot. vmangos Player::SwapItem then names the two items in the other order.
pub(crate) fn apply_item_swap(
    ctx: &ReducerContext,
    player_guid: u64,
    from_slot: impl Into<ItemSlot>,
    to_slot: impl Into<ItemSlot>,
    refused_on_return: &mut bool,
) -> Result<(), ItemRefusal> {
    move_item_directed(
        ctx,
        player_guid,
        from_slot.into(),
        to_slot.into(),
        MoveKind::Swap,
        refused_on_return,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MoveKind {
    Swap,
    AutoEquip,
    Store,
}

/// Worn bags keep their local positions. A spare takes the worn bag's
/// contents in position order, closing holes only after every item fits.
fn bag_moves(
    ctx: &ReducerContext,
    src: &ItemInstance,
    to_slot: ItemSlot,
    dst: Option<&ItemInstance>,
) -> Result<Vec<(ItemInstance, BagTarget)>, ItemRefusal> {
    let mut moves = Vec::new();
    for (bag, other_slot, other) in
        std::iter::once((src, to_slot, dst)).chain(dst.map(|item| (item, src.address(), Some(src))))
    {
        if !mounted(bag.address()) {
            continue;
        }
        let mut items: Vec<_> = bag_contents(ctx, bag.owner_guid, bag.slot).collect();
        items.sort_unstable_by_key(|item| item.address().container());
        if mounted(other_slot) {
            for item in items {
                if other_slot.bank_socket()
                    && crate::trade::item_is_offered(ctx, bag.owner_guid, item.guid)
                {
                    return Err(ItemRefusal::NotRightNow);
                }
                let (_, position) = item.address().container().unwrap();
                let slot = ItemSlot::in_bag(other_slot.slot, position).unwrap();
                moves.push((item, BagTarget::SameBag(slot)));
            }
            continue;
        }
        let spare = other.ok_or(ItemRefusal::BagNotEmpty)?;
        let templates = ctx.db.game_item_template();
        let template = templates
            .entry()
            .find(spare.entry)
            .ok_or(ItemRefusal::ItemNotFound)?;
        if items.iter().any(|item| {
            !templates
                .entry()
                .find(item.entry)
                .is_some_and(|item| item_fits_bag(&item, &template))
        }) {
            return Err(ItemRefusal::BagInBag);
        }
        if items.len() > usize::from(template.container_slots.min(MAX_BAG_POSITIONS)) {
            return Err(ItemRefusal::CantSwap);
        }
        for (position, item) in items.into_iter().enumerate() {
            moves.push((
                item,
                BagTarget::Replacement {
                    old: bag.guid,
                    new: spare.guid,
                    position: position as u8,
                },
            ));
        }
    }
    Ok(moves)
}

pub(super) enum BagTarget {
    SameBag(ItemSlot),
    Replacement { old: u64, new: u64, position: u8 },
}

fn move_item(
    ctx: &ReducerContext,
    player_guid: u64,
    from_slot: ItemSlot,
    to_slot: ItemSlot,
    kind: MoveKind,
) -> Result<(), ItemRefusal> {
    move_item_directed(ctx, player_guid, from_slot, to_slot, kind, &mut false)
}

fn check_move_access(
    ctx: &ReducerContext,
    player_guid: u64,
    from_slot: ItemSlot,
    to_slot: ItemSlot,
    kind: MoveKind,
) -> Result<(), ItemRefusal> {
    if kind != MoveKind::Store
        && (!is_unequipped_carried_slot(from_slot.slot)
            || !is_unequipped_carried_slot(to_slot.slot))
        && crate::helpers::live_entity(ctx, player_guid)
            .is_ok_and(|actor| actor.dead || actor.health == 0)
    {
        return Err(ItemRefusal::PlayerDead);
    }
    if is_bank_slot(from_slot.slot) || is_bank_slot(to_slot.slot) {
        bank_access(ctx, player_guid)?;
    }
    Ok(())
}

fn move_item_directed(
    ctx: &ReducerContext,
    player_guid: u64,
    from_slot: ItemSlot,
    to_slot: ItemSlot,
    kind: MoveKind,
    refused_on_return: &mut bool,
) -> Result<(), ItemRefusal> {
    if from_slot == to_slot {
        return Ok(());
    }
    check_move_access(ctx, player_guid, from_slot, to_slot, kind)?;
    let mut src = item_in_slot(ctx, player_guid, from_slot).ok_or_else(|| {
        refuse(
            ItemRefusal::ItemNotFound,
            format!("no item in slot {from_slot:?}"),
        )
    })?;
    let mut destination = item_in_slot(ctx, player_guid, to_slot);
    let worn = mounted;
    let is_bag = |item: &ItemInstance| {
        ctx.db
            .game_item_template()
            .entry()
            .find(item.entry)
            .is_some_and(|template| template.inventory_type == invtype::BAG)
    };
    let swapping_bags = (worn(from_slot)
        && (worn(to_slot) || destination.as_ref().is_some_and(is_bag)))
        || (worn(to_slot) && is_bag(&src));
    check_unequip(ctx, &src, swapping_bags)?;
    if to_slot
        .container()
        .is_some_and(|(bag, _)| ItemSlot::from(bag) == from_slot)
        || from_slot
            .container()
            .is_some_and(|(bag, _)| ItemSlot::from(bag) == to_slot)
    {
        return Err(ItemRefusal::BagInBag);
    }
    if let Some(dst) = &destination {
        *refused_on_return = kind == MoveKind::AutoEquip;
        check_unequip(ctx, dst, swapping_bags)?;
    }
    // Set when the move merges two stacks, for which vmangos checks no bag family.
    let merge_limit = destination
        .as_ref()
        .filter(|_| to_slot.slot > BAG_SLOT_END_INCL && !to_slot.bank_socket())
        .filter(|dst| same_stack(&src, dst))
        .and_then(|dst| {
            let max = ctx
                .db
                .game_item_template()
                .entry()
                .find(src.entry)?
                .max_stack;
            (dst.stack_count < max).then_some(max)
        });
    let mut return_slot = from_slot;
    // A storage merge leaves the destination in place. update_merged refreshes
    // its trade offer and clears both accepts. Explicit swaps check both items.
    let displaced = destination
        .as_mut()
        .filter(|_| kind != MoveKind::Store || merge_limit.is_none());
    for (leg, (src, to_slot)) in std::iter::once((&mut src, to_slot))
        .chain(displaced.map(|dst| (dst, from_slot)))
        .enumerate()
    {
        *refused_on_return = leg > 0;
        if crate::trade::item_is_offered(ctx, player_guid, src.guid) {
            return Err(ItemRefusal::NotRightNow);
        }
        if !valid_dest_slot(to_slot.slot) {
            return Err(refuse(
                ItemRefusal::WrongSlot,
                format!("invalid destination slot {to_slot:?}"),
            ));
        }
        validate_bag_dest_slot(ctx, player_guid, to_slot)?;
        if merge_limit.is_none() {
            match check_slot_family(ctx, player_guid, src.entry, to_slot) {
                // HandleAutoEquipItemOpcode retries outside the source bag when
                // its family rejects the displaced equipment. Explicit swaps do not.
                Err(ItemRefusal::WrongBag)
                    if kind == MoveKind::AutoEquip && to_slot == from_slot =>
                {
                    let template = ctx
                        .db
                        .game_item_template()
                        .entry()
                        .find(src.entry)
                        .ok_or(ItemRefusal::ItemNotFound)?;
                    return_slot = if is_bank_slot(from_slot.slot) {
                        bank_placement(
                            ctx,
                            &owned_items(ctx, player_guid),
                            None,
                            &template,
                            u8::MAX,
                        )
                        .into_iter()
                        .next()
                        .ok_or(ItemRefusal::BankFull)?
                    } else {
                        free_slot_for(ctx, player_guid, &template)
                            .ok_or(ItemRefusal::InventoryFull)?
                            .into()
                    };
                }
                result => result?,
            }
        }
        if to_slot.bank_socket() || to_slot.slot <= BAG_SLOT_END_INCL {
            let tmpl = ctx
                .db
                .game_item_template()
                .entry()
                .find(src.entry)
                .ok_or(ItemRefusal::CannotEquip)?;
            if to_slot.bank_socket() {
                check_bank_bag(ctx, player_guid, &tmpl, to_slot.slot)?;
            } else {
                check_equip(ctx, player_guid, &tmpl, to_slot.slot, Some(src.guid))?;
            }
            if binds_on_equip(tmpl.bonding) {
                src.soulbound = true;
            }
        }
    }
    *refused_on_return = false;
    let displaced_off_hand = if [from_slot.slot, to_slot.slot]
        .iter()
        .any(|slot| matches!(*slot, equip_slot::MAINHAND | equip_slot::OFFHAND))
    {
        let destination_guid = destination.as_ref().map(|item| item.guid);
        let owned_after_move = ctx
            .db
            .game_item_instance()
            .by_owner_guid()
            .filter(&player_guid)
            .map(|mut item| {
                if item.guid == src.guid {
                    item.relocate(to_slot);
                } else if Some(item.guid) == destination_guid {
                    item.relocate(return_slot);
                }
                item
            })
            .collect();
        displaced_off_hand(ctx, owned_after_move, &[Some(src.guid), destination_guid])?
    } else {
        None
    };
    let contents = if swapping_bags {
        bag_moves(ctx, &src, to_slot, destination.as_ref())?
    } else {
        Vec::new()
    };
    // SwapItem returns before the loot check on a move to an empty slot. After a
    // replacement, the formerly worn bag is empty and the spare was not worn.
    let release = destination.is_some()
        && worn(from_slot)
        && worn(to_slot)
        && contents
            .iter()
            .any(|(item, _)| crate::loot::has_generated_loot(ctx, item.guid));
    if let Some(mut dst) = destination {
        if let Some(max_stack) = merge_limit {
            let moved = merge_amount(src.stack_count, dst.stack_count, max_stack);
            // vmangos Item::CanBeMergedPartlyWith refuses an opened destination stack.
            if moved > 0 && crate::loot::has_generated_loot(ctx, dst.guid) {
                return Err(ItemRefusal::AlreadyLooted);
            }
            let emptied = moved >= src.stack_count;
            if moved > 0 {
                dst.stack_count += moved;
                dst.update_merged(ctx);
                if emptied {
                    let _ = ItemInstance::remove_stack(ctx, src.guid);
                } else {
                    src.stack_count -= moved;
                    src.update_merged(ctx);
                }
            }
            if emptied && from_slot.slot <= equip_slot::END {
                crate::spell::recompute_vitals(ctx, player_guid);
                crate::spell::recompute_sheet(ctx, player_guid);
            }
            return Ok(());
        }
        dst.relocate(return_slot);
        dst.update(ctx);
    }
    src.relocate(to_slot);
    src.update(ctx);
    for (item, target) in contents {
        item.move_with_bag(ctx, target);
    }
    if release {
        crate::native::loot::close_window(ctx, player_guid);
    }
    if let Some(off_hand) = displaced_off_hand {
        off_hand.update(ctx);
    }
    if from_slot.slot <= equip_slot::END || to_slot.slot <= equip_slot::END {
        crate::spell::recompute_vitals(ctx, player_guid);
        crate::spell::recompute_sheet(ctx, player_guid);
    }
    Ok(())
}

/// vmangos character_deleted_items is a recovery log on the source realm.
#[table(accessor = game_deleted_item)]
pub struct DeletedItem {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub owner_guid: u64,
    pub item_guid: u64,
    pub entry: u32,
    pub stack_count: u32,
}
crate::outside_table_catalog!(game_deleted_item);

fn lost_item(item: &ItemInstance) -> DeletedItem {
    DeletedItem {
        id: 0,
        owner_guid: item.owner_guid,
        item_guid: item.guid,
        entry: item.entry,
        stack_count: item.stack_count,
    }
}

// Item::LoadFromDB corrects stale durability when the template maximum has fallen.
fn clamp_saved_durability(item: &mut ItemInstance, maximum: u32) -> bool {
    if item.durability <= maximum {
        return false;
    }
    item.durability = maximum;
    true
}

pub(crate) fn reconcile_saved_items(ctx: &ReducerContext, owner: u64) -> bool {
    let templates = ctx.db.game_item_template();
    let mut changed = false;
    for mut item in owned_items(ctx, owner) {
        if let Some(template) = templates.entry().find(item.entry) {
            if clamp_saved_durability(&mut item, template.max_durability) {
                item.update(ctx);
                changed = true;
            }
        } else {
            ctx.db.game_deleted_item().insert(lost_item(&item));
            ItemInstance::delete(ctx, item.guid);
            crate::mail_text::drop_letter_text(ctx, item.item_text_id);
            changed = true;
        }
    }
    changed
}

/// Player::_LoadInventory loads equipment before the backpack and then bag contents.
/// Keep the first valid placement, so a second quiver or a conflicting off hand loses.
pub(crate) fn check_saved_slots(ctx: &ReducerContext, owner: u64) -> Result<(), String> {
    let player = crate::helpers::live_entity(ctx, owner)?;
    let mut items = owned_items(ctx, owner);
    items.sort_by_key(|i| {
        (
            i.address().container().is_some(),
            i.slot,
            i.bank_position,
            i.guid,
        )
    });
    let mut accepted = std::collections::HashSet::new();
    let mut counts = std::collections::HashMap::<u32, u32>::new();
    let mut rejected = Vec::new();
    for item in items {
        let Some(template) = ctx.db.game_item_template().entry().find(item.entry) else {
            continue;
        };
        let count = counts.entry(item.entry).or_default();
        let total = count.saturating_add(item.stack_count);
        if !accepted.contains(&item.address())
            && (template.max_count == 0 || total <= template.max_count)
            && saved_slot_valid(ctx, &player, &item, &template)
        {
            accepted.insert(item.address());
            *count = total;
            continue;
        }
        let mut snapshot = super::ItemSnapshot::from(&item);
        snapshot.dynflags = super::dynflags::carried(ctx, item.guid);
        rejected.push((super::DetachedItem::detach(ctx, item), snapshot));
    }
    for (original, snapshot) in rejected.into_iter().rev() {
        let letter = recovery_letter(owner, snapshot);
        crate::mail::insert_letter_with_guid(ctx, original.item_guid, Some(original), letter)?;
    }
    Ok(())
}

fn recovery_letter(owner: u64, snapshot: super::ItemSnapshot) -> crate::mail::Letter {
    crate::mail::Letter::from_character(
        owner,
        owner,
        "Item could not be equipped".into(),
        String::new(),
        0,
        0,
        snapshot,
    )
}

fn saved_slot_valid(
    ctx: &ReducerContext,
    player: &crate::WorldEntity,
    item: &ItemInstance,
    template: &crate::ItemTemplate,
) -> bool {
    let address = item.address();
    if !valid_dest_slot(item.slot) || (item.bank_position != 0 && !BANK_BAGS.contains(&item.slot)) {
        return false;
    }
    if item.slot <= BAG_SLOT_END_INCL || address.bank_socket() {
        if address.bank_socket() && item.slot - *BANK_BAGS.start() >= player.bank_bag_slots {
            return false;
        }
        if item.slot == equip_slot::OFFHAND
            && item_in_slot(ctx, player.guid, equip_slot::MAINHAND)
                .and_then(|main| ctx.db.game_item_template().entry().find(main.entry))
                .is_some_and(|main| main.inventory_type == invtype::TWO_HAND_WEAPON)
        {
            return false;
        }
        return validate_placement(ctx, player, template, item.slot, None, true).is_ok()
            && meets_required_reputation(
                template.required_reputation_faction,
                template.required_reputation_rank,
                crate::reputation::reputation(
                    ctx,
                    player.guid,
                    template.required_reputation_faction,
                ),
            );
    }
    validate_bag_dest_slot(ctx, player.guid, address).is_ok()
        && check_slot_family(ctx, player.guid, item.entry, address).is_ok()
}

fn wearable_bag(template: &crate::ItemTemplate) -> bool {
    matches!(template.class, 1 | QUIVER_CLASS)
        && template.inventory_type == invtype::BAG
        && template.container_slots > 0
}

fn fits_equipment_slot(
    template: &crate::ItemTemplate,
    slot: u8,
    class: u8,
    can_dual_wield: bool,
) -> bool {
    if slot >= BAG_SLOT_START {
        wearable_bag(template)
    } else if template.inventory_type == invtype::RELIC {
        slot == equip_slot::RANGED && super::rules::can_equip_relic(class, template.subclass)
    } else if slot == equip_slot::OFFHAND && template.inventory_type == invtype::WEAPON_OFFHAND {
        template.class == lyracore_shared::item::item_class::WEAPON && can_dual_wield
    } else {
        can_equip_into(
            template.class,
            template.inventory_type,
            slot,
            can_dual_wield,
        )
    }
}

fn check_equip(
    ctx: &ReducerContext,
    player_guid: u64,
    tmpl: &crate::ItemTemplate,
    to_slot: u8,
    moving: Option<u64>,
) -> Result<(), ItemRefusal> {
    validate_equipment(ctx, player_guid, tmpl, to_slot, moving)
        .map_err(|result| equipment_refusal(result, tmpl.required_level))?;
    let standing =
        crate::reputation::reputation(ctx, player_guid, tmpl.required_reputation_faction);
    if !meets_required_reputation(
        tmpl.required_reputation_faction,
        tmpl.required_reputation_rank,
        standing,
    ) {
        return Err(ItemRefusal::RequiredReputation);
    }
    Ok(())
}

/// `moving` is the Item that leaves its own slot for `slot`, if it is already owned.
pub(super) fn validate_equipment(
    ctx: &ReducerContext,
    character_guid: u64,
    template: &crate::ItemTemplate,
    slot: u8,
    moving: Option<u64>,
) -> Result<(), lyracore_protocol::messages::vanilla::InventoryResult> {
    use lyracore_protocol::messages::vanilla::InventoryResult;
    let character = crate::helpers::live_entity(ctx, character_guid)
        .map_err(|_| InventoryResult::ItemNotFound)?;
    if crate::spell::is_stunned(ctx, character_guid) {
        return Err(InventoryResult::YouAreStunned);
    }
    if character.combat_active && !changes_equip_state_in_combat(template) {
        return Err(InventoryResult::NotInCombat);
    }
    if crate::native::logout::is_logging_out(ctx, character_guid) {
        return Err(InventoryResult::YouAreStunned);
    }
    if character.combat_active
        && template.class == lyracore_shared::item::item_class::WEAPON
        && !super::equip::weapon_switch_ready(ctx, &character)
    {
        return Err(InventoryResult::CantDoRightNow);
    }
    validate_placement(ctx, &character, template, slot, moving, false)
}

fn validate_placement(
    ctx: &ReducerContext,
    character: &crate::WorldEntity,
    template: &crate::ItemTemplate,
    slot: u8,
    moving: Option<u64>,
    loading: bool,
) -> Result<(), lyracore_protocol::messages::vanilla::InventoryResult> {
    use lyracore_protocol::messages::vanilla::InventoryResult;
    let character_guid = character.guid;
    let can_dual_wield = crate::spell::knows_spell(
        ctx,
        character_guid,
        lyracore_shared::constants::dual_wield::SPELL_ID,
    );
    if !fits_equipment_slot(template, slot, character.class(), can_dual_wield) {
        return Err(InventoryResult::ItemCantBeEquipped);
    }
    check_user_requirements(ctx, character, template, loading)?;
    if !meets_required_level(character.level, template.required_level) {
        return Err(InventoryResult::CantEquipLevelI);
    }
    if !has_proficiency(ctx, character, template) {
        return Err(InventoryResult::NoRequiredProficiency);
    }
    if template.class == QUIVER_CLASS && !BANK_BAGS.contains(&slot) {
        let other_bags = (BAG_SLOT_START..=BAG_SLOT_END_INCL)
            .filter(|&bag_slot| bag_slot != slot && (!loading || bag_slot < slot))
            .filter_map(|bag_slot| item_in_slot(ctx, character_guid, bag_slot))
            .filter(|bag| Some(bag.guid) != moving)
            .filter_map(|bag| ctx.db.game_item_template().entry().find(bag.entry));
        check_one_quiver(other_bags)?;
    }
    Ok(())
}

// ItemPrototype `Class` of a quiver or ammo pouch, and `SubClass` of an ammo pouch.
const QUIVER_CLASS: u8 = 11;
const AMMO_POUCH_SUBCLASS: u8 = 3;

/// vmangos `Player::CanEquipItem`: a quiver or ammo pouch joins no other one; the error names the
/// one already worn.
fn check_one_quiver(
    other_bags: impl IntoIterator<Item = crate::ItemTemplate>,
) -> Result<(), lyracore_protocol::messages::vanilla::InventoryResult> {
    use lyracore_protocol::messages::vanilla::InventoryResult;
    match other_bags.into_iter().find(|bag| bag.class == QUIVER_CLASS) {
        Some(worn) if worn.subclass == AMMO_POUCH_SUBCLASS => {
            Err(InventoryResult::CanEquipOnly1Ammopouch)
        }
        Some(_) => Err(InventoryResult::CanEquipOnly1Quiver),
        None => Ok(()),
    }
}

fn has_proficiency(
    ctx: &ReducerContext,
    character: &crate::WorldEntity,
    template: &crate::ItemTemplate,
) -> bool {
    item_proficiency(
        template,
        |line| crate::skill::skill_value(ctx, character.guid, line, false),
        || {
            Proficiency::from_spellbook(character.class(), |spell_id| {
                crate::spell::knows_spell(ctx, character.guid, spell_id)
            })
        },
    )
}

// GetProficiencySkill has exceptions that the client weapon mask cannot express.
fn item_proficiency(
    template: &crate::ItemTemplate,
    skill: impl FnOnce(u32) -> u32,
    learned: impl FnOnce() -> Proficiency,
) -> bool {
    use lyracore_shared::item::{item_class, weapon_subclass};
    match (template.class, template.subclass) {
        (item_class::WEAPON, weapon_subclass::FISHING_POLE) => {
            skill(crate::skill::skill_line::FISHING) != 0
        }
        (item_class::WEAPON, 17) => skill(253) != 0, // Assassination
        (item_class::ARMOR, _) if template.inventory_type == invtype::RELIC => true,
        (item_class::WEAPON, 0..=8 | 10 | 13 | 15 | 16 | 18 | 19) | (item_class::ARMOR, _) => {
            learned().can_equip(template.class, template.subclass)
        }
        _ => true,
    }
}

/// vmangos `Player::CanUseItem`: the class and race masks, the required skill and its rank, the
/// required spell, then the required honor rank, which the highest rank ever held meets.
fn check_user_requirements(
    ctx: &ReducerContext,
    character: &crate::WorldEntity,
    template: &crate::ItemTemplate,
    loading: bool,
) -> Result<(), lyracore_protocol::messages::vanilla::InventoryResult> {
    use lyracore_protocol::messages::vanilla::InventoryResult;
    if !mask_admits(
        template.allowed_class,
        character.class(),
        ZeroMask::AdmitsNone,
    ) || !mask_admits(
        template.allowed_race,
        character.race(),
        ZeroMask::AdmitsNone,
    ) {
        return Err(InventoryResult::YouCanNeverUseThatItem);
    }
    let current_skill =
        crate::skill::skill_value(ctx, character.guid, template.required_skill, false) as u16;
    if template.required_skill != 0 && current_skill == 0 {
        return Err(InventoryResult::NoRequiredProficiency);
    }
    if !meets_required_skill(
        template.required_skill,
        template.required_skill_rank,
        Some(current_skill),
    ) {
        return Err(InventoryResult::CantEquipSkill);
    }
    if template.required_spell != 0
        && !crate::spell::knows_spell(ctx, character.guid, template.required_spell)
    {
        return Err(InventoryResult::NoRequiredProficiency);
    }
    // Player::CanUseItem skips rank while loading saved equipment.
    if loading {
        return Ok(());
    }
    let highest_rank = u32::from(crate::honor::highest_rank(ctx, character.guid));
    if !meets_required_honor_rank(highest_rank, template.required_honor_rank) {
        return Err(InventoryResult::CantEquipRank);
    }
    Ok(())
}

fn equipment_refusal(
    result: lyracore_protocol::messages::vanilla::InventoryResult,
    required_level: u8,
) -> ItemRefusal {
    use lyracore_protocol::messages::vanilla::InventoryResult;
    match result {
        InventoryResult::YouCanNeverUseThatItem => ItemRefusal::ItemNotUsable,
        InventoryResult::NoRequiredProficiency => ItemRefusal::NoProficiency,
        InventoryResult::CantEquipLevelI => ItemRefusal::CantEquipLevel(required_level),
        InventoryResult::CantEquipSkill => ItemRefusal::RequiredSkill,
        InventoryResult::CantEquipRank => ItemRefusal::CantEquipRank,
        InventoryResult::CanEquipOnly1Quiver => ItemRefusal::CanEquipOnlyOneQuiver,
        InventoryResult::CanEquipOnly1Ammopouch => ItemRefusal::CanEquipOnlyOneAmmoPouch,
        InventoryResult::CantDoRightNow => ItemRefusal::NotRightNow,
        InventoryResult::NotInCombat => ItemRefusal::NotInCombat,
        InventoryResult::YouAreStunned => ItemRefusal::YouAreStunned,
        _ => ItemRefusal::CannotEquip,
    }
}

/// vmangos `Player::CanUseAmmo`: `CanUseItem` without the reputation check.
pub(crate) fn check_can_use_ammo(
    ctx: &ReducerContext,
    user: &crate::WorldEntity,
    template: &crate::ItemTemplate,
) -> Result<(), ItemRefusal> {
    if user.dead {
        return Err(ItemRefusal::PlayerDead);
    }
    check_user_requirements(ctx, user, template, false)
        .map_err(|result| equipment_refusal(result, template.required_level))?;
    if !meets_required_level(user.level, template.required_level) {
        return Err(ItemRefusal::CantEquipLevel(template.required_level));
    }
    Ok(())
}

/// vmangos `Player::CanUseItem`: whether the user may read `template`.
pub(crate) fn check_can_use(
    ctx: &ReducerContext,
    user: &crate::WorldEntity,
    template: &crate::ItemTemplate,
) -> Result<(), ItemRefusal> {
    check_can_use_ammo(ctx, user, template)?;
    if !has_proficiency(ctx, user, template) {
        return Err(ItemRefusal::NoProficiency);
    }
    if !meets_required_reputation(
        template.required_reputation_faction,
        template.required_reputation_rank,
        crate::reputation::reputation(ctx, user.guid, template.required_reputation_faction),
    ) {
        return Err(ItemRefusal::RequiredReputation);
    }
    Ok(())
}

pub(crate) fn apply_equip_item(
    ctx: &ReducerContext,
    player_guid: u64,
    from_slot: impl Into<ItemSlot>,
) -> Result<(), ItemRefusal> {
    auto_equip(ctx, player_guid, from_slot.into(), &mut None)
}

/// On a refused return move the client needs the displaced item's GUID first.
pub(crate) fn auto_equip(
    ctx: &ReducerContext,
    player_guid: u64,
    from_slot: ItemSlot,
    displaced: &mut Option<u64>,
) -> Result<(), ItemRefusal> {
    let src = item_in_slot(ctx, player_guid, from_slot).ok_or_else(|| {
        refuse(
            ItemRefusal::ItemNotFound,
            format!("no item in slot {from_slot:?}"),
        )
    })?;
    let tmpl = ctx
        .db
        .game_item_template()
        .entry()
        .find(src.entry)
        .ok_or_else(|| {
            refuse(
                ItemRefusal::ItemNotFound,
                format!("no template for item entry {}", src.entry),
            )
        })?;
    if tmpl.inventory_type == invtype::BAG {
        let to_slot = first_free_bag_equip_slot(ctx, player_guid)
            .ok_or_else(|| refuse(ItemRefusal::CannotEquip, "all four bag slots are full"))?;
        return apply_item_move(ctx, player_guid, from_slot, to_slot);
    }
    let to_slot = auto_equip_slot(ctx, player_guid, tmpl.inventory_type).ok_or_else(|| {
        refuse(
            ItemRefusal::CannotEquip,
            format!("item {} is not equippable", src.entry),
        )
    })?;
    let mut reversed = false;
    let result = move_item_directed(
        ctx,
        player_guid,
        from_slot,
        to_slot.into(),
        MoveKind::AutoEquip,
        &mut reversed,
    );
    if reversed {
        *displaced = item_in_slot(ctx, player_guid, to_slot).map(|item| item.guid);
    }
    result
}

pub(super) fn displaced_off_hand(
    ctx: &ReducerContext,
    owned_after_move: Vec<ItemInstance>,
    moved: &[Option<u64>; 2],
) -> Result<Option<ItemInstance>, ItemRefusal> {
    let templates = ctx.db.game_item_template();
    off_hand_after_move(
        owned_after_move,
        moved,
        |entry| {
            templates
                .entry()
                .find(entry)
                .is_some_and(|template| template.inventory_type == invtype::TWO_HAND_WEAPON)
        },
        |item_entry, bag_entry| {
            let Some(item) = templates.entry().find(item_entry) else {
                return 0;
            };
            templates
                .entry()
                .find(bag_entry)
                .filter(|bag| item_fits_bag(&item, bag))
                .map_or(0, |bag| bag.container_slots)
        },
    )
}

// The off-hand slot counts as taken while the main hand holds a two-handed weapon.
fn auto_equip_slot(ctx: &ReducerContext, player_guid: u64, inventory_type: u8) -> Option<u8> {
    let can_dual_wield = crate::spell::knows_spell(
        ctx,
        player_guid,
        lyracore_shared::constants::dual_wield::SPELL_ID,
    );
    let two_hander_equipped = item_in_slot(ctx, player_guid, equip_slot::MAINHAND)
        .and_then(|item| ctx.db.game_item_template().entry().find(item.entry))
        .is_some_and(|template| template.inventory_type == invtype::TWO_HAND_WEAPON);
    resolve_equip_slot(inventory_type, can_dual_wield, |slot| {
        slot_occupied(ctx, player_guid, slot)
            || (slot == equip_slot::OFFHAND && two_hander_equipped)
    })
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn apply_equip_profile_upgrade(
    ctx: &ReducerContext,
    player_guid: u64,
    from_slot: u8,
) -> Result<bool, ItemRefusal> {
    if from_slot <= BAG_SLOT_END_INCL || !is_carried_slot(from_slot) {
        return Err(refuse(
            ItemRefusal::WrongSlot,
            "profile equipment must come from carried storage",
        ));
    }
    let candidate = item_in_slot(ctx, player_guid, from_slot).ok_or_else(|| {
        refuse(
            ItemRefusal::ItemNotFound,
            format!("no item in slot {from_slot}"),
        )
    })?;
    let candidate_template = ctx
        .db
        .game_item_template()
        .entry()
        .find(candidate.entry)
        .ok_or_else(|| {
            refuse(
                ItemRefusal::ItemNotFound,
                format!("no template for item entry {}", candidate.entry),
            )
        })?;

    let destination = if candidate_template.inventory_type == invtype::BAG {
        let Some(slot) = first_free_bag_equip_slot(ctx, player_guid) else {
            return Ok(false);
        };
        slot
    } else {
        auto_equip_slot(ctx, player_guid, candidate_template.inventory_type).ok_or_else(|| {
            refuse(
                ItemRefusal::CannotEquip,
                format!("item {} is not equippable", candidate.entry),
            )
        })?
    };

    if let Some(equipped) = item_in_slot(ctx, player_guid, destination) {
        let Some(equipped_template) = ctx.db.game_item_template().entry().find(equipped.entry)
        else {
            return Ok(false);
        };
        if equipped_template.item_level >= candidate_template.item_level {
            return Ok(false);
        }
    }
    apply_equip_item(ctx, player_guid, from_slot)?;
    Ok(true)
}

/// CMSG_AUTOSTORE_BAG_ITEM into `bag`; false when the stack already sits where it would go.
pub(crate) fn apply_autostore_item(
    ctx: &ReducerContext,
    player_guid: u64,
    from_slot: ItemSlot,
    bag: u8,
) -> Result<bool, ItemRefusal> {
    // NULL_BAG searches all storage. INVENTORY_SLOT_BAG_0 (255) prefers the backpack.
    let room = if bag == 0 {
        Room::Anywhere
    } else {
        Room::Bag(bag)
    };
    store_item(ctx, player_guid, from_slot, room)
}

/// Where [`store_item`] looks: vmangos `CanStoreItem` with no bag or a named one, or `CanBankItem`.
#[derive(Clone, Copy)]
enum Room {
    Anywhere,
    Bag(u8),
    Bank(u8),
}

// Merging must never turn bound items into a tradable stack.
fn same_stack(src: &ItemInstance, dst: &ItemInstance) -> bool {
    src.entry == dst.entry
        && src.random_property_id == dst.random_property_id
        && src.soulbound == dst.soulbound
}

fn storage_order(
    ctx: &ReducerContext,
    owned: &[ItemInstance],
    src: &ItemInstance,
    template: &crate::ItemTemplate,
    room: Room,
) -> Vec<ItemSlot> {
    let player_guid = src.owner_guid;
    let mut order = match room {
        Room::Anywhere => placement_in(ctx, player_guid, owned, template, None).in_order(),
        Room::Bag(bag) => placement_in(ctx, player_guid, owned, template, None)
            .named_first(|slot| in_named_bag(bag, slot)),
        Room::Bank(bag) => return bank_placement(ctx, owned, Some(src), template, bag),
    }
    .into_iter()
    .map(ItemSlot::from)
    .collect::<Vec<_>>();
    order.retain(|slot| {
        owned
            .iter()
            .filter(|held| held.address() == *slot)
            .all(|held| same_stack(src, held))
    });
    // HandleAutoStoreBagItemOpcode calls CanStoreItem even for a named
    // bank bag. Overflow goes back to carried storage.
    if let Room::Bag(bag) = room {
        if BANK_BAGS.contains(&bag) {
            let mut preferred = bank_placement(ctx, owned, Some(src), template, bag);
            preferred.retain(|slot| slot.slot == bag);
            preferred.extend(order);
            return preferred;
        }
    }
    order
}

fn store_item(
    ctx: &ReducerContext,
    player_guid: u64,
    from_slot: ItemSlot,
    room: Room,
) -> Result<bool, ItemRefusal> {
    let src = item_in_slot(ctx, player_guid, from_slot).ok_or(ItemRefusal::ItemNotFound)?;
    // HandleAutoStoreBagItemOpcode validates the destination before bank and unequip checks.
    let worn = match room {
        Room::Bag(u8::MAX) | Room::Anywhere | Room::Bank(u8::MAX) => None,
        Room::Bag(bag) | Room::Bank(bag) if mounted(bag.into()) => {
            Some(item_in_slot(ctx, player_guid, bag).ok_or(ItemRefusal::WrongSlot)?)
        }
        Room::Bag(_) | Room::Bank(_) => return Err(ItemRefusal::WrongSlot),
    };
    if is_bank_slot(from_slot.slot)
        || matches!(room, Room::Bank(_))
        || worn.as_ref().is_some_and(|bag| bag.address().bank_socket())
    {
        bank_access(ctx, player_guid)?;
    }
    check_unequip(ctx, &src, false)?;
    let template = ctx
        .db
        .game_item_template()
        .entry()
        .find(src.entry)
        .ok_or(ItemRefusal::ItemNotFound)?;
    if let Some(worn) = worn {
        if worn.guid == src.guid {
            return Err(refuse(ItemRefusal::Internal, "a bag cannot store itself"));
        }
        let bag = ctx
            .db
            .game_item_template()
            .entry()
            .find(worn.entry)
            .ok_or(ItemRefusal::Internal)?;
        if !item_fits_bag(&template, &bag) {
            return Err(ItemRefusal::WrongBag);
        }
    }
    let mut owned = owned_items(ctx, player_guid);
    owned.retain(|item| item.guid != src.guid);
    let order = storage_order(ctx, &owned, &src, &template, room);
    let destinations = fill_slots(
        order,
        |slot| stack_in(&owned, slot),
        src.stack_count,
        template.max_stack,
    )
    .ok_or_else(|| {
        let reason = match room {
            Room::Bank(_) => ItemRefusal::BankFull,
            Room::Anywhere | Room::Bag(_) => ItemRefusal::InventoryFull,
        };
        refuse(reason, "no room to store the item")
    })?;
    if destinations.iter().map(|&(slot, _)| slot).eq([from_slot]) {
        return Ok(false);
    }
    for (to_slot, _) in destinations {
        move_item(ctx, player_guid, from_slot, to_slot, MoveKind::Store)?;
    }
    Ok(true)
}

/// Whether `slot` is in the bag a client names: an equipped bag slot, or 255 for the backpack.
pub(super) fn in_named_bag(bag: u8, slot: u8) -> bool {
    match bag_content_parts(slot) {
        Some((held_in, _)) => held_in == bag,
        None => bag == u8::MAX,
    }
}

/// The stack count in `slot` of `owned`; zero for an empty slot.
pub(super) fn stack_in(owned: &[ItemInstance], slot: impl Into<ItemSlot>) -> u32 {
    let slot = slot.into();
    owned
        .iter()
        .find(|held| held.address() == slot && held.stack_count > 0)
        .map_or(0, |held| held.stack_count)
}

/// Splits `count` over `order` by what each `held` stack lacks of `max_stack`; none if too much.
pub(super) fn fill_slots<S: Copy + Eq>(
    order: impl IntoIterator<Item = S>,
    held: impl Fn(S) -> u32,
    mut count: u32,
    max_stack: u32,
) -> Option<Vec<(S, u32)>> {
    let mut destinations: Vec<(S, u32)> = Vec::new();
    for slot in order {
        if count == 0 {
            break;
        }
        if destinations.iter().any(|&(planned, _)| planned == slot) {
            continue;
        }
        let take = count.min(max_stack.max(1).saturating_sub(held(slot)));
        if take != 0 {
            destinations.push((slot, take));
            count -= take;
        }
    }
    (count == 0).then_some(destinations)
}

pub(crate) fn apply_unequip_item(
    ctx: &ReducerContext,
    player_guid: u64,
    from_slot: u8,
) -> Result<(), ItemRefusal> {
    if from_slot > equip_slot::END {
        return Err(refuse(
            ItemRefusal::WrongSlot,
            format!("slot {from_slot} is not an equipment slot"),
        ));
    }
    if !slot_occupied(ctx, player_guid, from_slot) {
        return Err(refuse(
            ItemRefusal::ItemNotFound,
            format!("no item equipped in slot {from_slot}"),
        ));
    }
    store_item(ctx, player_guid, from_slot.into(), Room::Anywhere).map(|_| ())
}

const BACKPACK_SLOT_END: u8 = starter_item::BACKPACK_SLOT_0 + 16;

const BAG_SLOT_START: u8 = 19;
const BAG_SLOT_END_INCL: u8 = 22;

// The client's 32 keyring slot fields; a level opens only the first of them.
const KEYRING_SLOT_START: u8 = 81;
const KEYRING_SLOT_END: u8 = 113;
// ItemPrototype `BagFamily` of a key.
pub(super) const BAG_FAMILY_KEYS: u32 = 9;

pub(super) fn is_keyring_slot(slot: u8) -> bool {
    (KEYRING_SLOT_START..KEYRING_SLOT_END).contains(&slot)
}

// vmangos `Player::GetMaxKeyringSize`.
fn keyring_slots(level: u32) -> std::ops::Range<u8> {
    let size = match level {
        61.. => 16,
        50..=60 => 12,
        40..=49 => 8,
        _ => 4,
    };
    KEYRING_SLOT_START..KEYRING_SLOT_START + size
}

pub(crate) fn valid_dest_slot(to_slot: u8) -> bool {
    to_slot < BACKPACK_SLOT_END
        || is_bank_slot(to_slot)
        || is_keyring_slot(to_slot)
        || bag_content_parts(to_slot).is_some()
}

const BANK_SLOT_START: u8 = 39;
const BANK_SLOT_END_INCL: u8 = 62;

pub(crate) fn is_bank_slot(slot: u8) -> bool {
    (BANK_SLOT_START..=BANK_SLOT_END_INCL).contains(&slot) || BANK_BAGS.contains(&slot)
}

pub(crate) use lyracore_shared::item::is_carried_slot;

pub(crate) fn is_equipped_bag_slot(slot: u8) -> bool {
    (BAG_SLOT_START..=BAG_SLOT_END_INCL).contains(&slot)
}

pub(crate) fn is_unequipped_carried_slot(slot: u8) -> bool {
    slot > BAG_SLOT_END_INCL && is_carried_slot(slot)
}

// vmangos CanChangeEquipStateInCombat: weapon or projectile class; shield, holdable or relic.
pub(crate) fn changes_equip_state_in_combat(template: &crate::ItemTemplate) -> bool {
    matches!(template.class, 2 | 6) || matches!(template.inventory_type, 14 | 23 | 28)
}

// A valid flat slot still needs an equipped bag with enough capacity.
pub(crate) fn validate_bag_dest_slot(
    ctx: &ReducerContext,
    player_guid: u64,
    to_slot: impl Into<ItemSlot>,
) -> Result<(), ItemRefusal> {
    let to_slot = to_slot.into();
    if to_slot.slot <= BANK_SLOT_END_INCL || to_slot.bank_socket() || is_keyring_slot(to_slot.slot)
    {
        return Ok(());
    }
    let (bag_equip_slot, slot_in_bag) = to_slot.container().ok_or_else(|| {
        refuse(
            ItemRefusal::WrongSlot,
            format!("slot {to_slot:?} is in no bag"),
        )
    })?;
    let bag_inst = item_in_slot(ctx, player_guid, bag_equip_slot).ok_or_else(|| {
        refuse(
            ItemRefusal::WrongSlot,
            format!("no bag equipped in slot {bag_equip_slot}"),
        )
    })?;
    let bag_tmpl = ctx
        .db
        .game_item_template()
        .entry()
        .find(bag_inst.entry)
        .ok_or_else(|| refuse(ItemRefusal::WrongSlot, "equipped bag has no template"))?;
    if slot_in_bag >= bag_tmpl.container_slots {
        return Err(refuse(
            ItemRefusal::WrongSlot,
            format!(
                "slot {} out of range for bag with {} slots",
                slot_in_bag, bag_tmpl.container_slots
            ),
        ));
    }
    Ok(())
}

/// vmangos `Player::_CanStoreItem_InSpecificSlot`: whether the keyring or the bag at `to_slot`
/// takes the item. Every other slot takes it.
fn check_slot_family(
    ctx: &ReducerContext,
    player_guid: u64,
    entry: u32,
    to_slot: ItemSlot,
) -> Result<(), ItemRefusal> {
    let bag_slot = to_slot.container().map(|(bag_slot, _)| bag_slot);
    if !is_keyring_slot(to_slot.slot) && bag_slot.is_none() {
        return Ok(());
    }
    let templates = ctx.db.game_item_template();
    let item = templates
        .entry()
        .find(entry)
        .ok_or(ItemRefusal::ItemNotFound)?;
    let admitted = if is_keyring_slot(to_slot.slot) {
        item.bag_family == BAG_FAMILY_KEYS
    } else {
        bag_slot
            .and_then(|bag_slot| item_in_slot(ctx, player_guid, bag_slot))
            .and_then(|bag| templates.entry().find(bag.entry))
            .is_some_and(|bag| item_fits_bag(&item, &bag))
    };
    if admitted {
        Ok(())
    } else {
        Err(ItemRefusal::WrongBag)
    }
}

fn check_bank_bag(
    ctx: &ReducerContext,
    owner: u64,
    template: &crate::ItemTemplate,
    slot: u8,
) -> Result<(), ItemRefusal> {
    if !matches!(template.class, 1 | 11)
        || template.inventory_type != invtype::BAG
        || template.container_slots == 0
    {
        return Err(ItemRefusal::WrongSlot);
    }
    let player = crate::helpers::live_entity(ctx, owner).map_err(|_| ItemRefusal::ItemNotFound)?;
    if slot - *BANK_BAGS.start() >= player.bank_bag_slots {
        return Err(ItemRefusal::MustPurchaseThatBagSlot);
    }
    check_can_use(ctx, &player, template)
}

pub(crate) fn bank_access(ctx: &ReducerContext, player_guid: u64) -> Result<(), ItemRefusal> {
    use crate::native::game_native_player;
    use crate::npc_interaction::{gate, nearby, NpcService::Banker};

    match ctx
        .db
        .game_native_player()
        .character_guid()
        .find(player_guid)
    {
        // Only a successful CheckBanker can set the current banker to the caller.
        Some(player) if player.current_banker_guid == player_guid => Ok(()),
        Some(player) => gate(ctx, player_guid, player.current_banker_guid, Banker).map(drop),
        // Operator reducers can act without a native world session.
        None => nearby(ctx, player_guid, Banker).map(drop),
    }
    .map_err(|refusal| refuse(ItemRefusal::BankUnavailable, refusal))
}

pub(super) fn free_inventory_slots(
    owned: &[ItemInstance],
    mut bag_capacity: impl FnMut(u32) -> u8,
) -> Vec<u8> {
    let occupied: std::collections::HashSet<u8> = owned
        .iter()
        .filter(|item| item.stack_count > 0)
        .map(|item| item.slot)
        .collect();
    let mut free: Vec<u8> = (starter_item::BACKPACK_SLOT_0..BACKPACK_SLOT_END)
        .filter(|slot| !occupied.contains(slot))
        .collect();
    for bag_slot in BAG_SLOT_START..=BAG_SLOT_END_INCL {
        let Some(bag) = owned
            .iter()
            .find(|item| item.slot == bag_slot && item.stack_count > 0)
        else {
            continue;
        };
        free.extend(
            (0..bag_capacity(bag.entry))
                .filter_map(|position| bag_content_slot(bag_slot, position))
                .filter(|slot| !occupied.contains(slot)),
        );
    }
    free
}

/// A general container; every other bag takes only its own family.
pub(super) fn is_plain_bag(bag: &crate::ItemTemplate) -> bool {
    bag.class == 1 && bag.subclass == 0
}

/// The free slots a new stack of `item` may take, in vmangos `Player::CanStoreItem` order: the
/// keyring for a key, the item's specialised bags, the backpack, then the plain bags.
fn free_slots_for(
    owned: &[ItemInstance],
    item: &crate::ItemTemplate,
    level: u32,
    bag: impl Fn(u32) -> Option<crate::ItemTemplate>,
) -> Vec<u8> {
    let fitting = |specialised: bool| {
        free_inventory_slots(owned, |entry| {
            bag(entry)
                .filter(|bag| is_plain_bag(bag) != specialised && item_fits_bag(item, bag))
                .map_or(0, |bag| bag.container_slots)
        })
    };
    keyring_slots(level)
        .filter(|_| item.bag_family == BAG_FAMILY_KEYS)
        .filter(|slot| {
            owned
                .iter()
                .all(|held| held.slot != *slot || held.stack_count == 0)
        })
        .chain(
            fitting(true)
                .into_iter()
                .filter(|slot| bag_content_parts(*slot).is_some()),
        )
        .chain(fitting(false))
        .collect()
}

/// The partial stacks `item` tops up in `CanStoreItem` order, of `random_property_id` if given.
fn partial_stacks_for(
    owned: &[ItemInstance],
    item: &crate::ItemTemplate,
    random_property_id: Option<u32>,
    bag: impl Fn(u32) -> Option<crate::ItemTemplate>,
) -> Vec<u8> {
    let mut order: Vec<u8> = (KEYRING_SLOT_START..KEYRING_SLOT_END)
        .chain(starter_item::BACKPACK_SLOT_0..BACKPACK_SLOT_END)
        .collect();
    for specialised in [true, false] {
        for bag_slot in BAG_SLOT_START..=BAG_SLOT_END_INCL {
            let capacity = owned
                .iter()
                .find(|held| held.slot == bag_slot && held.stack_count > 0)
                .and_then(|held| bag(held.entry))
                .filter(|worn| is_plain_bag(worn) != specialised && item_fits_bag(item, worn))
                .map_or(0, |worn| worn.container_slots);
            order.extend((0..capacity).filter_map(|position| bag_content_slot(bag_slot, position)));
        }
    }
    let max_stack = item.max_stack.max(1);
    order.retain(|slot| {
        owned.iter().any(|held| {
            held.slot == *slot
                && held.entry == item.entry
                && random_property_id.is_none_or(|property| held.random_property_id == property)
                && (1..max_stack).contains(&held.stack_count)
        })
    });
    order
}

/// Where a stack goes: it tops up the `partial` stacks, then takes the `empty` slots.
pub(super) struct Placement {
    pub(super) partial: Vec<u8>,
    pub(super) empty: Vec<u8>,
}

impl Placement {
    pub(super) fn in_order(self) -> Vec<u8> {
        [self.partial, self.empty].concat()
    }

    /// vmangos `CanStoreItem(bag, NULL_SLOT)`: the slots `in_bag` keeps first, then the rest.
    pub(super) fn named_first(self, in_bag: impl Fn(u8) -> bool) -> Vec<u8> {
        let (named_partial, partial): (Vec<u8>, Vec<u8>) =
            self.partial.into_iter().partition(|slot| in_bag(*slot));
        let (named_empty, empty): (Vec<u8>, Vec<u8>) =
            self.empty.into_iter().partition(|slot| in_bag(*slot));
        [named_partial, named_empty, partial, empty].concat()
    }
}

pub(super) fn placement_for(
    owned: &[ItemInstance],
    item: &crate::ItemTemplate,
    random_property_id: Option<u32>,
    level: u32,
    bag: impl Fn(u32) -> Option<crate::ItemTemplate>,
) -> Placement {
    Placement {
        partial: partial_stacks_for(owned, item, random_property_id, &bag),
        empty: free_slots_for(owned, item, level, &bag),
    }
}

/// [`Placement`] against `owned`, a plan or the stored Items; an opened stack takes no merge.
pub(super) fn placement_in(
    ctx: &ReducerContext,
    owner_guid: u64,
    owned: &[ItemInstance],
    item: &crate::ItemTemplate,
    random_property_id: Option<u32>,
) -> Placement {
    let level =
        crate::helpers::acting_entity_by_guid(ctx, owner_guid).map_or(1, |entity| entity.level);
    let mut placement = placement_for(owned, item, random_property_id, level, |entry| {
        ctx.db.game_item_template().entry().find(entry)
    });
    placement
        .partial
        .retain(|slot| merges_into(ctx, owned, *slot));
    placement
}

// vmangos Item::CanBeMergedPartlyWith refuses a stack with generated loot.
fn merges_into(ctx: &ReducerContext, owned: &[ItemInstance], slot: u8) -> bool {
    owned
        .iter()
        .filter(|held| held.slot == slot && held.guid != 0)
        .all(|held| !crate::loot::has_generated_loot(ctx, held.guid))
}

/// CanBankItem merges in base, specialised, plain order. Empty specialised
/// positions precede empty base slots. A named bag gets both passes first.
fn bank_placement(
    ctx: &ReducerContext,
    owned: &[ItemInstance],
    merge_from: Option<&ItemInstance>,
    template: &crate::ItemTemplate,
    named: u8,
) -> Vec<ItemSlot> {
    let bank: std::collections::HashMap<_, _> = owned
        .iter()
        .filter(|item| is_bank_slot(item.slot))
        .map(|item| (item.address(), item))
        .collect();
    let mut special = Vec::new();
    let mut plain = Vec::new();
    for slot in BANK_BAGS {
        let Some(bag) = bank
            .get(&ItemSlot::from(slot))
            .and_then(|item| ctx.db.game_item_template().entry().find(item.entry))
            .filter(|bag| item_fits_bag(template, bag))
        else {
            continue;
        };
        let positions = if is_plain_bag(&bag) {
            &mut plain
        } else {
            &mut special
        };
        positions.extend(
            (0..bag.container_slots.min(MAX_BAG_POSITIONS))
                .filter_map(|position| ItemSlot::in_bag(slot, position)),
        );
    }
    let base = (BANK_SLOT_START..=BANK_SLOT_END_INCL).map(ItemSlot::from);
    let mut order = Vec::new();
    if let Some(src) = merge_from {
        for slot in base.clone().chain(special.iter().chain(&plain).copied()) {
            if bank.get(&slot).is_some_and(|held| {
                same_stack(src, held)
                    && (1..template.max_stack).contains(&held.stack_count)
                    && !crate::loot::has_generated_loot(ctx, held.guid)
            }) {
                order.push(slot);
            }
        }
    }
    order.extend(
        special
            .into_iter()
            .chain(base)
            .chain(plain)
            .filter(|slot| !bank.contains_key(slot)),
    );
    if BANK_BAGS.contains(&named) {
        order.sort_by_key(|slot| slot.slot != named);
    }
    order
}

/// [`free_slots_for`] against `owned`, which may be a plan that differs from the stored items.
pub(super) fn free_slots_in(
    ctx: &ReducerContext,
    owner_guid: u64,
    owned: &[ItemInstance],
    item: &crate::ItemTemplate,
) -> Vec<u8> {
    let level =
        crate::helpers::acting_entity_by_guid(ctx, owner_guid).map_or(1, |entity| entity.level);
    free_slots_for(owned, item, level, |entry| {
        ctx.db.game_item_template().entry().find(entry)
    })
}

fn owned_items(ctx: &ReducerContext, owner_guid: u64) -> Vec<ItemInstance> {
    ctx.db
        .game_item_instance()
        .by_owner_guid()
        .filter(&owner_guid)
        .collect()
}

pub(super) fn free_slot_for(
    ctx: &ReducerContext,
    owner_guid: u64,
    item: &crate::ItemTemplate,
) -> Option<u8> {
    free_slots_in(ctx, owner_guid, &owned_items(ctx, owner_guid), item)
        .first()
        .copied()
}

/// vmangos `CountFreeInventorySlots`: the backpack and ordinary bags, no quiver or craft bag.
pub(super) fn free_ordinary_slots(ctx: &ReducerContext, owned: &[ItemInstance]) -> Vec<u8> {
    let templates = ctx.db.game_item_template();
    free_inventory_slots(owned, |entry| {
        templates
            .entry()
            .find(entry)
            .filter(is_plain_bag)
            .map_or(0, |bag| bag.container_slots)
    })
}

/// Whether an item of no bag family fits the backpack or a bag.
pub(crate) fn has_free_slot(ctx: &ReducerContext, owner_guid: u64) -> bool {
    !free_ordinary_slots(ctx, &owned_items(ctx, owner_guid)).is_empty()
}

/// Whether each of `arriving` finds an empty slot once `leaving` is gone. Unlike vmangos
/// `Player::CanStoreItems`, it counts no room in partial stacks.
pub(crate) fn can_receive(
    ctx: &ReducerContext,
    owner_guid: u64,
    leaving: &[ItemInstance],
    arriving: &[ItemInstance],
) -> bool {
    let mut held = owned_items(ctx, owner_guid);
    held.retain(|item| leaving.iter().all(|gone| gone.guid != item.guid));
    arriving.iter().all(|item| {
        // A missing template is no full inventory: delivery fails on it and rolls the request back.
        let Some(template) = ctx.db.game_item_template().entry().find(item.entry) else {
            return true;
        };
        let Some(slot) = free_slots_in(ctx, owner_guid, &held, &template)
            .first()
            .copied()
        else {
            return false;
        };
        held.push(ItemInstance {
            slot,
            ..item.clone()
        });
        true
    })
}

pub(super) fn item_fits_bag(item: &crate::ItemTemplate, bag: &crate::ItemTemplate) -> bool {
    if bag.bag_family != 0 && item.container_slots != 0 {
        return false;
    }
    match (bag.class, bag.subclass) {
        (1, 0) => true,
        (1, 1) => item.bag_family == 3,
        (1, 2) => item.bag_family == 6,
        (1, 3) => item.bag_family == 7,
        (11, 2) => item.bag_family == 1,
        (11, 3) => item.bag_family == 2,
        _ => false,
    }
}

// A two-hander sends the off-hand item to the first compatible free carried slot.
fn off_hand_after_move(
    mut owned_after_move: Vec<ItemInstance>,
    moved: &[Option<u64>; 2],
    is_two_hander: impl Fn(u32) -> bool,
    mut compatible_bag_capacity: impl FnMut(u32, u32) -> u8,
) -> Result<Option<ItemInstance>, ItemRefusal> {
    let in_slot = |slot| owned_after_move.iter().position(|item| item.slot == slot);
    let (Some(main_hand), Some(off_hand)) =
        (in_slot(equip_slot::MAINHAND), in_slot(equip_slot::OFFHAND))
    else {
        return Ok(None);
    };
    if !is_two_hander(owned_after_move[main_hand].entry) {
        return Ok(None);
    }
    let was_moved = |index: usize| moved.contains(&Some(owned_after_move[index].guid));
    match (was_moved(main_hand), was_moved(off_hand)) {
        (true, false) => {
            let free_slot = free_inventory_slots(&owned_after_move, |bag_entry| {
                compatible_bag_capacity(owned_after_move[off_hand].entry, bag_entry)
            })
            .first()
            .copied()
            .ok_or_else(|| {
                refuse(
                    ItemRefusal::InventoryFull,
                    "no free slot for the off-hand item",
                )
            })?;
            let mut off_hand = owned_after_move.swap_remove(off_hand);
            off_hand.slot = free_slot;
            Ok(Some(off_hand))
        }
        (false, true) => Err(refuse(
            ItemRefusal::TwoHandedWeaponEquipped,
            "the main hand holds a two-handed weapon",
        )),
        _ => Err(refuse(
            ItemRefusal::CannotEquip,
            "a two-handed weapon and an off-hand item cannot swap hands",
        )),
    }
}

pub(super) fn starter_bag_slot(
    ctx: &ReducerContext,
    owner: u64,
    template: &crate::ItemTemplate,
) -> Option<u8> {
    let slot = first_free_bag_equip_slot(ctx, owner)?;
    if !wearable_bag(template) {
        return None;
    }
    if template.class == QUIVER_CLASS {
        let worn = (BAG_SLOT_START..slot)
            .filter_map(|s| item_in_slot(ctx, owner, s))
            .filter_map(|bag| ctx.db.game_item_template().entry().find(bag.entry));
        check_one_quiver(worn).ok()?;
    }
    Some(slot)
}

// Player::AddStartingItems revisits the backpack in slot order once every bag is worn.
// Treat each stack's own slot as free so ordinary items stay put or fill earlier holes.
pub(super) fn repack_starter_items(ctx: &ReducerContext, owner: u64) {
    let mut owned = owned_items(ctx, owner);
    for slot in starter_item::BACKPACK_SLOT_0..BACKPACK_SLOT_END {
        let Some(index) = owned.iter().position(|item| item.slot == slot) else {
            continue;
        };
        let Some(template) = ctx.db.game_item_template().entry().find(owned[index].entry) else {
            continue;
        };
        let mut item = owned.swap_remove(index);
        if let Some(&dest) = free_slots_in(ctx, owner, &owned, &template).first() {
            if dest != slot {
                item.slot = dest;
                item = item.update(ctx);
            }
        }
        owned.push(item);
    }
}

fn first_free_bag_equip_slot(ctx: &ReducerContext, player_guid: u64) -> Option<u8> {
    (BAG_SLOT_START..=BAG_SLOT_END_INCL).find(|&slot| !slot_occupied(ctx, player_guid, slot))
}

/// Migration moves an overflow row intact, without merging away its identity.
pub(crate) fn first_free_storage_slot(
    ctx: &ReducerContext,
    player_guid: u64,
    item: &crate::ItemTemplate,
) -> Option<ItemSlot> {
    let owned = owned_items(ctx, player_guid);
    bank_placement(ctx, &owned, None, item, u8::MAX)
        .into_iter()
        .next()
        .or_else(|| {
            let templates = ctx.db.game_item_template();
            free_inventory_slots(&owned, |bag_entry| {
                templates
                    .entry()
                    .find(bag_entry)
                    .filter(|bag| item_fits_bag(item, bag))
                    .map_or(0, |bag| bag.container_slots)
            })
            .into_iter()
            .next()
            .map(ItemSlot::from)
        })
}

pub(crate) fn apply_auto_bank_item(
    ctx: &ReducerContext,
    player_guid: u64,
    slot: u8,
) -> Result<(), String> {
    BankTransfer::AutoStore
        .apply(ctx, player_guid, slot.into())
        .map(|_| ())
        .map_err(refused)
}

#[derive(Clone, Copy)]
pub(crate) enum BankTransfer {
    Deposit,
    AutoStore,
}

impl BankTransfer {
    pub(crate) fn apply(
        self,
        ctx: &ReducerContext,
        player_guid: u64,
        slot: ItemSlot,
    ) -> Result<bool, ItemRefusal> {
        let room = if matches!(self, Self::AutoStore) && is_bank_slot(slot.slot) {
            Room::Anywhere
        } else {
            Room::Bank(u8::MAX)
        };
        store_item(ctx, player_guid, slot, room)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fishing_poles_and_spears_check_their_skill_even_without_a_template_requirement() {
        let mut weapon = crate::ItemTemplate::blank(6256, "Fishing Pole");
        weapon.class = 2;
        let check = |weapon: &crate::ItemTemplate, known| {
            super::item_proficiency(weapon, |line| u32::from(line == known), || panic!())
        };
        weapon.subclass = 20;
        assert!(!check(&weapon, 0));
        assert!(check(&weapon, 356));
        weapon.subclass = 17;
        assert!(!check(&weapon, 356));
        assert!(check(&weapon, 253));
        weapon.subclass = 11;
        assert!(check(&weapon, 0));
    }

    #[test]
    fn equipment_refusals_distinguish_class_skill_and_level() {
        use super::equipment_refusal;
        use lyracore_protocol::messages::vanilla::InventoryResult as R;
        assert_eq!(
            equipment_refusal(R::YouCanNeverUseThatItem, 32),
            ItemRefusal::ItemNotUsable
        );
        assert_eq!(
            equipment_refusal(R::NoRequiredProficiency, 32),
            ItemRefusal::NoProficiency
        );
        assert_eq!(
            equipment_refusal(R::CantEquipLevelI, 32),
            ItemRefusal::CantEquipLevel(32)
        );
        assert_eq!(
            equipment_refusal(R::ItemCantBeEquipped, 32),
            ItemRefusal::CannotEquip
        );
    }

    #[test]
    fn conjured_expiry_requires_more_than_fifteen_offline_minutes() {
        assert!(!super::conjured_items_expired(0, 0, 1_800_000_000));
        assert!(!super::conjured_items_expired(2_000_000, 0, 1_000_000));
        assert!(!super::conjured_items_expired(1_000_000, 0, 901_999_999));
        assert!(super::conjured_items_expired(1_999_999, 0, 902_000_000));
    }

    #[test]
    fn conjured_items_do_not_expire_while_the_shard_is_down() {
        let hour = 3_600_000_000;
        assert!(!super::conjured_items_expired(1_000_000, 3_600, hour));
        assert!(!super::conjured_items_expired(
            1_000_000,
            3_600,
            hour + 900_999_999
        ));
        assert!(super::conjured_items_expired(
            1_000_000,
            3_600,
            hour + 901_000_000
        ));
        assert!(!super::conjured_items_expired(0, 3_600, 3 * hour));
    }

    use super::limited_to_another_place;
    use super::{
        equip_slot, free_slots_for, is_bank_slot, is_carried_slot, off_hand_after_move,
        valid_dest_slot, ItemRefusal, BACKPACK_SLOT_END, BANK_SLOT_END_INCL, BANK_SLOT_START,
    };
    use crate::ItemInstance;
    use lyracore_shared::constants::starter_item::BACKPACK_SLOT_0;
    use spacetimedb::Timestamp;

    #[test]
    fn is_bank_slot_covers_base_slots_and_six_sockets() {
        for slot in BANK_SLOT_START..=68 {
            assert!(is_bank_slot(slot), "slot {slot} is a bank slot");
        }
        for slot in [0u8, 38, 69, 80, 119, 120, 191, 192, 255] {
            assert!(!is_bank_slot(slot), "slot {slot} is not a bank slot");
        }
    }

    #[test]
    fn an_item_bound_to_a_map_or_zone_is_limited_anywhere_else() {
        // Alterac Valley (zone 2597) quest items and the Gordok inner door key (map 429).
        assert!(!limited_to_another_place(0, 0, 1, 14));
        assert!(!limited_to_another_place(2597, 0, 30, 2597));
        assert!(limited_to_another_place(2597, 0, 30, 2596));
        assert!(!limited_to_another_place(0, 429, 429, 2557));
        assert!(limited_to_another_place(0, 429, 0, 2557));
        assert!(limited_to_another_place(2557, 429, 429, 2558));
    }

    #[test]
    fn is_carried_slot_includes_bag_contents_and_excludes_the_bank() {
        for slot in [0u8, 18, 19, 22, 23, 38, 120, 191, 192, 247] {
            assert!(is_carried_slot(slot), "slot {slot} is carried");
        }
        for slot in BANK_SLOT_START..=BANK_SLOT_END_INCL {
            assert!(!is_carried_slot(slot), "bank slot {slot} is not carried");
        }
        for slot in [63u8, 68, 119, 248, 255] {
            assert!(!is_carried_slot(slot), "slot {slot} is not carry space");
        }
    }

    #[test]
    fn valid_dest_slot_admits_only_addressable_slots() {
        for slot in [0u8, 18, 19, 22, 23, 38] {
            assert!(valid_dest_slot(slot), "slot {slot} is in the 0..=38 range");
        }
        for slot in BANK_SLOT_START..=BANK_SLOT_END_INCL {
            assert!(valid_dest_slot(slot), "bank slot {slot} is a valid dest");
        }
        assert!(valid_dest_slot(63));
        assert!(valid_dest_slot(68));
        for slot in 81..=112 {
            assert!(valid_dest_slot(slot));
        }
        assert!(valid_dest_slot(80));
        assert!(valid_dest_slot(113));
        assert!(!valid_dest_slot(117));
        assert!(!valid_dest_slot(119));
        assert!(valid_dest_slot(120));
        assert!(valid_dest_slot(247));
        assert!(!valid_dest_slot(248));
        assert!(!valid_dest_slot(255));
    }

    #[test]
    fn split_planning_counts_a_repeated_target_once_and_requires_room_for_every_item() {
        let held = |slot| if slot == 23 { 18 } else { 17 };
        assert_eq!(
            super::fill_slots([23, 23, 24], held, 5, 20),
            Some(vec![(23, 2), (24, 3)])
        );
        assert_eq!(super::fill_slots([23, 23, 24], held, 6, 20), None);
    }

    const TWO_HANDER: u32 = 1;
    const SHIELD: u32 = 2;
    const ONE_HANDER: u32 = 3;
    const FILLER: u32 = 4;

    fn item(guid: u64, slot: u8, entry: u32) -> ItemInstance {
        ItemInstance {
            guid,
            entry,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            owner_guid: 1,
            slot,
            stack_count: 1,
            durability: 50,
            created_at: Timestamp::UNIX_EPOCH,
            enchant_id: 0,
            soulbound: false,
            random_property_id: 0,
            bank_position: 0,
            item_text_id: 0,
        }
    }

    #[test]
    fn saved_durability_respects_a_lower_maximum_without_repairing_wear() {
        let mut gear = item(2, equip_slot::HEAD, 109);
        assert!(!super::clamp_saved_durability(&mut gear, 75));
        assert_eq!(gear.durability, 50);
        assert!(super::clamp_saved_durability(&mut gear, 30));
        assert_eq!(gear.durability, 30);
        assert!(!super::clamp_saved_durability(&mut gear, 30));
        assert!(super::clamp_saved_durability(&mut gear, 0));
        assert!(!super::clamp_saved_durability(&mut gear, 50));
        assert_eq!(gear.durability, 0);
    }

    #[test]
    fn lost_template_recovery_keeps_the_original_owner_entry_and_full_stack() {
        let mut stack = item(98, BACKPACK_SLOT_0, 121);
        stack.stack_count = 17;
        let record = super::lost_item(&stack);
        assert_eq!(
            (
                record.owner_guid,
                record.item_guid,
                record.entry,
                record.stack_count
            ),
            (1, 98, 121, 17)
        );
    }

    #[test]
    fn rejected_equipment_returns_to_its_owner_bound_and_enchanted_without_cod() {
        let mut gear = item(42, equip_slot::HEAD, 109);
        gear.soulbound = true;
        gear.enchant_id = 38;
        let letter = super::recovery_letter(gear.owner_guid, (&gear).into());
        assert_eq!(letter.recipient_guid, gear.owner_guid);
        assert_eq!(letter.item, crate::items::ItemSnapshot::from(&gear));
        assert_eq!(letter.cod, 0);
        assert_eq!(letter.check_flags, lyracore_shared::mail::CHECK_MASK_COPIED);
    }

    #[test]
    fn saved_slots_reject_changed_equipment_and_require_dual_wield_for_offhand_weapons() {
        use super::{fits_equipment_slot, invtype};
        let mut template = crate::ItemTemplate::blank(8, "");
        template.class = 4;
        template.inventory_type = invtype::ROBE;
        assert!(fits_equipment_slot(&template, equip_slot::CHEST, 1, false));
        template.inventory_type = invtype::HEAD;
        assert!(!fits_equipment_slot(&template, equip_slot::CHEST, 1, false));
        template.class = 2;
        template.inventory_type = invtype::WEAPON_OFFHAND;
        assert!(!fits_equipment_slot(
            &template,
            equip_slot::OFFHAND,
            1,
            false
        ));
        assert!(fits_equipment_slot(&template, equip_slot::OFFHAND, 1, true));
    }

    #[test]
    fn relics_fit_only_the_ranged_slot_of_their_class() {
        use super::{fits_equipment_slot, invtype, resolve_equip_slot};

        assert_eq!(
            resolve_equip_slot(invtype::RELIC, false, |slot| slot == equip_slot::RANGED),
            Some(equip_slot::RANGED)
        );
        for (subclass, wearer) in [(7, 2), (8, 11), (9, 7), (0, 9)] {
            let mut relic = crate::ItemTemplate::blank(8, "");
            relic.class = 4;
            relic.subclass = subclass;
            relic.inventory_type = invtype::RELIC;
            for class in [1, 2, 3, 4, 5, 7, 8, 9, 11] {
                assert_eq!(
                    fits_equipment_slot(&relic, equip_slot::RANGED, class, false),
                    class == wearer
                );
            }
            assert!(!fits_equipment_slot(
                &relic,
                equip_slot::OFFHAND,
                wearer,
                false
            ));
        }
    }

    fn backpack_filler(except: &[u8]) -> Vec<ItemInstance> {
        (BACKPACK_SLOT_0..BACKPACK_SLOT_END)
            .filter(|slot| !except.contains(slot))
            .map(|slot| item(100 + u64::from(slot), slot, FILLER))
            .collect()
    }

    fn off_hand_after(
        owned_after_move: Vec<ItemInstance>,
        moved: [Option<u64>; 2],
    ) -> Result<Option<(u64, u8)>, ItemRefusal> {
        off_hand_after_move(
            owned_after_move,
            &moved,
            |entry| entry == TWO_HANDER,
            |_, _| 0,
        )
        .map(|off_hand| off_hand.map(|item| (item.guid, item.slot)))
    }

    #[test]
    fn a_two_hander_from_a_full_backpack_frees_the_slot_the_off_hand_item_takes() {
        let mut owned = backpack_filler(&[BACKPACK_SLOT_0]);
        owned.push(item(1, equip_slot::MAINHAND, TWO_HANDER));
        owned.push(item(2, equip_slot::OFFHAND, SHIELD));

        assert_eq!(
            off_hand_after(owned, [Some(1), None]),
            Ok(Some((2, BACKPACK_SLOT_0)))
        );
    }

    #[test]
    fn a_two_hander_swapped_with_a_main_hand_weapon_needs_another_free_slot() {
        let mut owned = backpack_filler(&[BACKPACK_SLOT_0]);
        owned.push(item(1, equip_slot::MAINHAND, TWO_HANDER));
        owned.push(item(3, BACKPACK_SLOT_0, ONE_HANDER));
        owned.push(item(2, equip_slot::OFFHAND, SHIELD));

        assert_eq!(
            off_hand_after(owned, [Some(1), Some(3)]),
            Err(ItemRefusal::InventoryFull)
        );
    }

    #[test]
    fn a_two_hander_sends_the_off_hand_item_to_the_first_free_backpack_slot() {
        let mut owned = backpack_filler(&[BACKPACK_SLOT_0, 30]);
        owned.push(item(1, equip_slot::MAINHAND, TWO_HANDER));
        owned.push(item(3, BACKPACK_SLOT_0, ONE_HANDER));
        owned.push(item(2, equip_slot::OFFHAND, SHIELD));

        assert_eq!(off_hand_after(owned, [Some(1), Some(3)]), Ok(Some((2, 30))));
    }

    #[test]
    fn an_off_hand_item_cannot_join_an_equipped_two_hander() {
        let owned = vec![
            item(1, equip_slot::MAINHAND, TWO_HANDER),
            item(2, equip_slot::OFFHAND, SHIELD),
        ];

        assert_eq!(
            off_hand_after(owned, [Some(2), None]),
            Err(ItemRefusal::TwoHandedWeaponEquipped)
        );
    }

    #[test]
    fn a_one_hander_keeps_the_off_hand_item_in_place() {
        let owned = vec![
            item(3, equip_slot::MAINHAND, ONE_HANDER),
            item(2, equip_slot::OFFHAND, SHIELD),
        ];

        assert_eq!(off_hand_after(owned, [Some(3), None]), Ok(None));
    }

    #[test]
    fn a_new_stack_takes_the_keyring_then_its_own_bags_then_the_backpack_then_plain_bags() {
        let template = |entry: u32, class: u8, subclass: u8, bag_family: u32| {
            let mut template = crate::ItemTemplate::blank(entry, "family item");
            (template.class, template.subclass) = (class, subclass);
            template.bag_family = bag_family;
            if entry <= 2 {
                template.container_slots = 2;
            }
            template
        };
        // A plain bag in the first bag slot and a quiver in the second.
        let owned = [item(1, 19, 1), item(2, 20, 2)];
        let free = |wanted: crate::ItemTemplate| {
            free_slots_for(&owned, &wanted, 1, |entry| {
                Some(match entry {
                    1 => template(1, 1, 0, 0),
                    _ => template(2, 11, 2, 1),
                })
            })
        };
        let backpack: Vec<u8> = (BACKPACK_SLOT_0..BACKPACK_SLOT_END).collect();
        let plain = [120u8, 121];
        let general = [backpack.as_slice(), &plain].concat();

        assert_eq!(free(template(3, 0, 0, 0)), general);
        assert_eq!(
            free(template(4, 6, 2, 1)),
            [&[138u8, 139][..], &general].concat()
        );
        assert_eq!(
            free(template(5, 13, 0, 9)),
            [&[81u8, 82, 83, 84][..], &general].concat()
        );
    }
}
