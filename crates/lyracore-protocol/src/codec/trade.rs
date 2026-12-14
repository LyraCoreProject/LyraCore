use lyracore_shared::item_property::client_enchantment_id;
use wow_world_messages::vanilla::{opcodes::ServerOpcodeMessage, SMSG_TRADE_STATUS};

pub fn build_trade_event(kind: u8, other_guid: u64, payload: &str) -> Option<ServerOpcodeMessage> {
    use lyracore_shared::trade::event_kind as kind;
    if kind == kind::OFFER_SELF || kind == kind::OFFER_PARTNER {
        // The misnamed self_player byte is 1 for the partner's offer and 0 for one's own.
        return trade_offer_extended(kind == kind::OFFER_PARTNER, payload)
            .map(|offer| ServerOpcodeMessage::SMSG_TRADE_STATUS_EXTENDED(Box::new(offer)));
    }
    if !payload.is_empty()
        && matches!(
            kind,
            kind::GOLD_FAIL_SELF | kind::INV_FULL_SELF | kind::INV_FULL_PARTNER
        )
    {
        return Some(notification(payload));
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
        kind::YOU_LOGOUT => Some(SMSG_TRADE_STATUS::YouLogout),
        kind::TARGET_LOGOUT => Some(SMSG_TRADE_STATUS::TargetLogout),
        kind::TRIAL_ACCOUNT => Some(SMSG_TRADE_STATUS::TrialAccount),
        kind::IGNORE_YOU => Some(SMSG_TRADE_STATUS::IgnoreYou),
        kind::TRADE_ACCEPT => Some(SMSG_TRADE_STATUS::TradeAccept),
        kind::BACK_TO_TRADE => Some(SMSG_TRADE_STATUS::BackToTrade),
        kind::TRADE_COMPLETE => Some(SMSG_TRADE_STATUS::TradeComplete),
        // Retryable errors leave the window open. The reducer sends BACK_TO_TRADE separately.
        kind::INV_FULL_SELF => return Some(notification("You do not have enough free slots.")),
        kind::INV_FULL_PARTNER => {
            return Some(notification(
                "Your trade partner does not have enough free slots.",
            ))
        }
        kind::GOLD_FAIL_SELF => return Some(notification("You do not have enough gold.")),
        kind::GOLD_FAIL_PARTNER => {
            return Some(notification(
                "Your trade partner does not have enough gold.",
            ))
        }
        _ => None,
    }?;
    Some(ServerOpcodeMessage::SMSG_TRADE_STATUS(Box::new(status)))
}

fn notification(text: &str) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_NOTIFICATION(Box::new(
        wow_world_messages::vanilla::SMSG_NOTIFICATION {
            notification: text.into(),
        },
    ))
}

fn trade_offer_extended(
    describes_partner: bool,
    payload: &str,
) -> Option<wow_world_messages::vanilla::SMSG_TRADE_STATUS_EXTENDED> {
    use wow_world_messages::vanilla::{TradeSlot, SMSG_TRADE_STATUS_EXTENDED};
    let (spell_on_lowest_slot, payload) = match payload.split_once('#') {
        Some((spell, offer)) => (spell.parse().ok()?, offer),
        None => (0, payload),
    };
    let (gold, views) = lyracore_shared::trade::decode_offer(payload)?;
    let mut trade_slots = std::array::from_fn(|i| TradeSlot {
        trade_slot_number: i as u8,
        ..TradeSlot::default()
    });
    for v in views {
        let slot = trade_slots.get_mut(v.trade_slot as usize)?;
        *slot = TradeSlot {
            spell_charges: v.spell_charges,
            lock_id: v.lock_id,
            item: v.entry,
            display_id: v.display_id,
            stack_count: v.stack_count,
            enchantment: client_enchantment_id(v.enchantment),
            item_random_properties_id: v.random_property_id,
            max_durability: v.max_durability,
            durability: v.durability,
            wrapped: v.wrapped,
            item_creator: wow_world_messages::Guid::new(v.creator_guid),
            gift_wrapper: wow_world_messages::Guid::new(v.gift_creator_guid),
            ..*slot
        };
    }
    Some(SMSG_TRADE_STATUS_EXTENDED {
        self_player: describes_partner,
        trade_slot_count1: 7,
        trade_slot_count2: 7,
        money_in_trade: wow_world_messages::vanilla::Gold::new(gold),
        spell_on_lowest_slot,
        trade_slots,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::trade::{encode_offer, event_kind, OfferSlot};

    #[test]
    fn a_trade_spell_is_visible_on_the_offer_before_acceptance() {
        let offer = trade_offer_extended(true, "7418#0|").unwrap();
        assert_eq!(offer.spell_on_lowest_slot, 7418);
        assert_eq!(
            trade_offer_extended(true, "0|")
                .unwrap()
                .spell_on_lowest_slot,
            0
        );
    }

    #[test]
    fn retryable_trade_failures_notify_without_closing_the_window() {
        for (kind, subject) in [
            (event_kind::GOLD_FAIL_SELF, "You do not have enough gold"),
            (
                event_kind::INV_FULL_SELF,
                "You do not have enough free slots",
            ),
            (
                event_kind::INV_FULL_PARTNER,
                "Your trade partner does not have enough free slots",
            ),
        ] {
            let Some(ServerOpcodeMessage::SMSG_NOTIFICATION(notice)) =
                build_trade_event(kind, 0, "")
            else {
                panic!("expected a notification for {kind}");
            };
            assert!(notice.notification.starts_with(subject));
        }
    }

    #[test]
    fn trade_slot_keeps_the_author_separate_from_the_wrapper() {
        let slot = |payload| trade_offer_extended(true, payload).unwrap().trade_slots[6];
        let signed = slot("0|6,1,2,1,0,0,0,0,1,9,0,0,4294967297");
        assert_eq!(signed.item_creator.guid(), 4294967297);
        assert_eq!(signed.gift_wrapper.guid(), 9);
        assert_eq!(slot("0|6,1,2,1,0,0,0,0,1,9,0,0").item_creator.guid(), 0);
    }

    #[test]
    fn retryable_trade_notifications_preserve_the_recipients_translation() {
        for kind in [
            event_kind::GOLD_FAIL_SELF,
            event_kind::INV_FULL_SELF,
            event_kind::INV_FULL_PARTNER,
        ] {
            let Some(ServerOpcodeMessage::SMSG_NOTIFICATION(message)) =
                build_trade_event(kind, 0, "Pas assez de place.")
            else {
                panic!()
            };
            assert_eq!(message.notification, "Pas assez de place.");
        }
    }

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
            creator_guid: 0,
            spell_charges: u32::MAX,
            lock_id: 42,
        };
        let payload = encode_offer(0, &[gift]);

        let Some(ServerOpcodeMessage::SMSG_TRADE_STATUS_EXTENDED(offer)) =
            build_trade_event(event_kind::OFFER_PARTNER, 0, &payload)
        else {
            panic!("an offer is sent as SMSG_TRADE_STATUS_EXTENDED");
        };

        for (i, slot) in offer.trade_slots.iter().enumerate() {
            assert_eq!(slot.trade_slot_number, i as u8);
            if i != 2 {
                assert_eq!(slot.item, 0);
            }
        }
        assert_eq!(offer.trade_slots[2].spell_charges, u32::MAX);
        assert_eq!(offer.trade_slots[2].lock_id, 42);
        assert!(offer.trade_slots[2].wrapped);
        assert_eq!(offer.trade_slots[2].gift_wrapper.guid(), 9);
        assert!(!offer.trade_slots[0].wrapped);
        assert_eq!(offer.trade_slots[0].gift_wrapper.guid(), 0);
    }
}
