use lyracore_shared::item_property::client_enchantment_id;
use wow_world_messages::vanilla::{opcodes::ServerOpcodeMessage, SMSG_TRADE_STATUS};

pub fn build_trade_event(kind: u8, other_guid: u64, payload: &str) -> Option<ServerOpcodeMessage> {
    use lyracore_shared::trade::event_kind as kind;
    if kind == kind::OFFER_PARTNER {
        return trade_offer_extended(payload)
            .map(|offer| ServerOpcodeMessage::SMSG_TRADE_STATUS_EXTENDED(Box::new(offer)));
    }
    let status = match kind {
        kind::BEGIN_TRADE => Some(SMSG_TRADE_STATUS::BeginTrade {
            unknown1: wow_world_messages::Guid::new(other_guid),
        }),
        kind::OPEN_WINDOW => Some(SMSG_TRADE_STATUS::OpenWindow),
        kind::TRADE_CANCELED => Some(SMSG_TRADE_STATUS::TradeCanceled),
        kind::BUSY => Some(SMSG_TRADE_STATUS::Busy),
        kind::NO_TARGET => Some(SMSG_TRADE_STATUS::NoTarget),
        kind::TARGET_TO_FAR => Some(SMSG_TRADE_STATUS::TargetToFar),
        kind::WRONG_FACTION => Some(SMSG_TRADE_STATUS::WrongFaction),
        kind::YOU_DEAD => Some(SMSG_TRADE_STATUS::YouDead),
        kind::TARGET_DEAD => Some(SMSG_TRADE_STATUS::TargetDead),
        kind::YOU_STUNNED => Some(SMSG_TRADE_STATUS::YouStunned),
        kind::TARGET_STUNNED => Some(SMSG_TRADE_STATUS::TargetStunned),
        kind::IGNORE_YOU => Some(SMSG_TRADE_STATUS::IgnoreYou),
        kind::TRADE_ACCEPT => Some(SMSG_TRADE_STATUS::TradeAccept),
        kind::BACK_TO_TRADE => Some(SMSG_TRADE_STATUS::BackToTrade),
        kind::TRADE_COMPLETE => Some(SMSG_TRADE_STATUS::TradeComplete),
        kind::INV_FULL_SELF => Some(SMSG_TRADE_STATUS::CloseWindow {
            inventory_result: wow_world_messages::vanilla::InventoryResult::InventoryFull,
            item_limit_category_id: 0,
            target_error: false,
        }),
        kind::INV_FULL_PARTNER => Some(SMSG_TRADE_STATUS::CloseWindow {
            inventory_result: wow_world_messages::vanilla::InventoryResult::InventoryFull,
            item_limit_category_id: 0,
            target_error: true,
        }),
        kind::GOLD_FAIL_SELF => Some(SMSG_TRADE_STATUS::CloseWindow {
            inventory_result: wow_world_messages::vanilla::InventoryResult::NotEnoughMoney,
            item_limit_category_id: 0,
            target_error: false,
        }),
        kind::GOLD_FAIL_PARTNER => Some(SMSG_TRADE_STATUS::CloseWindow {
            inventory_result: wow_world_messages::vanilla::InventoryResult::NotEnoughMoney,
            item_limit_category_id: 0,
            target_error: true,
        }),
        _ => None,
    }?;
    Some(ServerOpcodeMessage::SMSG_TRADE_STATUS(Box::new(status)))
}

fn trade_offer_extended(
    payload: &str,
) -> Option<wow_world_messages::vanilla::SMSG_TRADE_STATUS_EXTENDED> {
    use wow_world_messages::vanilla::{TradeSlot, SMSG_TRADE_STATUS_EXTENDED};
    let (gold, views) = lyracore_shared::trade::decode_offer(payload)?;
    // vmangos SendUpdateTrade numbers every slot, empty ones too.
    let mut trade_slots: [TradeSlot; 7] = std::array::from_fn(|slot| TradeSlot {
        trade_slot_number: slot as u8,
        ..TradeSlot::default()
    });
    for v in views {
        let slot = trade_slots.get_mut(v.trade_slot as usize)?;
        *slot = TradeSlot {
            trade_slot_number: v.trade_slot,
            item: v.entry,
            display_id: v.display_id,
            stack_count: v.stack_count,
            enchantment: client_enchantment_id(v.enchantment),
            item_random_properties_id: v.random_property_id,
            max_durability: v.max_durability,
            durability: v.durability,
            wrapped: v.wrapped,
            spell_charges: v.spell_charges,
            lock_id: v.lock_id,
            gift_wrapper: wow_world_messages::Guid::new(v.gift_creator_guid),
            ..TradeSlot::default()
        };
    }
    Some(SMSG_TRADE_STATUS_EXTENDED {
        // The misnamed self_player byte is 1 for the partner's offer.
        self_player: true,
        trade_slot_count1: 7,
        trade_slot_count2: 7,
        money_in_trade: wow_world_messages::vanilla::Gold::new(gold),
        spell_on_lowest_slot: 0,
        trade_slots,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::trade::{encode_offer, event_kind, OfferSlot};

    #[test]
    fn a_gifts_trade_slot_says_it_is_wrapped_and_names_its_wrapper() {
        let gift = OfferSlot {
            trade_slot: 2,
            entry: 5043,
            display_id: 1,
            stack_count: 1,
            enchantment: 0,
            durability: 0,
            max_durability: 0,
            random_property_id: 0,
            wrapped: true,
            gift_creator_guid: 9,
            spell_charges: u32::MAX,
            lock_id: 42,
        };
        let payload = encode_offer(0, &[gift]);

        let Some(ServerOpcodeMessage::SMSG_TRADE_STATUS_EXTENDED(offer)) =
            build_trade_event(event_kind::OFFER_PARTNER, 0, &payload)
        else {
            panic!("an offer is sent as SMSG_TRADE_STATUS_EXTENDED");
        };

        assert!(offer.trade_slots[2].wrapped);
        assert_eq!(offer.trade_slots[2].spell_charges, u32::MAX);
        assert_eq!(offer.trade_slots[2].lock_id, 42);
        assert_eq!(offer.trade_slots[2].gift_wrapper.guid(), 9);
        assert!(!offer.trade_slots[0].wrapped);
        assert_eq!(offer.trade_slots[0].gift_wrapper.guid(), 0);
    }
}
