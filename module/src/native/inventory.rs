use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
        SpellCastTargets_SpellCastTargetFlags_Gameobject as GoTarget,
        SpellCastTargets_SpellCastTargetFlags_Item as ItemTarget, CMSG_WRAP_ITEM,
        SMSG_OPEN_CONTAINER,
    },
    world::Packet,
};
use lyracore_shared::item::{ItemRefusal, ItemSlot};
use spacetimedb::{ConnectionId, ReducerContext, Table};

use super::{bounded as packet, game_native_player, Rollback, Unhandled};
use crate::items::{item_in_slot, ItemPush, ItemUseOutcome, ItemUseTarget};
use crate::{game_item_instance, game_item_template, game_spell, ItemInstance};

fn update((opcode, body): (u16, Vec<u8>)) -> Packet {
    Packet { opcode, body }
}

pub(crate) fn item_equip_cooldown(ctx: &ReducerContext, owner: u64, item: u64, spell: u32) {
    // SMSG_ITEM_COOLDOWN: Item GUID (u64), spell id (u32).
    let mut body = item.to_le_bytes().to_vec();
    body.extend(spell.to_le_bytes());
    super::send_raw_to_character(ctx, owner, codec::SMSG_ITEM_COOLDOWN_OPCODE, body);
}

/// Player::AddGCD signals a weapon switch with a zero-duration cooldown.
pub(crate) fn weapon_switch_cooldown(ctx: &ReducerContext, owner: u64, spell: u32) {
    super::send_to_character(
        ctx,
        owner,
        ServerOpcodeMessage::SMSG_SPELL_COOLDOWN(Box::new(codec::build_spell_cooldown(
            owner, spell, 0,
        ))),
        super::EncodeFailure::Panic,
    );
}

/// SMSG_INVENTORY_CHANGE_FAILURE without item guids, as vmangos `SendEquipError(msg, nullptr, nullptr)`.
pub(crate) fn item_refused(ctx: &ReducerContext, owner: u64, refusal: ItemRefusal) {
    let failure = item_refusal_packet(refusal);
    super::send_raw_to_character(ctx, owner, failure.opcode, failure.body);
}

pub(super) fn item_refusal_packet(refusal: ItemRefusal) -> Packet {
    packet(ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(
        Box::new(codec::build_inventory_refusal(refusal, 0, 0)),
    ))
}

fn slot(
    ctx: &ReducerContext,
    item: &ItemInstance,
    view: &codec::ItemInstanceView,
    previous: Option<&codec::ItemInstanceView>,
    packets: &mut Vec<Packet>,
) {
    let guid = item.owner_guid;
    let slot = item.slot;
    if item.bank_position == 0 {
        if let Some(field) = codec::inventory_field(slot) {
            let write = |fields: &mut codec::update_mask::UpdateMaskValues| {
                fields.set_u64(field, view.guid);
            };
            if !super::owner::queue_fields(guid, write)
                && crate::pass::with_open(|pass| pass.object_owner_fields.get_mut(&guid).map(write))
                    .flatten()
                    .is_none()
            {
                packets.extend(codec::build_inv_slot_values(guid, slot, view.guid).map(update));
            }
        }
        let visible = match previous {
            Some(old) => codec::build_visible_item_change_values(guid, slot, old, view),
            None => codec::build_visible_item_values(guid, slot, view),
        };
        if let Some(values) = visible {
            let packet = update(values);
            super::visibility::broadcast(ctx, guid, packet.opcode, packet.body.clone(), true);
            packets.push(packet);
        }
    }
    if let Some((bag_slot, position)) = item.address().container() {
        if let Some(bag) = item_in_slot(ctx, guid, bag_slot) {
            let (opcode, body) = codec::build_container_slot_values(bag.guid, position, view.guid);
            packets.push(Packet { opcode, body });
        }
    }
}

/// Even an item that kept its flat slot now belongs to a different container.
pub(crate) fn bag_replaced(
    ctx: &ReducerContext,
    item: &ItemInstance,
    old: u64,
    previous: u8,
    new: u64,
    position: u8,
) {
    let mut mask = codec::update_mask::UpdateMaskValues::new();
    mask.set_u64(codec::update_mask::idx::ITEM_CONTAINED, new);
    super::send_packets_to_character(
        ctx,
        item.owner_guid,
        [
            update(codec::build_container_slot_values(old, previous, 0)),
            update(codec::build_container_slot_values(new, position, item.guid)),
            update(codec::build_values_update_raw(item.guid, &mask)),
        ],
    );
}

fn clear_slot(ctx: &ReducerContext, item: &ItemInstance, packets: &mut Vec<Packet>) {
    // A swap can already have filled the vacated slot with another item.
    if item_in_slot(ctx, item.owner_guid, item.address()).is_none() {
        let previous = codec::visible_item_field(item.slot).map(|_| super::view::item(ctx, item));
        slot(
            ctx,
            item,
            &codec::ItemInstanceView::default(),
            previous.as_ref(),
            packets,
        );
    }
}

// StoreNewItem and DestroyItemCount send CREATE synchronously. Changes to
// individual fields follow the cast packets in Map::SendObjectUpdates.
// Triggered spells share the outer cast's update queue.
thread_local! {
    static SPELL_VALUES: std::cell::RefCell<Option<Vec<(u64, Packet)>>> = const { std::cell::RefCell::new(None) };
}

pub(crate) struct SpellValues<'a>(&'a ReducerContext);

pub(crate) fn spell_values(
    ctx: &ReducerContext,
    caster: u64,
    target: Option<u64>,
) -> Option<SpellValues<'_>> {
    // The cast can consume its source before the object grants credit.
    // Reserve the owner's mask before either inventory write.
    if target.is_some_and(crate::gameobject::is_gameobject_guid) {
        crate::pass::with_open(|pass| {
            pass.object_owner_fields.entry(caster).or_default();
        });
    }
    SPELL_VALUES.with_borrow_mut(|pending| {
        if pending.is_some() {
            return None;
        }
        *pending = Some(Vec::new());
        Some(SpellValues(ctx))
    })
}

impl Drop for SpellValues<'_> {
    fn drop(&mut self) {
        let held = SPELL_VALUES.take().unwrap_or_default();
        // A write that fails here would be a second panic, which ends the Host.
        if std::thread::panicking() {
            return;
        }
        for (owner, packet) in held {
            super::owner::send_items(self.0, owner, vec![packet]);
        }
    }
}

fn item_values(owner: u64, packet: Packet, immediate: &mut Vec<Packet>) {
    SPELL_VALUES.with_borrow_mut(|pending| match pending {
        Some(batch) => batch.push((owner, packet)),
        None => immediate.push(packet),
    });
}

pub(crate) fn item_signed(ctx: &ReducerContext, item: &ItemInstance) {
    if !super::has_world_session(ctx, item.owner_guid) {
        return;
    }
    let mut fields = codec::update_mask::UpdateMaskValues::new();
    fields.set_u64(codec::update_mask::idx::ITEM_CREATOR, item.owner_guid);
    let mut packets = Vec::new();
    item_values(
        item.owner_guid,
        update(codec::build_values_update_raw(item.guid, &fields)),
        &mut packets,
    );
    super::owner::send_items(ctx, item.owner_guid, packets);
}

pub(crate) fn duration_changed(ctx: &ReducerContext, item: &ItemInstance, seconds: u32) {
    let mut fields = codec::update_mask::UpdateMaskValues::new();
    fields.set_u32(codec::update_mask::idx::ITEM_DURATION, seconds);
    let (opcode, body) = codec::build_values_update_raw(item.guid, &fields);
    super::send_raw_to_character(ctx, item.owner_guid, opcode, body);
}

pub(crate) fn exchange_receipts(
    ctx: &ReducerContext,
    owner: u64,
    rewards: &[(ItemInstance, u32)],
    push: ItemPush,
) {
    let packets = rewards
        .iter()
        .map(|(item, count)| receipt(item, *count, item.stack_count != *count, push));
    super::send_packets_to_character(ctx, owner, packets);
}

pub(crate) fn exchange_progress(ctx: &ReducerContext, owner: u64, rewards: &[(ItemInstance, u32)]) {
    let packets = rewards
        .iter()
        .flat_map(|(item, count)| quest_gains(ctx, item, *count));
    super::send_packets_to_character(ctx, owner, packets);
}

fn receipt(row: &ItemInstance, count: u32, stack_add: bool, push: ItemPush) -> Packet {
    let (bag, position) = row.address().container().unwrap_or((255, row.slot));
    let mut receipt = codec::build_item_push_result(
        row.owner_guid,
        bag,
        u32::from(position),
        row.entry,
        count,
        stack_add,
        row.random_property_id,
    );
    receipt.source = push.source;
    receipt.creation_type = push.creation_type;
    receipt.alert_chat = push.alert_chat;
    packet(ServerOpcodeMessage::SMSG_ITEM_PUSH_RESULT(Box::new(
        receipt,
    )))
}

fn quest_gains(ctx: &ReducerContext, item: &ItemInstance, count: u32) -> Vec<Packet> {
    if count == 0 || !crate::items::is_carried_slot(item.slot) {
        return Vec::new();
    }
    quest_item_packets(ctx, item.owner_guid, item.entry, count)
}

fn quest_item_packets(ctx: &ReducerContext, guid: u64, entry: u32, count: u32) -> Vec<Packet> {
    super::quest::item_gains(ctx, guid, entry, count)
        .into_iter()
        .map(|items_required| {
            packet(ServerOpcodeMessage::SMSG_QUESTUPDATE_ADD_ITEM(
                lyracore_protocol::messages::vanilla::SMSG_QUESTUPDATE_ADD_ITEM {
                    required_item_id: entry,
                    items_required,
                },
            ))
        })
        .collect()
}

fn gain(
    ctx: &ReducerContext,
    row: &ItemInstance,
    count: u32,
    stack_add: bool,
    push: ItemPush,
    packets: &mut Vec<Packet>,
) {
    if count == 0 {
        return;
    }
    packets.push(receipt(row, count, stack_add, push));
    // This write has landed. The client adds each delta to its old bag count.
    packets.splice(..0, quest_gains(ctx, row, count));
}

pub(crate) fn item_purchase_started(ctx: &ReducerContext, item: &ItemInstance, count: u32) {
    if !super::has_world_session(ctx, item.owner_guid) {
        return;
    }
    // Purchases announce the whole order before any stack has been written.
    let updates = quest_gains(ctx, item, count);
    if !updates.is_empty() {
        super::send_packets_to_character(ctx, item.owner_guid, updates);
    }
}

pub(crate) fn item_purchased(ctx: &ReducerContext, item: &ItemInstance, count: u32) {
    if super::has_world_session(ctx, item.owner_guid) {
        super::send_packets_to_character(
            ctx,
            item.owner_guid,
            [receipt(
                item,
                count,
                item.stack_count != count,
                ItemPush::FROM_NPC,
            )],
        );
    }
}

fn create_item(view: &codec::ItemInstanceView, packets: &mut Vec<Packet>) {
    packets.push(codec::build_item_create_object(view).packet());
    packets.extend(codec::build_item_followup_values(view).map(update));
}

fn create_detached_item(mut view: codec::ItemInstanceView, packets: &mut Vec<Packet>) {
    view.contained_guid = Some(0);
    create_item(&view, packets);
}

/// Player::MoveItemFromInventory clears the container before the old owner loses the item.
pub(crate) fn item_detached(ctx: &ReducerContext, item: &ItemInstance) {
    if !super::has_world_session(ctx, item.owner_guid) {
        return;
    }
    let mut packets = Vec::new();
    create_detached_item(super::view::item(ctx, item), &mut packets);
    super::send_packets_to_character(ctx, item.owner_guid, packets);
}

fn armor_and_resistances(ctx: &ReducerContext, guid: u64, packets: &mut Vec<Packet>) {
    let auras: Vec<_> = crate::spell::auras_on(ctx, guid).collect();
    packets.extend(super::aura::armor(ctx, guid, &auras));
}

pub(crate) fn item_sold(
    ctx: &ReducerContext,
    original: &ItemInstance,
    remaining: Option<&ItemInstance>,
    sold: &crate::items::BuybackItem,
    evicted: Option<&crate::items::BuybackItem>,
) {
    if !super::has_world_session(ctx, original.owner_guid) {
        return;
    }
    let mut packets = Vec::new();
    if let Some(remaining) = remaining {
        create_item(&super::view::item(ctx, remaining), &mut packets);
    } else {
        clear_slot(ctx, original, &mut packets);
    }
    create_item(&super::economy::buyback_item(ctx, sold), &mut packets);
    if let Some(evicted) = evicted {
        packets.push(packet(ServerOpcodeMessage::SMSG_DESTROY_OBJECT(
            codec::build_destroy_object(evicted.item_guid),
        )));
    }
    if remaining.is_none() && original.slot <= 18 {
        armor_and_resistances(ctx, original.owner_guid, &mut packets);
    }
    super::send_packets_to_character(ctx, original.owner_guid, packets);
    super::economy::buyback_values(
        ctx,
        sold.character_guid,
        sold.slot,
        sold.item_guid,
        sold.price,
        sold.timestamp,
    );
}

pub(crate) fn item_restored(ctx: &ReducerContext, item: &ItemInstance, new_slot: bool, count: u32) {
    if !super::has_world_session(ctx, item.owner_guid) {
        return;
    }
    let mut packets = quest_gains(ctx, item, count);
    let view = super::view::item(ctx, item);
    create_item(&view, &mut packets);
    if new_slot {
        slot(ctx, item, &view, None, &mut packets);
        if let Some(message) = super::world::item_time_update(ctx, item.guid) {
            packets.push(packet(message));
        }
    }
    if item.slot <= 18 {
        armor_and_resistances(ctx, item.owner_guid, &mut packets);
    }
    super::send_packets_to_character(ctx, item.owner_guid, packets);
}

pub(crate) fn destroy_replaced_stack(ctx: &ReducerContext, old: &ItemInstance) {
    super::send_to_character(
        ctx,
        old.owner_guid,
        ServerOpcodeMessage::SMSG_DESTROY_OBJECT(codec::build_destroy_object(old.guid)),
        super::EncodeFailure::Panic,
    );
}

/// A player enters nearby viewers' AOI before login validates saved equipment and
/// opens the owner's session. Relay only the public slot, never private item packets.
fn relay_loading_equipment(
    ctx: &ReducerContext,
    owner: u64,
    old: Option<&ItemInstance>,
    new: Option<&ItemInstance>,
) {
    use crate::aoi::{viewers, WORLD_ENTITY};
    let visible = |item: &ItemInstance| {
        item.bank_position == 0 && codec::visible_item_field(item.slot).is_some()
    };
    let before = old.filter(|item| visible(item)).map(|item| item.slot);
    let after = new.filter(|item| visible(item)).map(|item| item.slot);
    if (before.is_none() && after.is_none())
        || !viewers(ctx, WORLD_ENTITY, owner)
            .iter()
            .any(|viewer| *viewer != owner)
    {
        return;
    }
    for slot in before
        .into_iter()
        .filter(|slot| Some(*slot) != after)
        .chain(after)
    {
        let view = item_in_slot(ctx, owner, slot)
            .map(|row| super::view::item(ctx, &row))
            .unwrap_or_default();
        if let Some((opcode, body)) = codec::build_visible_item_values(owner, slot, &view) {
            super::visibility::broadcast(ctx, owner, opcode, body, true);
        }
    }
}

pub(crate) struct EquipmentBefore {
    destination: codec::ItemInstanceView,
    fields: codec::update_mask::UpdateMaskValues,
}

fn equipment_fields(
    ctx: &ReducerContext,
    owner: u64,
) -> Option<codec::update_mask::UpdateMaskValues> {
    use crate::game_world_entity;
    let entity = ctx.db.game_world_entity().guid().find(owner)?;
    let auras: Vec<_> = crate::spell::auras_on(ctx, owner).collect();
    Some(codec::resistance_fields(
        &crate::modifiers::resistance_values(ctx, &entity, &auras),
    ))
}

pub(crate) fn before_move(
    ctx: &ReducerContext,
    old: &ItemInstance,
    new: &ItemInstance,
) -> Option<EquipmentBefore> {
    if old.owner_guid != new.owner_guid
        || old.address() == new.address()
        || (old.slot > 18 && new.slot > 18)
        || !super::has_world_session(ctx, new.owner_guid)
    {
        return None;
    }
    let destination = item_in_slot(ctx, new.owner_guid, new.address())
        .map(|item| super::view::item(ctx, &item))
        .unwrap_or_default();
    Some(EquipmentBefore {
        destination,
        fields: equipment_fields(ctx, new.owner_guid)?,
    })
}

// ItemHandler.cpp:157–223. A swap removes destination then source silently,
// places the source first and finally handles the off-hand as a normal move.
// Map::SendObjectUpdates publishes the resulting slots and sheet together.
fn finish_equip(
    ctx: &ReducerContext,
    owner: u64,
    source: u64,
    mut batch: super::owner::OwnerPackets,
) {
    use codec::update_mask::{idx, UpdateMaskValues};
    let Some((_, _, first)) = batch.moves.first() else {
        if let Some(packet) = batch.values(ctx) {
            super::send_packets_to_character(ctx, owner, [packet]);
        }
        return;
    };
    if let Some(now) = equipment_fields(ctx, owner) {
        for (field, value) in now.changed_from(&first.fields).iter() {
            batch.fields.set_u32(field, value);
        }
    }
    batch.finish_sheet(ctx);
    let mut public = UpdateMaskValues::new();
    let mut bags = std::collections::BTreeMap::<u64, UpdateMaskValues>::new();
    let mut slots = Vec::new();
    for (old, new, _) in &batch.moves {
        for address in [old.address(), new.address()] {
            if !slots.contains(&address) {
                slots.push(address);
            }
        }
    }
    for address in slots {
        let before = batch
            .moves
            .iter()
            .find(|(old, _, _)| old.address() == address)
            .map(|(old, _, _)| super::view::item(ctx, old))
            .unwrap_or_default();
        let after = item_in_slot(ctx, owner, address)
            .map(|row| super::view::item(ctx, &row))
            .unwrap_or_default();
        if let Some((slot, position)) = address.container() {
            if let Some(bag) = item_in_slot(ctx, owner, slot) {
                bags.entry(bag.guid).or_default().set_u64(
                    idx::CONTAINER_FIELD_SLOT_1 + u16::from(position) * 2,
                    after.guid,
                );
            }
        } else if let Some(field) = codec::inventory_field(address.slot) {
            batch.fields.set_u64(field, after.guid);
            if let Some(changes) = codec::visible_item_changes(address.slot, &before, &after) {
                for (index, value) in changes.iter() {
                    public.set_u32(index, value);
                    batch.fields.set_u32(index, value);
                }
            }
        }
    }
    let mut packets = Vec::new();
    let mut updates = codec::UpdateObject::default().values(owner, &batch.fields);
    let mut placements: Vec<_> = batch.moves.iter().collect();
    let swap = placements.len() >= 2
        && placements[1].1.guid == source
        && placements[0].0.address() == placements[1].1.address();
    if swap {
        placements.swap(0, 1);
    }
    for (index, (_, row, _)) in placements.into_iter().enumerate() {
        let view = super::view::item(ctx, row);
        if !swap || index >= 2 {
            create_detached_item(view.clone(), &mut packets);
        }
        create_item(&view, &mut packets);
    }
    // Dirty objects are traversed in reverse order of first removal.
    for (old, row, _) in batch.moves.iter().rev() {
        let view = super::view::item(ctx, row);
        let mut fields = UpdateMaskValues::new();
        fields.set_u64(idx::ITEM_CONTAINED, view.contained_guid.unwrap_or(owner));
        if old.soulbound != row.soulbound {
            fields.set_u32(idx::ITEM_FLAGS, codec::item_dynamic_flags(&view));
        }
        updates.push_values(row.guid, &fields);
    }
    for (guid, fields) in bags {
        updates.push_values(guid, &fields);
    }
    packets.push(updates.packet());
    super::send_packets_to_character(ctx, owner, packets);
    if !public.is_empty() {
        let (opcode, body) = codec::build_values_update_raw(owner, &public);
        super::visibility::broadcast(ctx, owner, opcode, body, true);
    }
}

pub(crate) fn item_changed(
    ctx: &ReducerContext,
    previous: Option<&ItemInstance>,
    current: Option<&ItemInstance>,
    push: Option<ItemPush>,
    mut before: Option<EquipmentBefore>,
    merged: &[u64],
) {
    if ctx.db.game_native_player().count() == 0 {
        return;
    }
    if previous.zip(current).is_some_and(|(old, row)| {
        old.owner_guid == row.owner_guid
            && old.address() == row.address()
            && old.stack_count == row.stack_count
            && old.durability == row.durability
            && old.enchant_id == row.enchant_id
            && old.random_property_id == row.random_property_id
            && old.item_text_id == row.item_text_id
            && old.entry == row.entry
            && old.soulbound == row.soulbound
    }) {
        return;
    }
    if previous
        .zip(current)
        .is_some_and(|(old, row)| old.owner_guid != row.owner_guid)
    {
        item_changed(ctx, previous, None, push, None, &[]);
        item_changed(ctx, None, current, push, None, merged);
        return;
    }
    let Some(row) = current.or(previous) else {
        return;
    };
    if !super::has_world_session(ctx, row.owner_guid) {
        relay_loading_equipment(ctx, row.owner_guid, previous, current);
        return;
    }
    if let (Some(old), Some(new)) = (previous, current) {
        if before.is_some() && super::owner::queue_move(old, new, &mut before) {
            return;
        }
    }
    let destroy_merged = |packets: &mut Vec<Packet>| {
        for &guid in merged {
            packets.push(packet(ServerOpcodeMessage::SMSG_DESTROY_OBJECT(
                codec::build_destroy_object(guid),
            )));
        }
    };
    let mut packets = Vec::new();
    match (previous, current) {
        (None, Some(row)) => {
            let view = super::view::item(ctx, row);
            create_item(&view, &mut packets);
            slot(ctx, row, &view, None, &mut packets);
            if let Some(message) = super::world::item_time_update(ctx, row.guid) {
                packets.push(packet(message));
            }
            destroy_merged(&mut packets);
            if let Some(push) = push {
                gain(ctx, row, row.stack_count, false, push, &mut packets);
            }
        }
        (Some(old), None) => {
            // Player::DestroyItem destroys immediately. The slot is a later field update.
            packets.push(packet(ServerOpcodeMessage::SMSG_DESTROY_OBJECT(
                codec::build_destroy_object(old.guid),
            )));
            clear_slot(ctx, old, &mut packets);
        }
        (Some(old), Some(row)) => {
            let view = super::view::item(ctx, row);
            if old.soulbound != row.soulbound {
                packets.push(update(codec::build_item_flags_values(&view)));
            }
            if old.entry != row.entry || old.random_property_id != row.random_property_id {
                packets.push(packet(ServerOpcodeMessage::SMSG_DESTROY_OBJECT(
                    codec::build_destroy_object(row.guid),
                )));
                create_item(&view, &mut packets);
                if old.address() == row.address() {
                    slot(ctx, row, &view, None, &mut packets);
                }
            } else if old.address() != row.address() {
                // vmangos sends the create block again when `Player::RemoveItem` takes an Item
                // out of its slot, and again when the next slot gets it.
                create_detached_item(view.clone(), &mut packets);
                create_item(&view, &mut packets);
            } else if old.stack_count != row.stack_count {
                // `Player::SplitItem`, `_StoreItem` and `DestroyItemCount` do so for a new count.
                create_item(&view, &mut packets);
            }
            if old.address() != row.address() {
                clear_slot(ctx, old, &mut packets);
                slot(
                    ctx,
                    row,
                    &view,
                    before.as_ref().map(|saved| &saved.destination),
                    &mut packets,
                );
                let mut mask = codec::update_mask::UpdateMaskValues::new();
                mask.set_u64(
                    codec::update_mask::idx::ITEM_CONTAINED,
                    view.contained_guid.unwrap_or(view.owner_guid),
                );
                let (opcode, body) = codec::build_values_update_raw(row.guid, &mask);
                packets.push(Packet { opcode, body });
            }
            if old.enchant_id != row.enchant_id {
                if row.entry == lyracore_shared::guild::GUILD_CHARTER_ENTRY {
                    let (opcode, body) =
                        codec::build_charter_petition_values(row.guid, row.enchant_id);
                    packets.push(Packet { opcode, body });
                } else {
                    packets.push(update(codec::build_item_enchantment_values(
                        row.guid,
                        view.enchantment,
                    )));
                    if old.address() == row.address() {
                        slot(ctx, row, &view, None, &mut packets);
                    }
                }
            }
            if old.stack_count != row.stack_count || old.durability != row.durability {
                item_values(
                    row.owner_guid,
                    update(codec::build_item_values(
                        row.guid,
                        (old.stack_count != row.stack_count).then_some(row.stack_count),
                        (old.durability != row.durability).then_some(row.durability),
                    )),
                    &mut packets,
                );
            }
            destroy_merged(&mut packets);
            if let Some(push) = push.filter(|_| old.address() == row.address()) {
                gain(
                    ctx,
                    row,
                    row.stack_count.saturating_sub(old.stack_count),
                    true,
                    push,
                    &mut packets,
                );
            }
        }
        (None, None) => unreachable!(),
    }
    let affects_resistances = match (previous, current) {
        (Some(old), Some(row)) => {
            (old.slot <= 18 || row.slot <= 18)
                && (old.address() != row.address()
                    || (old.durability == 0) != (row.durability == 0)
                    || old.enchant_id != row.enchant_id
                    || old.random_property_id != row.random_property_id)
        }
        _ => row.slot <= 18,
    };
    if let Some(saved) = before {
        if let Some(now) = equipment_fields(ctx, row.owner_guid) {
            let changed = now.changed_from(&saved.fields);
            if !changed.is_empty() {
                packets.push(update(codec::build_values_update_raw(
                    row.owner_guid,
                    &changed,
                )));
            }
        }
    } else if affects_resistances {
        armor_and_resistances(ctx, row.owner_guid, &mut packets);
    }
    super::owner::send_items(ctx, row.owner_guid, packets);
}

/// The item-use refusals vmangos answers with SMSG_CAST_RESULT: the spell and its failure code.
fn cast_result_refusal(ctx: &ReducerContext, refusal: ItemRefusal) -> Option<(u32, u8)> {
    match refusal {
        ItemRefusal::SpellCooldown(spell) => {
            let on_event = ctx
                .db
                .game_spell()
                .spell_id()
                .find(spell)
                .is_some_and(|header| header.attributes & super::cast::COOLDOWN_ON_EVENT != 0);
            let failure = if on_event {
                codec::cast_failure::DONT_REPORT
            } else {
                codec::cast_failure::NOT_READY
            };
            Some((spell, failure))
        }
        ItemRefusal::NoChargesRemain(spell) => {
            Some((spell, codec::cast_failure::NO_CHARGES_REMAIN))
        }
        ItemRefusal::CastRefused { spell, reason } => {
            crate::spell::CastRefusalReason::from_failure_code(reason)
                .map(|reason| (spell, super::cast::cast_result(reason)))
        }
        _ => None,
    }
}

/// Sends one Item's flags after they change without its row changing.
pub(crate) fn item_flags_changed(ctx: &ReducerContext, item: &ItemInstance) {
    if !super::has_world_session(ctx, item.owner_guid) {
        return;
    }
    let (opcode, body) = codec::build_item_flags_values(&super::view::item(ctx, item));
    super::send_raw_to_character(ctx, item.owner_guid, opcode, body);
}

fn wrap(ctx: &ReducerContext, guid: u64, request: &CMSG_WRAP_ITEM) -> Result<(), Rollback> {
    let find = |bag, position| {
        codec::inventory_address(bag, position).and_then(|slot| item_in_slot(ctx, guid, slot))
    };
    let paper = find(request.gift_bag_index, request.gift_slot);
    let item = find(request.item_bag_index, request.item_slot);
    let item_guid = item.as_ref().map_or(0, |item| item.guid);
    super::actor(ctx, guid)
        .map_err(|_| (ItemRefusal::NotRightNow, item_guid))
        .and_then(|_| crate::items::wrap_item(ctx, guid, paper, item))
        .map_err(|(refusal, item_guid)| {
            Rollback::reply(
                ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(Box::new(
                    codec::build_inventory_refusal(refusal, item_guid, 0),
                )),
                refusal.as_tag(),
            )
        })
}

pub(crate) fn spell_charges_changed(
    ctx: &ReducerContext,
    item: &ItemInstance,
    changed: [Option<i32>; 5],
) {
    if !super::has_world_session(ctx, item.owner_guid) {
        return;
    }
    if let Some((opcode, body)) = codec::build_spell_charge_values(item.guid, changed) {
        super::send_raw_to_character(ctx, item.owner_guid, opcode, body);
    }
}

// Player::SendEnchantmentLog and WorldPackets::Item::EnchantmentLog::AppendBodyTo.
fn enchantment_messages(
    caster: u64,
    owner: u64,
    entry: u32,
    old: u32,
    new: u32,
) -> impl Iterator<Item = (bool, Vec<u8>)> {
    [(0, old, false), (caster, new, false), (caster, new, true)]
        .into_iter()
        .filter(|&(_, enchant, _)| enchant != 0)
        .map(move |(caster, enchant, peers)| {
            let mut body = Vec::with_capacity(25);
            body.extend(caster.to_le_bytes());
            body.extend(owner.to_le_bytes());
            body.extend(entry.to_le_bytes());
            body.extend(enchant.to_le_bytes());
            body.push(u8::from(peers));
            (peers, body)
        })
}

pub(crate) fn enchantment_log(
    ctx: &ReducerContext,
    caster: u64,
    item: &ItemInstance,
    old: u32,
    new: u32,
) {
    const SMSG_ENCHANTMENTLOG: u16 = 471;
    for (peers, body) in enchantment_messages(caster, item.owner_guid, item.entry, old, new) {
        if peers {
            super::visibility::broadcast(ctx, item.owner_guid, SMSG_ENCHANTMENTLOG, body, true);
        } else {
            super::send_raw_to_character(ctx, item.owner_guid, SMSG_ENCHANTMENTLOG, body);
        }
    }
}

pub(crate) fn temporary_enchantment_changed(ctx: &ReducerContext, item: &ItemInstance) {
    if !super::has_world_session(ctx, item.owner_guid) {
        return;
    }
    let (temporary, remaining_seconds) = super::view::temporary_enchantment(ctx, item.guid);
    let (opcode, body) = codec::build_temporary_enchantment_values(item.guid, temporary);
    let mut packets = vec![Packet { opcode, body }];
    if temporary.enchantment != 0 {
        packets.push(packet(ServerOpcodeMessage::SMSG_ITEM_ENCHANT_TIME_UPDATE(
            Box::new(codec::build_item_enchant_time_update(
                item.guid,
                item.owner_guid,
                remaining_seconds,
            )),
        )));
    }
    super::send_packets_to_character(ctx, item.owner_guid, packets);
}

fn read_item(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    slot: Option<ItemSlot>,
) -> Result<(), Rollback> {
    let missing = || {
        Rollback::replies(
            vec![item_refusal_packet(ItemRefusal::ItemNotFound)],
            ItemRefusal::ItemNotFound.as_tag(),
        )
    };
    let item = slot
        .and_then(|slot| item_in_slot(ctx, guid, slot))
        .ok_or_else(missing)?;
    let template = ctx
        .db
        .game_item_template()
        .entry()
        .find(item.entry)
        .filter(|template| template.page_text != 0)
        .ok_or_else(missing)?;
    super::settled_actor(ctx, guid)
        .map_err(|_| ItemRefusal::NotRightNow)
        .and_then(|reader| crate::items::check_can_use(ctx, &reader, &template))
        .map_err(|reason| {
            Rollback::replies(
                vec![
                    update(codec::build_read_item_failed_raw(item.guid)),
                    packet(ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(
                        Box::new(codec::build_inventory_refusal(reason, item.guid, 0)),
                    )),
                ],
                reason.as_tag(),
            )
        })?;
    let (opcode, body) = codec::build_read_item_ok_raw(item.guid);
    super::send_raw(ctx, connection, opcode, body, false);
    Ok(())
}

// Both swap handlers validate positions before looking up either item. An empty
// source is a no-op only after the destination and bank access have passed.
fn swap_positions(
    from: (u8, u8),
    to: (u8, u8),
    valid: impl Fn(ItemSlot) -> bool,
) -> Result<Option<[ItemSlot; 2]>, ItemRefusal> {
    if from == to {
        return Ok(None);
    }
    let address = |(bag, slot)| codec::inventory_address(bag, slot).filter(|&pos| valid(pos));
    let src = address(from).ok_or(ItemRefusal::ItemNotFound)?;
    let dst = address(to).ok_or(ItemRefusal::WrongSlot)?;
    Ok(Some([src, dst]))
}

// Player::SwapItem identifies the item refused by the bag first, even when
// the displaced item couldn't go back into the source slot.
fn wrong_bag_reply(
    items: [u64; 2],
    destination: ItemSlot,
    reversed: bool,
) -> lyracore_protocol::messages::vanilla::SMSG_INVENTORY_CHANGE_FAILURE {
    use lyracore_protocol::messages::{vanilla::SMSG_INVENTORY_CHANGE_FAILURE, Guid};
    let [first, second] = items;
    let (first, second) = if reversed {
        (second, first)
    } else {
        (first, second)
    };
    SMSG_INVENTORY_CHANGE_FAILURE::ItemDoesntGoIntoBag2 {
        item1: Guid::new(first),
        item2: Guid::new(second),
        bag_type_subclass: destination.container().map_or(u8::MAX, |(bag, _)| bag),
    }
}

fn position_refusal(reason: ItemRefusal) -> Rollback {
    Rollback::replies(vec![item_refusal_packet(reason)], reason.as_tag())
}

fn swap(ctx: &ReducerContext, guid: u64, from: (u8, u8), to: (u8, u8)) -> Result<(), Rollback> {
    let Some([source, destination]) = swap_positions(from, to, |slot| {
        crate::items::validate_bag_dest_slot(ctx, guid, slot).is_ok()
    })
    .map_err(position_refusal)?
    else {
        return Ok(());
    };
    let Some(item) = item_in_slot(ctx, guid, source) else {
        if crate::items::is_bank_slot(source.slot) || crate::items::is_bank_slot(destination.slot) {
            crate::items::bank_access(ctx, guid).map_err(position_refusal)?;
        }
        return Ok(());
    };
    swap_item(ctx, guid, &item, destination)
}

fn swap_item(
    ctx: &ReducerContext,
    guid: u64,
    item: &ItemInstance,
    destination: ItemSlot,
) -> Result<(), Rollback> {
    let source = item.address();
    let other = item_in_slot(ctx, guid, destination).map_or(0, |item| item.guid);
    let mut reversed = false;
    super::actor(ctx, guid)
        .map_err(|_| ItemRefusal::NotRightNow)
        .and_then(|_| crate::items::apply_item_swap(ctx, guid, source, destination, &mut reversed))
        .map_err(|reason| {
            let failure = match reason {
                ItemRefusal::BankUnavailable => return position_refusal(reason),
                ItemRefusal::WrongBag => wrong_bag_reply(
                    [item.guid, other],
                    if reversed { source } else { destination },
                    reversed,
                ),
                ItemRefusal::BagInBag
                    if source
                        .container()
                        .is_some_and(|(bag, _)| ItemSlot::from(bag) == destination) =>
                {
                    codec::build_inventory_refusal(reason, other, item.guid)
                }
                // A refused return move names the displaced item first, as vmangos
                // Player::SwapItem does after its dest->src check.
                _ if reversed => codec::build_inventory_refusal(reason, other, item.guid),
                _ => codec::build_inventory_refusal(reason, item.guid, other),
            };
            Rollback::reply(
                ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(Box::new(failure)),
                reason.as_tag(),
            )
        })
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep inventory opcode dispatch together with the shared refusal mapping"
)]
pub(super) fn receive(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    let slots = match &message {
        ClientOpcodeMessage::CMSG_DESTROYITEM(c) => [codec::inventory_address(c.bag, c.slot), None],
        ClientOpcodeMessage::CMSG_SPLIT_ITEM(c)
            if c.amount == 0
                || (c.source_bag, c.source_slot) == (c.destination_bag, c.destination_slot) =>
        {
            return Ok(())
        }
        ClientOpcodeMessage::CMSG_SPLIT_ITEM(c) => [
            codec::inventory_address(c.source_bag, c.source_slot),
            codec::inventory_address(c.destination_bag, c.destination_slot),
        ],
        ClientOpcodeMessage::CMSG_AUTOEQUIP_ITEM_SLOT(c) => {
            let slot = c.destination_slot;
            if slot > crate::items::equip_slot::END && !crate::items::is_equipped_bag_slot(slot) {
                return Ok(());
            }
            let Some(item) = ctx
                .db
                .game_item_instance()
                .guid()
                .find(c.guid.guid())
                .filter(|item| {
                    item.owner_guid == guid && !item.address().bank_socket() && item.slot != slot
                })
            else {
                return Ok(());
            };
            return Ok(swap_item(ctx, guid, &item, slot.into())?);
        }
        ClientOpcodeMessage::CMSG_AUTOEQUIP_ITEM(c) => {
            [codec::inventory_address(c.source_bag, c.source_slot), None]
        }
        ClientOpcodeMessage::CMSG_AUTOSTORE_BAG_ITEM(c) => {
            [codec::inventory_address(c.source_bag, c.source_slot), None]
        }
        ClientOpcodeMessage::CMSG_SWAP_INV_ITEM(c) => {
            return Ok(swap(
                ctx,
                guid,
                (u8::MAX, c.source_slot.as_int()),
                (u8::MAX, c.destination_slot.as_int()),
            )?)
        }
        ClientOpcodeMessage::CMSG_SWAP_ITEM(c) => {
            return Ok(swap(
                ctx,
                guid,
                (c.source_bag, c.source_slot),
                (c.destination_bag, c.destionation_slot),
            )?)
        }
        ClientOpcodeMessage::CMSG_USE_ITEM(c) => {
            [codec::inventory_address(c.bag_index, c.bag_slot), None]
        }
        ClientOpcodeMessage::CMSG_READ_ITEM(c) => {
            return Ok(read_item(
                ctx,
                connection,
                guid,
                codec::inventory_address(c.bag_index, c.slot),
            )?);
        }
        ClientOpcodeMessage::CMSG_ITEM_NAME_QUERY(c) => {
            if let Some(mut template) = ctx.db.game_item_template().entry().find(c.item) {
                let locale = super::world_session(ctx, guid).map_or(0, |player| player.locale);
                super::locale::apply(
                    ctx,
                    locale,
                    lyracore_shared::constants::localized_text::ITEM,
                    c.item,
                    &mut template.name,
                );
                super::send(
                    ctx,
                    connection,
                    ServerOpcodeMessage::SMSG_ITEM_NAME_QUERY_RESPONSE(Box::new(
                        codec::build_item_name_query_response(c.item, template.name),
                    )),
                    false,
                )?;
            }
            return Ok(());
        }
        ClientOpcodeMessage::CMSG_WRAP_ITEM(c) => return Ok(wrap(ctx, guid, c)?),
        _ => return Err(Unhandled::Declined(message)),
    };
    let item_guids = slots.map(|slot| {
        slot.and_then(|slot| item_in_slot(ctx, guid, slot))
            .map_or(0, |item| item.guid)
    });
    let send_unchanged = || {
        let unchanged = packet(ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(
            Box::new(codec::build_inventory_unchanged(item_guids[0])),
        ));
        super::send_raw(ctx, connection, unchanged.opcode, unchanged.body, false);
    };
    let refusal_bag = match &message {
        ClientOpcodeMessage::CMSG_AUTOSTORE_BAG_ITEM(_)
        | ClientOpcodeMessage::CMSG_AUTOEQUIP_ITEM(_)
            if item_guids[0] == 0 =>
        {
            return Ok(())
        }
        // SplitItem reports only the source item and the bag that refused the split.
        ClientOpcodeMessage::CMSG_SPLIT_ITEM(c) => Some(c.destination_bag),
        ClientOpcodeMessage::CMSG_AUTOSTORE_BAG_ITEM(c) => Some(c.destination_bag),
        _ => None,
    };
    let refusal_packet = |reason| {
        if let Some((spell, failure)) = cast_result_refusal(ctx, reason) {
            return Packet {
                opcode: codec::SMSG_CAST_RESULT_OPCODE,
                body: super::cast::failure_body(ctx, guid, spell, failure),
            };
        }
        if reason == ItemRefusal::Indestructible {
            return item_refusal_packet(reason);
        }
        let failure = match refusal_bag {
            Some(bag) => codec::build_autostore_refusal(reason, item_guids[0], bag),
            None => codec::build_inventory_refusal(reason, item_guids[0], item_guids[1]),
        };
        packet(ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(
            Box::new(failure),
        ))
    };
    let mut displaced = None;
    let result = (|| {
        super::actor(ctx, guid).map_err(|_| ItemRefusal::NotRightNow)?;
        let source = slots[0].ok_or(match &message {
            ClientOpcodeMessage::CMSG_SPLIT_ITEM(_)
            | ClientOpcodeMessage::CMSG_DESTROYITEM(_)
            | ClientOpcodeMessage::CMSG_USE_ITEM(_) => ItemRefusal::ItemNotFound,
            _ => ItemRefusal::WrongSlot,
        })?;
        match message {
            ClientOpcodeMessage::CMSG_DESTROYITEM(c) => {
                crate::items::apply_item_destroy(ctx, guid, source, u32::from(c.amount))
            }
            ClientOpcodeMessage::CMSG_SPLIT_ITEM(c) if c.destination_slot == u8::MAX => {
                item_in_slot(ctx, guid, source)
                    .ok_or(ItemRefusal::ItemNotFound)?
                    .split_into_bag(ctx, u32::from(c.amount), c.destination_bag)
            }
            ClientOpcodeMessage::CMSG_SPLIT_ITEM(c) => crate::items::apply_item_split(
                ctx,
                guid,
                source,
                u32::from(c.amount),
                slots[1].ok_or(ItemRefusal::WrongSlot)?,
            ),
            ClientOpcodeMessage::CMSG_AUTOEQUIP_ITEM(_) => {
                let (result, batch) =
                    super::owner::collect_packets(guid, super::owner::Action::Equip, || {
                        crate::items::auto_equip(ctx, guid, source, &mut displaced)
                    });
                result?;
                finish_equip(ctx, guid, item_guids[0], batch);
                if ctx
                    .db
                    .game_item_instance()
                    .guid()
                    .find(item_guids[0])
                    .is_some_and(|item| crate::items::is_equipped_bag_slot(item.slot))
                {
                    super::send_to_character(
                        ctx,
                        guid,
                        ServerOpcodeMessage::SMSG_OPEN_CONTAINER(SMSG_OPEN_CONTAINER {
                            guid: lyracore_protocol::messages::Guid::new(item_guids[0]),
                        }),
                        super::EncodeFailure::Panic,
                    );
                }
                Ok(())
            }
            ClientOpcodeMessage::CMSG_AUTOSTORE_BAG_ITEM(c) => {
                if !crate::items::apply_autostore_item(ctx, guid, source, c.destination_bag)? {
                    send_unchanged();
                }
                Ok(())
            }
            ClientOpcodeMessage::CMSG_USE_ITEM(c) => {
                if let Some(item) = item_in_slot(ctx, guid, source)
                    .filter(|item| crate::items::is_carried_slot(item.slot))
                {
                    if let Some(template) = ctx
                        .db
                        .game_item_template()
                        .entry()
                        .find(item.entry)
                        .filter(|t| t.start_quest != 0)
                    {
                        if let Some(detail) =
                            super::quest::quest_detail_view(ctx, template.start_quest, guid)
                        {
                            let (opcode, body) = codec::build_quest_details_raw(item.guid, &detail);
                            super::send_raw(ctx, connection, opcode, body, false);
                        }
                        return Ok(());
                    }
                }
                let target = match (
                    c.targets.target_flags.get_item(),
                    c.targets.target_flags.get_unit(),
                ) {
                    (Some(ItemTarget::Item { item }), _) => ItemUseTarget::Item(item.guid()),
                    (Some(ItemTarget::TradeItem { trade_item }), _) => {
                        ItemUseTarget::Trade(trade_item.guid())
                    }
                    (_, Some(unit)) if unit.unit_target.guid() != 0 => {
                        ItemUseTarget::Unit(unit.unit_target.guid())
                    }
                    _ => match c.targets.target_flags.get_gameobject() {
                        Some(GoTarget::Gameobject { gameobject }) => ItemUseTarget::GameObject(
                            super::object::server_id(ctx, gameobject.guid()),
                        ),
                        Some(GoTarget::ObjectUnk { object_unk }) => ItemUseTarget::GameObject(
                            super::object::server_id(ctx, object_unk.guid()),
                        ),
                        None => c.targets.target_flags.get_dest_location().map_or(
                            ItemUseTarget::User,
                            |point| {
                                let point = &point.destination;
                                ItemUseTarget::Ground(point.x, point.y, point.z)
                            },
                        ),
                    },
                };
                let outcome = crate::items::apply_item_use_on(
                    ctx,
                    guid,
                    source,
                    Some(c.spell_index),
                    Some((
                        super::cast::explicit_mask(&c.targets),
                        super::spell::CastExtras::read(&c.targets),
                    )),
                    target,
                )?;
                match outcome {
                    ItemUseOutcome::Cast => {}
                    ItemUseOutcome::FullHealth(spell) | ItemUseOutcome::FullPower(spell) => {
                        // SpellCastResult for ALREADY_AT_FULL_HEALTH and ALREADY_AT_FULL_POWER.
                        let code = if matches!(outcome, ItemUseOutcome::FullHealth(_)) {
                            1
                        } else {
                            2
                        };
                        super::send_raw(
                            ctx,
                            connection,
                            codec::SMSG_CAST_RESULT_OPCODE,
                            super::cast::failure_body(ctx, guid, spell, code),
                            false,
                        );
                    }
                    ItemUseOutcome::BoundRefusal(reason) => {
                        let reply = refusal_packet(reason);
                        super::send_raw(ctx, connection, reply.opcode, reply.body, false);
                    }
                    ItemUseOutcome::Shapeshifted(spell) | ItemUseOutcome::BadTargets(spell) => {
                        let failure = if matches!(outcome, ItemUseOutcome::BadTargets(_)) {
                            codec::cast_failure::BAD_TARGETS
                        } else {
                            codec::cast_failure::NO_ITEMS_WHILE_SHAPESHIFTED
                        };
                        send_unchanged();
                        if ctx.db.game_spell().spell_id().find(spell).is_some() {
                            super::send_raw(
                                ctx,
                                connection,
                                codec::SMSG_CAST_RESULT_OPCODE,
                                super::cast::failure_body(ctx, guid, spell, failure),
                                false,
                            );
                        }
                    }
                }
                Ok(())
            }
            _ => Err(ItemRefusal::Internal),
        }
    })();
    let handled = result.map_err(|reason| {
        let failure = match displaced {
            Some(other) => packet(ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(
                Box::new(codec::build_inventory_refusal(reason, other, item_guids[0])),
            )),
            None => refusal_packet(reason),
        };
        Rollback::replies(vec![failure], reason.as_tag())
    });
    Ok(handled?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second panic here would abort the test run.
    #[test]
    fn a_panic_inside_a_cast_sends_no_held_values() {
        let ctx = ReducerContext::__dummy();
        let cast = std::panic::AssertUnwindSafe(|| {
            let _values = spell_values(&ctx, 1, None);
            item_values(1, update((0, Vec::new())), &mut Vec::new());
            panic!("stopped");
        });
        assert!(std::panic::catch_unwind(cast).is_err());
        assert!(SPELL_VALUES.with_borrow(Option::is_none));
    }

    #[test]
    fn swaps_validate_source_then_destination_before_identifying_items() {
        let backpack = (255, 23);
        let missing_bag = (19, 0);
        let invalid = (255, 70);
        let valid = |pos: ItemSlot| pos.container().is_none();
        assert_eq!(swap_positions(invalid, invalid, valid), Ok(None));
        assert_eq!(
            swap_positions(invalid, backpack, valid),
            Err(ItemRefusal::ItemNotFound)
        );
        assert_eq!(
            swap_positions(missing_bag, invalid, valid),
            Err(ItemRefusal::ItemNotFound)
        );
        assert_eq!(
            swap_positions(backpack, missing_bag, valid),
            Err(ItemRefusal::WrongSlot)
        );
        assert_eq!(
            swap_positions(backpack, (255, 24), valid),
            Ok(Some([23.into(), 24.into()]))
        );
    }

    #[test]
    fn wrong_bag_names_the_rejected_item_and_the_container() {
        use lyracore_protocol::messages::vanilla::SMSG_INVENTORY_CHANGE_FAILURE::ItemDoesntGoIntoBag2;
        for (slot, reversed, expected) in [
            (ItemSlot::in_bag(19, 0).unwrap(), false, (7, 9, 19)),
            (ItemSlot::in_bag(68, 1).unwrap(), true, (9, 7, 68)),
            (81.into(), false, (7, 9, 255)),
        ] {
            let ItemDoesntGoIntoBag2 {
                item1,
                item2,
                bag_type_subclass,
            } = wrong_bag_reply([7, 9], slot, reversed)
            else {
                panic!("wrong failure")
            };
            assert_eq!((item1.guid(), item2.guid(), bag_type_subclass), expected);
        }
    }

    #[test]
    fn trade_enchant_log_identifies_the_partner_as_caster() {
        for (_, body) in enchantment_messages(9, 7, 25, 0, 40) {
            assert_eq!(body[..8], 9u64.to_le_bytes());
            assert_eq!(body[8..16], 7u64.to_le_bytes());
        }
    }

    #[test]
    fn sharpening_logs_the_enchant_to_owner_and_observers() {
        let messages: Vec<_> = enchantment_messages(7, 7, 25, 0, 40).collect();
        let mut body = vec![
            7, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 25, 0, 0, 0, 40, 0, 0, 0, 0,
        ];
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0], (false, body.clone()));
        body[24] = 1;
        assert_eq!(messages[1], (true, body));
    }

    #[test]
    fn replacing_an_enchant_first_reports_the_fade_only_to_the_owner() {
        let mut messages = enchantment_messages(7, 7, 25, 40, 41);
        assert_eq!(
            messages.next(),
            Some((
                false,
                vec![0, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 25, 0, 0, 0, 40, 0, 0, 0, 0]
            ))
        );
        assert!(messages.eq(enchantment_messages(7, 7, 25, 0, 41)));
        assert_eq!(enchantment_messages(7, 7, 25, 40, 0).count(), 1);
    }
}
