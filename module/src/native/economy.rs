use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
        BuyBankSlotResult, BuyResult, SellItemResult,
    },
};
use spacetimedb::{ConnectionId, ReducerContext};

use super::{game_native_player, Rollback, Unhandled};
use crate::game_item_instance;
use crate::items::{
    BankSlotRefusal, BankTransfer, BuyRefusal, BuybackItem, BuybackRefusal, SellRefusal,
};
use crate::npc_interaction::{NpcGate, NpcService};
use crate::Refusal;

fn interaction(
    ctx: &ReducerContext,
    guid: u64,
    npc: u64,
    service: NpcService,
) -> Result<(crate::WorldEntity, crate::WorldEntity), Refusal> {
    super::actor(ctx, guid)?;
    crate::npc_interaction::gate(ctx, guid, npc, service).map_err(Refusal::from)
}

pub(super) fn vendor(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    npc: u64,
    menu_mask: u32,
) -> Result<(), Refusal> {
    const MAX_VENDOR_ITEMS: usize = 128;
    let character = super::settled_actor(ctx, guid)?;
    if character.dead || character.health == 0 {
        return Ok(());
    }
    let Ok(npc) = crate::npc_interaction::serving_npc(ctx, &character, npc, NpcService::Vendor)
    else {
        return Ok(super::send(
            ctx,
            connection,
            ServerOpcodeMessage::SMSG_SELL_ITEM(Box::new(codec::build_sell_item_refusal(
                0,
                0,
                SellItemResult::CantFindVendor,
            ))),
            false,
        )?);
    };
    crate::creatures::eventai::movement::pause_for_interaction(ctx, &npc);
    crate::spell::interrupt_on_npc_interaction(ctx, guid);
    // Player::OnGossipSelect treats a zero mask as VENDOR_MENU_ALL.
    const NORMAL: u32 = 1;
    const TEMPLATE: u32 = 2;
    let items = crate::items::vendor_offers(ctx, &character, &npc)
        .filter(|(row, _)| {
            let source = if row.from_template { TEMPLATE } else { NORMAL };
            menu_mask == 0 || menu_mask & source != 0
        })
        .take(MAX_VENDOR_ITEMS)
        .map(|(row, item)| codec::VendorItemView {
            item_entry: item.entry,
            display_id: item.display_id,
            buy_price: crate::items::vendor_purchase_price(
                ctx,
                guid,
                npc.faction_template,
                item.buy_price,
            ),
            max_durability: item.max_durability,
            available_count: crate::items::vendor_stock::available(ctx, npc.guid, &row, &item),
            buy_count: item.buy_count,
        })
        .collect::<Vec<_>>();
    let (opcode, body) = codec::build_list_inventory_raw(npc.guid, &items);
    super::send_raw(ctx, connection, opcode, body, false);
    Ok(())
}

pub(super) fn bank(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    npc: u64,
) -> Result<(), Refusal> {
    interaction(ctx, guid, npc, NpcService::Banker)?;
    let mut player = super::world_session(ctx, guid).ok_or("missing bank session")?;
    player.current_banker_guid = npc;
    ctx.db.game_native_player().connection_id().update(player);
    Ok(super::send(
        ctx,
        connection,
        ServerOpcodeMessage::SMSG_SHOW_BANK(codec::build_show_bank(npc)),
        false,
    )?)
}

pub(super) fn buyback(ctx: &ReducerContext, guid: u64) -> Vec<BuybackItem> {
    crate::items::buyback_entries(ctx, guid)
}

pub(super) fn replay_buyback(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
) -> Result<(), String> {
    for row in buyback(ctx, guid) {
        let view = buyback_item(ctx, &row);
        let packet = codec::build_item_create_object(&view).packet();
        super::send_raw(ctx, connection, packet.opcode, packet.body, false);
        if let Some((opcode, body)) = codec::build_item_followup_values(&view) {
            super::send_raw(ctx, connection, opcode, body, false);
        }
        buyback_values(
            ctx,
            row.character_guid,
            row.slot,
            row.item_guid,
            row.price,
            row.timestamp,
        );
    }
    Ok(())
}

pub(super) fn buyback_item(ctx: &ReducerContext, row: &BuybackItem) -> codec::ItemInstanceView {
    let mut view = super::view::item(ctx, &row.item.clone().into());
    view.contained_guid = Some(0);
    if let Some(paused) = &row.temporary_enchantment {
        view.temporary_enchantment = codec::TemporaryEnchantmentView {
            enchantment: paused.enchant_id,
            duration_ms: (paused.remaining_micros / 1000).clamp(0, i64::from(u32::MAX)) as u32,
            charges: paused.charges,
        };
    }
    view
}

pub(super) fn buyback_values(
    ctx: &ReducerContext,
    character_guid: u64,
    slot: u8,
    item_guid: u64,
    price: u32,
    timestamp: u32,
) {
    use codec::update_mask::idx;
    let index = u16::from(slot - crate::items::BUYBACK_START);
    let mut mask = codec::update_mask::UpdateMaskValues::new();
    mask.set_u64(
        idx::PLAYER_FIELD_VENDORBUYBACK_SLOT_1 + index * 2,
        item_guid,
    )
    .set_u32(idx::PLAYER_FIELD_BUYBACK_PRICE_1 + index, price)
    .set_u32(idx::PLAYER_FIELD_BUYBACK_TIMESTAMP_1 + index, timestamp);
    let (opcode, body) = codec::build_values_update_raw(character_guid, &mask);
    super::send_raw_to_character(ctx, character_guid, opcode, body);
}

pub(crate) fn buyback_removed(ctx: &ReducerContext, row: &BuybackItem) {
    buyback_values(ctx, row.character_guid, row.slot, 0, 0, 0);
}

pub(crate) fn buyback_destroyed(ctx: &ReducerContext, row: &BuybackItem) {
    super::send_to_character(
        ctx,
        row.character_guid,
        ServerOpcodeMessage::SMSG_DESTROY_OBJECT(codec::build_destroy_object(row.item_guid)),
        super::EncodeFailure::Panic,
    );
}

fn owned_slot(
    ctx: &ReducerContext,
    guid: u64,
    item: u64,
) -> Result<lyracore_shared::item::ItemSlot, String> {
    ctx.db
        .game_item_instance()
        .guid()
        .find(item)
        .filter(|row| row.owner_guid == guid && !row.address().bank_socket())
        .map(|row| row.address())
        .ok_or_else(|| "Character does not own that item".into())
}

pub(crate) fn purchase_started(
    ctx: &ReducerContext,
    character: u64,
    vendor: u64,
    vendor_slot: u32,
    amount_for_sale: u32,
    lots: u32,
) {
    if !super::has_world_session(ctx, character) {
        return;
    }
    let reply = ServerOpcodeMessage::SMSG_BUY_ITEM(Box::new(
        lyracore_protocol::messages::vanilla::SMSG_BUY_ITEM {
            guid: lyracore_protocol::messages::Guid::new(vendor),
            vendor_slot,
            amount_for_sale,
            amount_bought: lots,
        },
    ));
    super::send_to_character(ctx, character, reply, super::EncodeFailure::Panic);
}

// Refusals can advance restock; see docs/danger-zones.md#vendor-stock-migration.
fn purchase_failed(
    ctx: &ReducerContext,
    connection: ConnectionId,
    vendor: u64,
    entry: u32,
    refusal: BuyRefusal,
) -> Result<(), Rollback> {
    let (refusal, must_roll_back) = match refusal {
        BuyRefusal::CommitFailed(cause) => (*cause, true),
        refusal => (refusal, false),
    };
    use crate::actor::ActionRefusalKind;
    use lyracore_protocol::messages::vanilla::InventoryResult;
    let inventory_error = match &refusal {
        BuyRefusal::Equipment {
            result,
            required_level,
        } => Some((*result, *required_level)),
        BuyRefusal::Storage(cause) => match cause.kind {
            ActionRefusalKind::InventoryFull => Some((InventoryResult::InventoryFull, 0)),
            ActionRefusalKind::DuplicateItem => Some((InventoryResult::CantCarryMoreOfThis, 0)),
            _ => None,
        },
        _ => None,
    };
    let packet = if let Some((result, required_level)) = inventory_error {
        let mut body = vec![result.as_int()];
        if result == InventoryResult::CantEquipLevelI {
            body.extend(u32::from(required_level).to_le_bytes());
        }
        body.extend([0; 17]);
        lyracore_protocol::world::Packet {
            opcode: codec::SMSG_INVENTORY_CHANGE_FAILURE_OPCODE,
            body,
        }
    } else {
        let vendor = match refusal {
            BuyRefusal::Vendor(_) | BuyRefusal::UnknownItem => 0,
            _ => vendor,
        };
        let result = buy_result(&refusal);
        lyracore_protocol::world::encode(&ServerOpcodeMessage::SMSG_BUY_FAILED(Box::new(
            codec::build_buy_failed(vendor, entry, result),
        )))
        .map_err(|cause| Rollback::Failure(cause.to_string()))?
    };
    if must_roll_back {
        return Err(Rollback::replies(vec![packet], refusal));
    }
    spacetimedb::log::debug!("purchase refused: {refusal}");
    super::send_raw(ctx, connection, packet.opcode, packet.body, false);
    Ok(())
}

fn purchase_in_slot(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    request: &lyracore_protocol::messages::vanilla::CMSG_BUY_ITEM_IN_SLOT,
) -> Result<(), Rollback> {
    let character = super::actor(ctx, guid)?;
    let bag = if request.bag.guid() == guid {
        255
    } else {
        let Some(bag) = ctx
            .db
            .game_item_instance()
            .guid()
            .find(request.bag.guid())
            .filter(|item| item.owner_guid == guid && (19..23).contains(&item.slot))
        else {
            return Ok(());
        };
        bag.slot
    };
    if character.dead || character.health == 0 {
        return Ok(());
    }
    let vendor = request.vendor.guid();
    match crate::items::apply_buy_item_to(
        ctx,
        guid,
        vendor,
        request.item,
        u32::from(request.amount),
        Some((bag, request.bag_slot)),
    ) {
        Ok(()) => Ok(()),
        Err(refusal) => purchase_failed(ctx, connection, vendor, request.item, refusal),
    }
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    let handled: Result<(), Rollback> = match message {
        ClientOpcodeMessage::CMSG_LIST_INVENTORY(c) => {
            Ok(vendor(ctx, connection, guid, c.guid.guid(), 0)?)
        }
        ClientOpcodeMessage::CMSG_BANKER_ACTIVATE(c) => {
            Ok(bank(ctx, connection, guid, c.guid.guid())?)
        }
        ClientOpcodeMessage::CMSG_BUY_ITEM(c) => {
            let vendor = c.vendor.guid();
            let result = super::actor(ctx, guid)
                .map_err(BuyRefusal::from)
                .and_then(|character| {
                    if character.dead || character.health == 0 {
                        return Ok(());
                    }
                    crate::items::apply_buy_item(ctx, guid, vendor, c.item, u32::from(c.amount))
                });
            match result {
                Ok(()) => Ok(()),
                Err(refusal) => purchase_failed(ctx, connection, vendor, c.item, refusal),
            }
        }
        ClientOpcodeMessage::CMSG_BUY_ITEM_IN_SLOT(c) => {
            purchase_in_slot(ctx, connection, guid, &c)
        }
        ClientOpcodeMessage::CMSG_SELL_ITEM(c) => {
            let item = c.item.guid();
            if item == 0 {
                return Ok(());
            }
            super::actor(ctx, guid)?;
            let vendor = c.vendor.guid();
            crate::items::apply_item_sell_count(ctx, guid, vendor, item, u32::from(c.amount))
                .or_else(|refusal| {
                    let reply = ServerOpcodeMessage::SMSG_SELL_ITEM(Box::new(
                        codec::build_sell_item_refusal(
                            if matches!(refusal, SellRefusal::Vendor(_)) {
                                0
                            } else {
                                vendor
                            },
                            item,
                            sell_result(&refusal),
                        ),
                    ));
                    // Keep the vendor interaction's Feign Death removal on ordinary refusals.
                    if matches!(refusal, SellRefusal::Settlement(_)) {
                        return Err(Rollback::reply(reply, refusal));
                    }
                    super::send(ctx, connection, reply, false).map_err(Rollback::Failure)
                })
        }
        ClientOpcodeMessage::CMSG_BUYBACK_ITEM(c) => {
            super::actor(ctx, guid)?;
            let index = c
                .slot
                .as_int()
                .checked_sub(69)
                .filter(|index| *index < 12)
                .map_or(u8::MAX, |index| index as u8);
            crate::items::apply_buyback_item(ctx, guid, c.guid.guid(), index)
                .or_else(|cause| {
                    let reply = match &cause {
                        BuybackRefusal::Vendor(_) => ServerOpcodeMessage::SMSG_SELL_ITEM(Box::new(
                            codec::build_sell_item_refusal(0, 0, SellItemResult::CantFindVendor),
                        )),
                        BuybackRefusal::Money { entry } => ServerOpcodeMessage::SMSG_BUY_FAILED(Box::new(
                            codec::build_buy_failed(c.guid.guid(), *entry, BuyResult::NotEnoughMoney),
                        )),
                        BuybackRefusal::Limit { item_guid } => ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(Box::new(
                            lyracore_protocol::messages::vanilla::SMSG_INVENTORY_CHANGE_FAILURE::CantCarryMoreOfThis {
                                item1: lyracore_protocol::messages::Guid::new(*item_guid),
                                item2: lyracore_protocol::messages::Guid::new(0),
                                bag_type_subclass: 0,
                            },
                        )),
                        BuybackRefusal::Storage { item_guid, cause, .. } => ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(Box::new(
                            codec::build_inventory_refusal(
                                if cause.kind == crate::actor::ActionRefusalKind::InventoryFull {
                                    lyracore_shared::item::ItemRefusal::InventoryFull
                                } else { lyracore_shared::item::ItemRefusal::Internal },
                                *item_guid, 0,
                            ),
                        )),
                        BuybackRefusal::Empty | BuybackRefusal::Refused(_) => ServerOpcodeMessage::SMSG_BUY_FAILED(Box::new(
                            codec::build_buy_failed(c.guid.guid(), 0, BuyResult::CantFindItem),
                        )),
                    };
                    // Ordinary refusals keep the vendor interaction's Feign Death removal.
                    if matches!(cause, BuybackRefusal::Storage { must_roll_back: true, .. }) {
                        return Err(Rollback::reply(reply, cause));
                    }
                    super::send(ctx, connection, reply, false).map_err(Rollback::Failure)
                })
        }
        ClientOpcodeMessage::CMSG_REPAIR_ITEM(c) => {
            let result = super::actor(ctx, guid)
                .map_err(String::from)
                .and_then(|_| {
                    if c.item.guid() == 0 {
                        Ok(u8::MAX.into())
                    } else {
                        owned_slot(ctx, guid, c.item.guid())
                    }
                })
                .and_then(|slot| {
                    crate::spell::interrupt_on_npc_interaction(ctx, guid);
                    crate::items::apply_player_repair(ctx, guid, c.npc.guid(), slot)
                });
            result.map_err(Rollback::silent)
        }
        ClientOpcodeMessage::CMSG_BUY_BANK_SLOT(c) => {
            let reply = |result| {
                ServerOpcodeMessage::SMSG_BUY_BANK_SLOT_RESULT(codec::build_buy_bank_slot_result(
                    result,
                ))
            };
            super::actor(ctx, guid)
                .map_err(|refusal| Rollback::reply(reply(BuyBankSlotResult::NotBanker), refusal))?;
            crate::items::apply_buy_bank_slot(ctx, guid, c.guid.guid())
                .map_err(|refusal| Rollback::reply(reply(bank_slot_result(&refusal)), refusal))?;
            Ok(())
        }
        ClientOpcodeMessage::CMSG_AUTOBANK_ITEM(c) => auto_bank(
            ctx,
            connection,
            guid,
            c.bag_index,
            c.slot_index,
            BankTransfer::Deposit,
        ),
        ClientOpcodeMessage::CMSG_AUTOSTORE_BANK_ITEM(c) => auto_bank(
            ctx,
            connection,
            guid,
            c.bag_index,
            c.slot_index,
            BankTransfer::AutoStore,
        ),
        other => return Err(Unhandled::Declined(other)),
    };
    Ok(handled?)
}

fn buy_result(refusal: &BuyRefusal) -> BuyResult {
    match refusal {
        BuyRefusal::Vendor(_) => BuyResult::DistanceTooFar,
        BuyRefusal::NotEnoughMoney { .. } => BuyResult::NotEnoughMoney,
        BuyRefusal::SoldOut => BuyResult::ItemAlreadySold,
        BuyRefusal::CommitFailed(cause) => buy_result(cause),
        BuyRefusal::UnknownItem => BuyResult::CantFindItem,
        BuyRefusal::Reputation => BuyResult::ReputationRequire,
        BuyRefusal::HonorRank => BuyResult::RankRequire,
        BuyRefusal::Refused(_) | BuyRefusal::Storage(_) | BuyRefusal::Equipment { .. } => {
            BuyResult::CantFindItem
        }
    }
}

fn sell_result(refusal: &SellRefusal) -> SellItemResult {
    match refusal {
        SellRefusal::Vendor(refusal) => match refusal.gate {
            NpcGate::CharacterAbsent => SellItemResult::CantSellItem,
            NpcGate::CharacterDead
            | NpcGate::NpcAbsent
            | NpcGate::WrongService
            | NpcGate::NpcDead
            | NpcGate::NotSelectable
            | NpcGate::OtherMap
            | NpcGate::OutOfRange
            | NpcGate::Unfriendly => SellItemResult::CantFindVendor,
        },
        SellRefusal::NoItemInSlot(_) | SellRefusal::MissingTemplate(_) => {
            SellItemResult::CantFindItem
        }
        SellRefusal::Refused(_) | SellRefusal::Settlement(_) => SellItemResult::CantSellItem,
    }
}

fn bank_slot_result(refusal: &BankSlotRefusal) -> BuyBankSlotResult {
    match refusal {
        BankSlotRefusal::AlreadyMaxed => BuyBankSlotResult::FailedTooMany,
        BankSlotRefusal::CannotAfford { .. } => BuyBankSlotResult::InsufficientFunds,
        BankSlotRefusal::Banker(_) => BuyBankSlotResult::NotBanker,
    }
}

fn auto_bank(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    bag: u8,
    slot: u8,
    transfer: BankTransfer,
) -> Result<(), Rollback> {
    let Some(item) = codec::inventory_address(bag, slot)
        .and_then(|slot| crate::items::item_in_slot(ctx, guid, slot))
    else {
        return Ok(());
    };
    super::actor(ctx, guid)?;
    let reply = |failure| ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(Box::new(failure));
    let moved = transfer
        .apply(ctx, guid, item.address())
        .map_err(|reason| {
            let failure = codec::build_inventory_refusal(reason, item.guid, 0);
            Rollback::reply(reply(failure), reason.as_tag())
        })?;
    if !moved {
        super::send(
            ctx,
            connection,
            reply(codec::build_inventory_unchanged(item.guid)),
            false,
        )
        .map_err(Rollback::Failure)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::npc_interaction::NpcRefusal;

    fn npc(gate: NpcGate) -> NpcRefusal {
        NpcRefusal {
            gate,
            service: NpcService::Vendor,
        }
    }

    #[test]
    fn every_buy_refusal_reports_its_smsg_buy_failed_result() {
        use BuyRefusal as R;
        use NpcGate as G;
        for (refusal, code) in [
            (R::Vendor(npc(G::CharacterAbsent)), 5),
            (R::Vendor(npc(G::CharacterDead)), 5),
            (R::Vendor(npc(G::NpcAbsent)), 5),
            (R::Vendor(npc(G::WrongService)), 5),
            (R::Vendor(npc(G::NpcDead)), 5),
            (R::Vendor(npc(G::NotSelectable)), 5),
            (R::Vendor(npc(G::OtherMap)), 5),
            (R::Vendor(npc(G::OutOfRange)), 5),
            (R::Vendor(npc(G::Unfriendly)), 5),
            (R::NotEnoughMoney { have: 9, need: 10 }, 2),
            (R::SoldOut, 1),
            (R::Refused("vendor does not sell that item".into()), 0),
        ] {
            assert_eq!(buy_result(&refusal).as_int(), code, "{refusal}");
        }
    }

    #[test]
    fn every_sell_refusal_reports_its_smsg_sell_item_result() {
        use NpcGate as G;
        use SellRefusal as R;
        for (refusal, code) in [
            (R::Vendor(npc(G::CharacterAbsent)), 2),
            (R::Vendor(npc(G::CharacterDead)), 3),
            (R::Vendor(npc(G::NpcAbsent)), 3),
            (R::Vendor(npc(G::WrongService)), 3),
            (R::Vendor(npc(G::NpcDead)), 3),
            (R::Vendor(npc(G::OtherMap)), 3),
            (R::Vendor(npc(G::OutOfRange)), 3),
            (R::Vendor(npc(G::Unfriendly)), 3),
            (R::NoItemInSlot(40), 1),
            (R::MissingTemplate(1), 1),
            (R::Settlement("missing player".into()), 2),
            (R::Refused("item has no sell value".into()), 2),
        ] {
            assert_eq!(sell_result(&refusal).as_int(), code, "{refusal}");
        }
    }

    #[test]
    fn every_bank_slot_refusal_reports_its_smsg_buy_bank_slot_result() {
        use BankSlotRefusal as R;
        for (refusal, code) in [
            (R::AlreadyMaxed, 0),
            (R::CannotAfford { price: 1_000 }, 1),
            (R::Banker(npc(NpcGate::OutOfRange)), 2),
        ] {
            assert_eq!(bank_slot_result(&refusal).as_int(), code, "{refusal}");
        }
    }
}
