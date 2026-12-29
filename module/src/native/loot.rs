use lyracore_protocol::world::Packet;
use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
        LootMethodError, LootSlotType, SMSG_INVENTORY_CHANGE_FAILURE,
    },
};
use lyracore_shared::constants::unit_flags;
use lyracore_shared::guid;
use lyracore_shared::item::ItemRefusal;
use lyracore_shared::loot_roll as roll;
use spacetimedb::{ConnectionId, ReducerContext};

use super::{game_native_player, Rollback, Unhandled};
use crate::loot::{LootRefusal, OpenItemRefusal, OpenedItem};
use crate::{game_corpse_loot, game_item_template, game_world_entity, Refusal};

fn items(ctx: &ReducerContext, target: u64, guid: u64) -> Vec<codec::LootItemView> {
    let mut items: Vec<_> = ctx
        .db
        .game_corpse_loot()
        .by_corpse()
        .filter(target)
        .filter_map(|row| {
            let (slot, listing) = row.listed_for(ctx, guid)?;
            Some(codec::LootItemView {
                slot,
                item_entry: row.item_entry,
                count: row.count,
                display_id: ctx
                    .db
                    .game_item_template()
                    .entry()
                    .find(row.item_entry)
                    .map_or(0, |item| item.display_id),
                random_property_id: row.random_property_id,
                slot_type: slot_type(listing),
            })
        })
        .collect();
    items.sort_by_key(|row| row.slot);
    items.truncate(crate::loot::MAX_LOOT_ITEMS);
    items
}

// vmangos LootView::WriteLoot never sends LOOT_SLOT_TYPE_LOCKED or LOOT_SLOT_TYPE_OWNER.
fn slot_type(listing: crate::loot::LootRowListing) -> LootSlotType {
    use crate::loot::LootRowListing;
    match listing {
        LootRowListing::Take => LootSlotType::TypeAllowLoot,
        LootRowListing::RollOngoing => LootSlotType::TypeRollOngoing,
        LootRowListing::MasterGive => LootSlotType::TypeMaster,
    }
}

// vmangos `Player::SendLoot` sends Group::MasterLoot's list after the release of another Loot
// Window and before the Loot Window.
fn master_list(ctx: &ReducerContext, guid: u64, corpse: u64) -> Option<Packet> {
    let eligible = crate::loot::master_loot_list(ctx, guid, corpse)?;
    Some(super::bounded(ServerOpcodeMessage::SMSG_LOOT_MASTER_LIST(
        Box::new(codec::build_loot_master_list(&eligible)),
    )))
}

fn loot_removed(slot: u8) -> Packet {
    super::bounded(ServerOpcodeMessage::SMSG_LOOT_REMOVED(
        codec::build_loot_removed(slot),
    ))
}

/// Takes `slot` out of every Loot Window open on `source`, as vmangos `Loot::NotifyItemRemoved`.
pub(crate) fn remove_from_windows(ctx: &ReducerContext, source: u64, slot: u8) {
    notify_windows(ctx, source, loot_removed(slot));
}

pub(crate) fn clear_money(ctx: &ReducerContext, source: u64) {
    notify_windows(
        ctx,
        source,
        super::bounded(ServerOpcodeMessage::SMSG_LOOT_CLEAR_MONEY),
    );
}

fn notify_windows(ctx: &ReducerContext, source: u64, packet: Packet) {
    for viewer in ctx.db.game_native_player().by_open_loot().filter(source) {
        super::send_raw(
            ctx,
            viewer.connection_id,
            packet.opcode,
            packet.body.clone(),
            false,
        );
    }
}

pub(crate) fn open_source(ctx: &ReducerContext, guid: u64) -> Option<u64> {
    super::world_session(ctx, guid).map(|player| player.open_loot)
}

fn open_loot(ctx: &ReducerContext, connection: ConnectionId) -> u64 {
    ctx.db
        .game_native_player()
        .connection_id()
        .find(connection)
        .map_or(0, |owner| owner.open_loot)
}

fn open(ctx: &ReducerContext, connection: ConnectionId, target: u64) {
    if let Some(mut owner) = ctx.db.game_native_player().connection_id().find(connection) {
        owner.open_loot = target;
        owner.update(ctx);
    }
}

/// vmangos `SendLoot` first releases a Loot Window open on another Loot Source.
fn release_other(ctx: &ReducerContext, connection: ConnectionId, guid: u64, target: u64) {
    let current = open_loot(ctx, connection);
    if current != 0 && current != target {
        release(ctx, connection, guid, current);
    }
}

/// Shows a Loot Window on `target`.
fn show(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    target: u64,
    loot_type: u8,
    money: u32,
    items: &[codec::LootItemView],
) {
    release_other(ctx, connection, guid, target);
    let (opcode, body) = codec::build_loot_response_raw(
        super::object::client_id(ctx, target),
        loot_type,
        money,
        items,
    );
    super::send_raw(ctx, connection, opcode, body, false);
    open(ctx, connection, target);
}

fn loot_error(target: u64, failure: LootMethodError, refusal: LootRefusal) -> Rollback {
    let (opcode, body) = codec::build_loot_error_response(target, failure);
    Rollback::replies(
        vec![lyracore_protocol::world::Packet { opcode, body }],
        refusal.as_tag(),
    )
}

fn release_response(target: u64) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_LOOT_RELEASE_RESPONSE(Box::new(codec::build_loot_release_response(
        target,
    )))
}

fn inventory_failure(failure: SMSG_INVENTORY_CHANGE_FAILURE) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(Box::new(failure))
}

fn open_refusal(target: u64, refusal: LootRefusal) -> Rollback {
    let failure = match refusal {
        LootRefusal::LootTagIneligible => LootMethodError::DidntKill,
        LootRefusal::OutOfRange => LootMethodError::TooFar,
        LootRefusal::LooterDead => LootMethodError::PlayerNotFound,
        LootRefusal::NoLootSource
        | LootRefusal::LooterUnavailable
        | LootRefusal::NothingToLoot
        | LootRefusal::ItemUnavailable
        | LootRefusal::InventoryFull
        | LootRefusal::UniqueItemHeld
        | LootRefusal::StorageRefused
        | LootRefusal::RollUnavailable
        | LootRefusal::NotMasterLooter
        | LootRefusal::RecipientUnavailable
        | LootRefusal::RecipientItemNotFound
        | LootRefusal::RecipientInventoryFull => return Rollback::silent(refusal.as_tag()),
    };
    loot_error(target, failure, refusal)
}

// Replies follow vmangos HandleAutostoreLootItemOpcode; a failed store leaves the window open.
fn take_refusal(target: u64, refusal: LootRefusal) -> Rollback {
    let released = guid::is_gameobject(target) || guid::is_item(target);
    let reply = |message| Rollback::reply(message, refusal.as_tag());
    match refusal {
        LootRefusal::NoLootSource | LootRefusal::OutOfRange if released => {
            reply(release_response(target))
        }
        LootRefusal::NoLootSource
        | LootRefusal::LootTagIneligible
        | LootRefusal::ItemUnavailable => loot_error(target, LootMethodError::DidntKill, refusal),
        LootRefusal::OutOfRange => loot_error(target, LootMethodError::TooFar, refusal),
        LootRefusal::NothingToLoot => reply(inventory_failure(codec::build_already_looted())),
        LootRefusal::InventoryFull => reply(inventory_failure(codec::build_inventory_refusal(
            ItemRefusal::InventoryFull,
            0,
            0,
        ))),
        LootRefusal::UniqueItemHeld => {
            reply(inventory_failure(codec::build_cant_carry_more_of_this()))
        }
        LootRefusal::LooterUnavailable
        | LootRefusal::LooterDead
        | LootRefusal::StorageRefused
        | LootRefusal::RollUnavailable
        | LootRefusal::NotMasterLooter
        | LootRefusal::RecipientUnavailable
        | LootRefusal::RecipientItemNotFound
        | LootRefusal::RecipientInventoryFull => Rollback::silent(refusal.as_tag()),
    }
}

fn open_item_failure(refusal: OpenItemRefusal, item: u64) -> SMSG_INVENTORY_CHANGE_FAILURE {
    let refusal = match refusal {
        OpenItemRefusal::ItemMissing => ItemRefusal::ItemNotFound,
        OpenItemRefusal::LooterDead => ItemRefusal::PlayerDead,
        OpenItemRefusal::ItemLocked => return codec::build_item_locked(item),
        OpenItemRefusal::NotLootable => ItemRefusal::NotRightNow,
    };
    codec::build_inventory_refusal(refusal, item, 0)
}

// vmangos HandleOpenItemOpcode answers a refusal with SMSG_INVENTORY_CHANGE_FAILURE on the item.
fn open_item(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    slot: Option<lyracore_shared::item::ItemSlot>,
) -> Result<(), Rollback> {
    let item = slot.and_then(|slot| crate::items::item_in_slot(ctx, guid, slot));
    let item_guid = item.as_ref().map_or(0, |item| item.guid);
    let looter = super::actor(ctx, guid).map_err(|cause| {
        Rollback::reply(
            inventory_failure(codec::build_inventory_refusal(
                ItemRefusal::NotRightNow,
                item_guid,
                0,
            )),
            cause,
        )
    })?;
    let opened = crate::loot::open_item(ctx, &looter, item).map_err(|refusal| {
        Rollback::reply(
            inventory_failure(open_item_failure(refusal, item_guid)),
            refusal.as_tag(),
        )
    })?;
    if opened == OpenedItem::Loot {
        show_source_window(ctx, connection, guid, item_guid, codec::LOOT_TYPE_CORPSE);
    }
    Ok(())
}

fn show_source_window(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    source: u64,
    loot_type: u8,
) {
    if guid::high(source) == guid::CORPSE {
        crate::loot::fill_chest_quest_slots(ctx, source, guid);
    }
    let money = crate::loot::purse(ctx, source);
    show(
        ctx,
        connection,
        guid,
        source,
        loot_type,
        money,
        &items(ctx, source, guid),
    );
}

pub(crate) fn show_fishing(ctx: &ReducerContext, guid: u64, source: u64) -> bool {
    let Some(player) = super::world_session(ctx, guid) else {
        return false;
    };
    const LOOT_FISHING: u8 = 3;
    show_source_window(ctx, player.connection_id, guid, source, LOOT_FISHING);
    true
}

pub(crate) fn show_disenchant(ctx: &ReducerContext, guid: u64, item_guid: u64) -> bool {
    let Some(player) = super::world_session(ctx, guid) else {
        return false;
    };
    const LOOT_DISENCHANTING: u8 = 4;
    show_source_window(
        ctx,
        player.connection_id,
        guid,
        item_guid,
        LOOT_DISENCHANTING,
    );
    true
}

pub(crate) fn show_private_window(ctx: &ReducerContext, guid: u64, source: u64) {
    if let Some(player) = super::world_session(ctx, guid) {
        show_source_window(
            ctx,
            player.connection_id,
            guid,
            source,
            codec::LOOT_TYPE_PICKPOCKETING,
        );
    }
}

pub(crate) fn pocket_out_of_range(ctx: &ReducerContext, guid: u64, source: u64) {
    let (opcode, body) = codec::build_loot_error_response(source, LootMethodError::TooFar);
    super::send_raw_to_character(ctx, guid, opcode, body);
}

pub(crate) fn close_source(ctx: &ReducerContext, source: u64) {
    let viewers: Vec<_> = ctx
        .db
        .game_native_player()
        .by_open_loot()
        .filter(source)
        .collect();
    for viewer in viewers {
        release(ctx, viewer.connection_id, viewer.character_guid, source);
    }
}

fn release(ctx: &ReducerContext, connection: ConnectionId, guid: u64, current: u64) {
    open(ctx, connection, 0);
    let client = super::object::client_id(ctx, current);
    // DoLootRelease acknowledges the window before the object deactivates.
    let acknowledge = || {
        super::send_to_character(
            ctx,
            guid,
            release_response(client),
            super::EncodeFailure::Panic,
        )
    };
    if !guid::is_item(current) {
        acknowledge();
        release_source(ctx, guid, current);
    } else {
        release_source(ctx, guid, current);
        acknowledge();
    }
}

/// Closes `guid`'s open Loot Window and tells its client, as vmangos calls `DoLootRelease` when a
/// Character dies or a stun or fear starts on it.
pub(crate) fn close_window(ctx: &ReducerContext, guid: u64) {
    close_window_if(ctx, guid, |_| true);
}

/// Walking away releases world loot. An opened item travels with its owner.
pub(crate) fn close_on_move(ctx: &ReducerContext, guid: u64) {
    close_window_if(ctx, guid, |source| !guid::is_item(source));
}

fn close_window_if(ctx: &ReducerContext, guid: u64, should_close: impl FnOnce(u64) -> bool) {
    let Some(player) = super::world_session(ctx, guid) else {
        return;
    };
    if player.open_loot == 0 || !should_close(player.open_loot) {
        return;
    }
    release(ctx, player.connection_id, guid, player.open_loot);
}

/// vmangos `UNIT_FLAG_LOOTING`: `SendLoot` sets it for a corpse's loot, `DoLootRelease` clears it.
fn set_looting(ctx: &ReducerContext, guid: u64, looting: bool) {
    let Some(mut looter) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    let flags = if looting {
        looter.unit_flags | unit_flags::LOOTING
    } else {
        looter.unit_flags & !unit_flags::LOOTING
    };
    if flags != looter.unit_flags {
        looter.unit_flags = flags;
        looter.update(ctx);
    }
}

/// The Loot Release of `looter_guid`'s Loot Window on `source`. A teleport or a logout that closes
/// the window does it too, as vmangos `TeleportTo` and `LogoutPlayer` call `DoLootRelease`.
pub(super) fn release_source(ctx: &ReducerContext, looter_guid: u64, source: u64) {
    set_looting(ctx, looter_guid, false);
    if guid::is_item(source) {
        crate::loot::release_item(ctx, looter_guid, source);
    } else if guid::high(source) == guid::CORPSE {
        use crate::game_corpse;
        if let Some(mut bones) = ctx.db.game_corpse().guid().find(source).filter(|body| {
            body.is_bones
                && body.insignia
                && crate::loot::corpse_is_looted(ctx, source, crate::loot::purse(ctx, source))
        }) {
            crate::loot::reap_corpse_loot_family(ctx, source);
            bones.insignia = false;
            bones.update(ctx);
            let mut fields = codec::update_mask::UpdateMaskValues::new();
            fields.set_u32(codec::update_mask::idx::CORPSE_DYNAMIC_FLAGS, 0);
            let (opcode, body) = codec::build_values_update_raw(source, &fields);
            super::visibility::broadcast_aoi(
                ctx,
                super::NativeAoi {
                    layer: crate::aoi::CORPSE,
                    entity_guid: source,
                    exclude_connection: None,
                },
                opcode,
                body,
            );
        }
    } else if guid::is_gameobject(source) {
        crate::gameobject::chest_loot_released(ctx, looter_guid, source);
    } else if ctx
        .db
        .game_world_entity()
        .guid()
        .find(source)
        .is_some_and(|unit| unit.dead)
    {
        crate::loot::release_designated_rows(ctx, looter_guid, source);
        crate::creatures::corpse_looted(ctx, source);
    }
}

pub(crate) fn refuse_chest(ctx: &ReducerContext, guid: u64, target: u64) {
    close_window(ctx, guid);
    super::send_to_character(
        ctx,
        guid,
        release_response(super::object::client_id(ctx, target)),
        super::EncodeFailure::Panic,
    );
}

pub(crate) fn show_picked_chest(ctx: &ReducerContext, guid: u64, target: u64) {
    let Some(player) = super::world_session(ctx, guid) else {
        return;
    };
    let connection = player.connection_id;
    if player.open_loot != 0 && player.open_loot != target {
        // DoLootRelease can run a script that changes the actor, replaces
        // this roll on the same placement, or opens another window.
        use crate::game_corpse_loot_eligible;
        let openers = ctx.db.game_corpse_loot_eligible();
        let Some(opener) = openers
            .by_corpse()
            .filter(target)
            .find(|row| row.eligible_guid == guid)
        else {
            return;
        };
        release_other(ctx, connection, guid, target);
        if openers.id().find(opener.id).is_none()
            || super::world_session(ctx, guid)
                .is_none_or(|current| current.connection_id != connection || current.open_loot != 0)
            || crate::loot::reach(ctx, guid, target).is_err()
        {
            return;
        }
    }
    let loot_type = codec::LOOT_TYPE_PICKPOCKETING;
    let items = items(ctx, target, guid);
    let money = crate::loot::purse(ctx, target);
    show(ctx, connection, guid, target, loot_type, money, &items);
}

fn looter_error(player_flags: u32, unit_bytes_1: u32, stunned: bool) -> Option<LootMethodError> {
    if player_flags & lyracore_shared::constants::player_flags::NO_PLAY_TIME != 0 {
        Some(LootMethodError::PlayTimeExceeded)
    } else if unit_bytes_1 & 0xff != 0 {
        Some(LootMethodError::Notstanding)
    } else if stunned {
        Some(LootMethodError::Stunned)
    } else {
        None
    }
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    let open_loot = || open_loot(ctx, connection);
    let handled: Result<(), Rollback> = match message {
        ClientOpcodeMessage::CMSG_LOOT(c) => {
            let actor = super::actor(ctx, guid)?;
            let target = c.guid.guid();
            if actor.dead {
                return Err(open_refusal(target, LootRefusal::LooterDead).into());
            }
            if let Some(error) = looter_error(
                actor.player_flags,
                actor.unit_bytes_1,
                crate::spell::is_stunned(ctx, guid),
            ) {
                return Err(loot_error(target, error, LootRefusal::LooterUnavailable).into());
            }
            if guid::high(target) == guid::CORPSE {
                crate::loot::reach(ctx, guid, target)
                    .map_err(|reason| open_refusal(target, reason))?;
                crate::spell::interrupt_non_melee_spells(ctx, guid, 0);
                crate::spell::break_auras_on_gameobject_use(ctx, guid);
                close_window(ctx, guid);
                show_source_window(ctx, connection, guid, target, codec::LOOT_TYPE_CORPSE);
                set_looting(ctx, guid, true);
                return Ok(());
            }
            let money = ctx
                .db
                .game_world_entity()
                .guid()
                .find(target)
                .map_or(0, |row| row.money);
            // HandleLootOpcode always requests LOOT_CORPSE. Only effect 95 rolls a skin.
            crate::loot::open_creature_corpse(ctx, guid, target)
                .map_err(|reason| open_refusal(target, reason))?;
            crate::spell::interrupt_non_melee_spells(ctx, guid, 0);
            crate::spell::break_auras_on_gameobject_use(ctx, guid);
            // Player::SendLoot releases even a window on this same corpse. This can
            // free the round-robin turn before we compute the new listing.
            close_window(ctx, guid);
            if let Some(list) = master_list(ctx, guid, target) {
                super::send_raw(ctx, connection, list.opcode, list.body, false);
            }
            let items = items(ctx, target, guid);
            show(
                ctx,
                connection,
                guid,
                target,
                codec::LOOT_TYPE_CORPSE,
                money,
                &items,
            );
            set_looting(ctx, guid, true);
            Ok(())
        }
        ClientOpcodeMessage::CMSG_GAMEOBJ_USE(c) => {
            super::actor(ctx, guid)?;
            let target = super::object::server_id(ctx, c.guid.guid());
            crate::gameobject::request_use_gameobject(ctx, guid, target)?;
            Ok(())
        }
        ClientOpcodeMessage::CMSG_LOOT_MONEY => {
            super::actor(ctx, guid)?;
            let current = open_loot();
            if current == 0 {
                return Ok(());
            }
            // vmangos HandleLootMoneyOpcode answers no refusal.
            crate::loot::claim_money(ctx, guid, current)
                .map_err(|reason| Rollback::silent(reason.as_tag()))?;
            Ok(())
        }
        ClientOpcodeMessage::CMSG_AUTOSTORE_LOOT_ITEM(c) => {
            super::actor(ctx, guid)?;
            let current = open_loot();
            if current == 0 {
                return Ok(());
            }
            let notify_removed = |taken: &crate::loot::CorpseLoot| {
                // A shared row leaves every open Loot Window; a reserved copy only its taker's.
                if taken.quest_only && taken.reserved_for == 0 {
                    for viewer in ctx.db.game_native_player().by_open_loot().filter(current) {
                        // The pickup may have just satisfied the last quest objective.
                        let slot = if viewer.character_guid == guid {
                            Some(c.item_slot)
                        } else {
                            taken.window_slot(ctx, viewer.character_guid)
                        };
                        if let Some(slot) = slot {
                            let packet = loot_removed(slot);
                            super::send_raw(
                                ctx,
                                viewer.connection_id,
                                packet.opcode,
                                packet.body,
                                false,
                            );
                        }
                    }
                } else if taken.reserved_for == 0 {
                    remove_from_windows(ctx, current, taken.slot);
                } else {
                    let packet = loot_removed(c.item_slot);
                    super::send_raw(ctx, connection, packet.opcode, packet.body, false);
                }
            };
            // LootHandler.cpp:191–230 stores the item, removes the slot and sends
            // the receipt before the player's dirty inventory and quest fields.
            let (result, mut batch) =
                super::owner::collect_packets(guid, super::owner::Action::Loot, || {
                    crate::loot::take_item(ctx, guid, current, c.item_slot, notify_removed)
                });
            result
                .map_err(|reason| take_refusal(super::object::client_id(ctx, current), reason))?;
            if let Some(packet) = batch.values(ctx) {
                super::send_raw(ctx, connection, packet.opcode, packet.body, false);
            }
            Ok(())
        }
        ClientOpcodeMessage::CMSG_LOOT_RELEASE(_) => {
            super::actor(ctx, guid)?;
            let current = open_loot();
            if current == 0 {
                return Ok(());
            }
            release(ctx, connection, guid, current);
            Ok(())
        }
        ClientOpcodeMessage::CMSG_OPEN_ITEM(c) => open_item(
            ctx,
            connection,
            guid,
            codec::inventory_address(c.bag_index, c.slot),
        ),
        ClientOpcodeMessage::CMSG_LOOT_ROLL(c) => {
            let voter = super::actor(ctx, guid)?;
            let slot =
                u8::try_from(c.item_slot).map_err(|_| Refusal::from("invalid Loot Roll slot"))?;
            Ok(crate::loot::cast_vote_on(
                ctx,
                super::object::server_id(ctx, c.item.guid()),
                slot,
                &voter,
                c.vote.as_int(),
            )?)
        }
        ClientOpcodeMessage::CMSG_LOOT_MASTER_GIVE(c) => {
            super::actor(ctx, guid)?;
            let corpse = super::object::server_id(ctx, c.loot.guid());
            let target = c.player.guid();
            match crate::loot::apply_master_give(ctx, guid, corpse, c.slot_id, target) {
                Ok(()) => Ok(()),
                Err(reason) => master_refusal(ctx, connection, c.loot.guid(), target, reason),
            }
        }
        other => return Err(Unhandled::Declined(other)),
    };
    Ok(handled?)
}

fn master_refusal(
    ctx: &ReducerContext,
    connection: ConnectionId,
    client_corpse: u64,
    target: u64,
    reason: LootRefusal,
) -> Result<(), Rollback> {
    use crate::actor::ActionRefusalKind;
    let error = match reason {
        LootRefusal::NothingToLoot => {
            return Err(Rollback::messages(
                [
                    release_response(client_corpse),
                    inventory_failure(codec::build_inventory_refusal(
                        ItemRefusal::ItemNotFound,
                        0,
                        0,
                    )),
                ],
                reason.as_tag(),
            ));
        }
        LootRefusal::RecipientUnavailable => LootMethodError::PlayerNotFound,
        LootRefusal::OutOfRange => LootMethodError::TooFar,
        LootRefusal::LootTagIneligible | LootRefusal::StorageRefused => {
            LootMethodError::MasterOther
        }
        LootRefusal::RecipientItemNotFound
        | LootRefusal::RecipientInventoryFull
        | LootRefusal::UniqueItemHeld => {
            // These refusals occur while planning storage, before any inventory mutation.
            // Commit both deliveries together since rollback replies reach only the giver.
            let (cause, error) = if reason == LootRefusal::RecipientItemNotFound {
                (
                    ActionRefusalKind::MissingResource,
                    LootMethodError::MasterOther,
                )
            } else if reason == LootRefusal::RecipientInventoryFull {
                (
                    ActionRefusalKind::InventoryFull,
                    LootMethodError::MasterInvFull,
                )
            } else {
                (
                    ActionRefusalKind::DuplicateItem,
                    LootMethodError::MasterUniqueItem,
                )
            };
            roll_storage_failure(ctx, target, cause);
            let (opcode, body) = codec::build_loot_error_response(client_corpse, error);
            super::send_raw(ctx, connection, opcode, body, false);
            return Ok(());
        }
        _ => LootMethodError::DidntKill,
    };
    Err(loot_error(client_corpse, error, reason))
}

pub(crate) fn roll_storage_failure(
    ctx: &ReducerContext,
    winner: u64,
    cause: crate::actor::ActionRefusalKind,
) {
    use crate::actor::ActionRefusalKind;
    let failure = match cause {
        ActionRefusalKind::InventoryFull => {
            codec::build_inventory_refusal(ItemRefusal::InventoryFull, 0, 0)
        }
        ActionRefusalKind::MissingResource => {
            codec::build_inventory_refusal(ItemRefusal::ItemNotFound, 0, 0)
        }
        ActionRefusalKind::DuplicateItem => codec::build_cant_carry_more_of_this(),
        _ => return,
    };
    super::send_to_character(
        ctx,
        winner,
        inventory_failure(failure),
        super::EncodeFailure::Panic,
    );
}

pub(super) fn group_event(
    ctx: &ReducerContext,
    recipient: u64,
    kind: u8,
    other: u64,
    payload: &str,
) {
    if !super::has_world_session(ctx, recipient) {
        return;
    }
    let message = match kind {
        roll::event_kind::ROLL_START => {
            roll::decode_start(payload).map(|(corpse, slot, entry, countdown, property)| {
                ServerOpcodeMessage::SMSG_LOOT_START_ROLL(Box::new(codec::build_loot_start_roll(
                    super::object::client_id(ctx, corpse),
                    slot,
                    entry,
                    countdown,
                    property,
                )))
            })
        }
        roll::event_kind::ROLL_VOTE => {
            if let Some((corpse, slot, entry, number, vote, _, property)) =
                roll::decode_vote(payload)
            {
                let (opcode, body) = codec::build_loot_roll(
                    super::object::client_id(ctx, corpse),
                    slot,
                    other,
                    entry,
                    number,
                    vote,
                    property,
                );
                super::send_raw_to_character(ctx, recipient, opcode, body);
                return;
            }
            None
        }
        roll::event_kind::ROLL_WON => {
            roll::decode_won(payload).map(|(corpse, slot, entry, number, vote, property)| {
                ServerOpcodeMessage::SMSG_LOOT_ROLL_WON(Box::new(codec::build_loot_roll_won(
                    super::object::client_id(ctx, corpse),
                    slot,
                    entry,
                    other,
                    number,
                    vote,
                    property,
                )))
            })
        }
        roll::event_kind::ALL_PASSED => {
            roll::decode_all_passed(payload).map(|(corpse, slot, entry, property)| {
                ServerOpcodeMessage::SMSG_LOOT_ALL_PASSED(Box::new(codec::build_loot_all_passed(
                    super::object::client_id(ctx, corpse),
                    slot,
                    entry,
                    property,
                )))
            })
        }
        roll::event_kind::MONEY_SHARE => roll::decode_money_share(payload).map(|share| {
            ServerOpcodeMessage::SMSG_LOOT_MONEY_NOTIFY(codec::build_loot_money_notify(share))
        }),
        _ => return,
    };
    if let Some(message) = message {
        super::send_to_character(ctx, recipient, message, super::EncodeFailure::Panic);
    } else {
        spacetimedb::log::error!("invalid native Loot Roll event {kind} for Character {recipient}");
    }
}

/// Group membership changes the viewer's tap rights even if the creature itself never changes.
pub(super) fn refresh_taps(ctx: &ReducerContext, viewer: u64) {
    use crate::aoi::{game_aoi_grant, WORLD_ENTITY};
    use crate::loot::tag::game_creature_loot_tag_group;
    if !super::has_world_session(ctx, viewer) || super::is_world_porting(ctx, viewer) {
        return;
    }
    for grant in ctx
        .db
        .game_aoi_grant()
        .by_viewer()
        .filter((viewer, WORLD_ENTITY))
        .filter(|grant| guid::is_creature(grant.entity_guid))
    {
        if ctx
            .db
            .game_creature_loot_tag_group()
            .creature_guid()
            .find(grant.entity_guid)
            .is_none()
        {
            continue;
        }
        if let Some(unit) = ctx.db.game_world_entity().guid().find(grant.entity_guid) {
            let flags = dynamic_flags(ctx, &unit, viewer);
            let (opcode, body) = codec::build_dynamic_flags_values(unit.guid, flags);
            super::send_raw_to_character(ctx, viewer, opcode, body);
        }
    }
}

pub(super) fn dynamic_flags(ctx: &ReducerContext, entity: &crate::WorldEntity, viewer: u64) -> u32 {
    DynamicFlags::of(ctx, entity).to(ctx, viewer)
}

pub(super) struct DynamicFlags<'a> {
    entity: &'a crate::WorldEntity,
    rights: Option<crate::loot::tag::LootRights>,
}

impl<'a> DynamicFlags<'a> {
    pub(super) fn of(ctx: &ReducerContext, entity: &'a crate::WorldEntity) -> Self {
        use crate::loot::tag::LootRights;
        let rights = if entity.dead {
            Some(LootRights::corpse(ctx, entity.guid))
        } else if entity.is_player() {
            None
        } else {
            Some(LootRights::live(ctx, entity.guid))
        };
        Self { entity, rights }
    }

    pub(super) fn to(&self, ctx: &ReducerContext, viewer: u64) -> u32 {
        self.loot_bits(ctx, viewer)
            | super::aura::fields::dynamic(crate::spell::auras_on(ctx, self.entity.guid), viewer)
    }

    fn loot_bits(&self, ctx: &ReducerContext, viewer: u64) -> u32 {
        use lyracore_shared::constants::unit_dynamic_flags::{LOOTABLE, TAPPED, TAPPED_BY_PLAYER};
        let mut flags = self.entity.dynamic_flags;
        let Some(rights) = &self.rights else {
            return flags;
        };
        let crate::loot::tag::ViewerRights { allowed, tap } = rights.for_viewer(ctx, viewer);
        // Loot can run out before the corpse decays. The tap bits remain independent.
        if !allowed {
            flags &= !LOOTABLE;
        }
        if self.entity.is_player() {
            return flags;
        }
        flags &= !(TAPPED | TAPPED_BY_PLAYER);
        flags
            | match tap {
                Some(true) => TAPPED | TAPPED_BY_PLAYER,
                Some(false) => TAPPED,
                None => 0,
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loot_checks_play_time_then_stand_state_then_stun() {
        for (flags, pose, stunned, code) in [
            (0x2000, 1, true, 11),
            (0, 1, true, 8),
            (0, 7, false, 8),
            (0, 0, true, 9),
        ] {
            let error = looter_error(flags, pose, stunned).unwrap();
            assert_eq!(codec::build_loot_error_response(1, error).1[9], code);
        }
        assert_eq!(looter_error(0x1000, 0x100, false), None);
    }
}
