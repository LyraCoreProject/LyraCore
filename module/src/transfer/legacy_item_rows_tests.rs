use std::cell::Cell;

use super::*;
use crate::transfer::{decode_rows, encode_rows, import_rows_via, RowIo, TransportArm};

fn entry<R: SpacetimeType + spacetimedb::sats::Serialize>(table: &str, rows: Vec<R>) -> TableRows {
    TableRows {
        table: table.to_owned(),
        rows: encode_rows(rows).expect("fixture rows serialize"),
    }
}

fn arrive<R>(entry: TableRows) -> Vec<R>
where
    R: SpacetimeType + for<'de> spacetimedb::sats::Deserialize<'de>,
{
    let payload = prepare(&[entry]).unwrap();
    let mut outcome = Ok(());
    let rows = decode_rows(&payload[0].rows, &mut outcome);
    outcome.unwrap();
    rows
}

#[test]
fn legacy_item_rows_keep_every_value_and_arrive_plain() {
    let rows = (1..=2)
        .map(|id| LegacyItemInstance {
            guid: id,
            entry: 509_0000 + id as u32,
            owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
            owner_guid: 73,
            slot: 22 + id as u8,
            stack_count: id as u32,
            durability: 51,
            created_at: Timestamp::from_micros_since_unix_epoch(1234),
            enchant_id: 7745,
            soulbound: id == 1,
        })
        .collect();
    let arrived: Vec<ItemInstance> = arrive(entry("game_item_instance", rows));
    assert_eq!(arrived.len(), 2);
    for (index, row) in arrived.iter().enumerate() {
        let id = index as u64 + 1;
        assert_eq!(row.guid, id);
        assert_eq!(row.entry, 509_0000 + id as u32);
        assert_eq!(row.owner_identity, Identity::ZERO);
        assert_eq!(row.owner_guid, 73);
        assert_eq!(row.slot, 22 + id as u8);
        assert_eq!(row.stack_count, id as u32);
        assert_eq!(row.durability, 51);
        assert_eq!(
            row.created_at,
            Timestamp::from_micros_since_unix_epoch(1234)
        );
        assert_eq!(row.enchant_id, 7745);
        assert_eq!(row.soulbound, id == 1);
        assert_eq!(row.random_property_id, 0);
        assert_eq!(row.item_text_id, 0);
    }
}

#[test]
fn an_item_escrowed_before_item_text_arrives_with_no_text_id() {
    let rows = vec![RandomPropertyItemInstance {
        guid: 1,
        entry: 509_0001,
        owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
        owner_guid: 73,
        slot: 23,
        stack_count: 1,
        durability: 51,
        created_at: Timestamp::from_micros_since_unix_epoch(1234),
        enchant_id: 7745,
        soulbound: true,
        random_property_id: 1182,
    }];
    let arrived: Vec<ItemInstance> = arrive(entry("game_item_instance@random-property-1", rows));
    let row = &arrived[0];
    assert_eq!(row.guid, 1);
    assert_eq!(
        row.random_property_id, 1182,
        "Random Property must still arrive"
    );
    assert_eq!(
        row.item_text_id, 0,
        "a row escrowed before item text has none to carry"
    );
}

#[test]
fn legacy_buyback_rows_keep_value_order_and_binding() {
    let rows = vec![
        LegacyBuybackEntry {
            id: 1,
            player_guid: 73,
            item_entry: 509_0001,
            stack_count: 3,
            price: 192,
            soulbound: true,
        },
        LegacyBuybackEntry {
            id: 2,
            player_guid: 73,
            item_entry: 509_0002,
            stack_count: 1,
            price: 42,
            soulbound: false,
        },
    ];
    let arrived: Vec<BuybackEntry> = arrive(entry("game_character_buyback", rows));
    let values: Vec<_> = arrived
        .iter()
        .map(|row| {
            (
                row.id,
                row.player_guid,
                row.item_entry,
                row.stack_count,
                row.price,
                row.soulbound,
                row.random_property_id,
            )
        })
        .collect();
    assert_eq!(
        values,
        [
            (1, 73, 509_0001, 3, 192, true, 0),
            (2, 73, 509_0002, 1, 42, false, 0)
        ]
    );
}

#[test]
fn legacy_mail_decodes_multiple_variable_length_rows_without_guessing() {
    let rows = [(1, "", "First body"), (2, "Second subject", "")]
        .into_iter()
        .map(|(id, subject, body)| LegacyMail {
            id,
            recipient_guid: 73,
            sender_guid: 91,
            subject: subject.to_owned(),
            body: body.to_owned(),
            item_entry: 509_0001,
            item_stack_count: 3,
            item_durability: 51,
            item_enchant_id: 7748,
            item_soulbound: false,
            money: 173,
            cod: 12,
            was_read: id == 1,
            created_at: Timestamp::from_micros_since_unix_epoch(1234),
        })
        .collect();
    let arrived: Vec<Mail> = arrive(entry("game_mail", rows));
    assert_eq!(arrived.len(), 2);
    assert_eq!(
        (&*arrived[0].subject, &*arrived[0].body),
        ("", "First body")
    );
    assert_eq!(
        (&*arrived[1].subject, &*arrived[1].body),
        ("Second subject", "")
    );
    for (index, row) in arrived.iter().enumerate() {
        assert_eq!(row.id, index as u64 + 1);
        assert_eq!(row.recipient_guid, 73);
        assert_eq!(row.sender_guid, 91);
        assert_eq!(row.item_entry, 509_0001);
        assert_eq!(row.item_stack_count, 3);
        assert_eq!(row.item_durability, 51);
        assert_eq!(row.item_enchant_id, 7748);
        assert!(!row.item_soulbound);
        assert_eq!(row.money, 173);
        assert_eq!(row.cod, 12);
        assert_eq!(row.was_read, index == 0);
        assert_eq!(
            row.created_at,
            Timestamp::from_micros_since_unix_epoch(1234)
        );
        assert_eq!(row.random_property_id, 0);
    }
}

#[test]
fn mail_escrowed_before_the_mail_header_arrives_as_a_delivered_character_mail() {
    let rows = vec![RandomPropertyMail {
        id: 1,
        recipient_guid: 73,
        sender_guid: 91,
        subject: "Your sword".to_owned(),
        body: "left it at the inn".to_owned(),
        item_entry: 509_0001,
        item_stack_count: 1,
        item_durability: 51,
        item_enchant_id: 7748,
        item_soulbound: false,
        money: 173,
        cod: 12,
        was_read: true,
        created_at: Timestamp::from_micros_since_unix_epoch(1234),
        random_property_id: 1182,
    }];
    let arrived: Vec<Mail> = arrive(entry("game_mail@random-property-1", rows));
    let row = &arrived[0];
    assert_eq!(
        (
            row.recipient_guid,
            row.sender_guid,
            &*row.subject,
            &*row.body
        ),
        (73, 91, "Your sword", "left it at the inn")
    );
    assert_eq!(
        (row.item_entry, row.random_property_id, row.money, row.cod),
        (509_0001, 1182, 173, 12)
    );
    assert!(row.was_read);
    assert_eq!(
        (
            row.sender_kind,
            row.sender_entry,
            row.check_flags,
            row.mail_template_id,
            row.deliver_micros
        ),
        (0, 0, 0, 0, 0),
        "a Character mail with no stored flags, visible since creation"
    );
    assert_eq!(row.item_text_id, 0);
}

#[test]
fn mail_escrowed_with_the_mail_header_keeps_it_and_carries_no_letter_text() {
    let rows = vec![MailHeaderMail {
        id: 1,
        recipient_guid: 73,
        sender_guid: 0,
        subject: "5090001:0:1".to_owned(),
        body: String::new(),
        item_entry: 509_0001,
        item_stack_count: 1,
        item_durability: 51,
        item_enchant_id: 0,
        item_soulbound: false,
        money: 0,
        cod: 0,
        was_read: false,
        created_at: Timestamp::from_micros_since_unix_epoch(1234),
        random_property_id: 0,
        sender_kind: 2,
        sender_entry: 7,
        check_flags: 0x04,
        mail_template_id: 0,
        deliver_micros: 5678,
    }];
    let arrived: Vec<Mail> = arrive(entry("game_mail@mail-header-1", rows));
    let row = &arrived[0];
    assert_eq!(
        (
            row.sender_kind,
            row.sender_entry,
            row.check_flags,
            row.deliver_micros,
            &*row.subject
        ),
        (2, 7, 0x04, 5678, "5090001:0:1")
    );
    assert_eq!(row.item_text_id, 0);
}

#[test]
fn a_mail_escrow_that_travelled_untagged_arrives_with_no_letter_text() {
    let rows = vec![RewardHeaderMailEscrow {
        escrow_id: 41,
        sender_guid: 73,
        recipient_guid: 73,
        subject: String::new(),
        body: "Take this, $n.".to_owned(),
        money: 1_000_000,
        postage: 0,
        created_micros: 1234,
        delivered: false,
        payout: false,
        mail_id: 0,
        item_entry: 509_0001,
        item_stack_count: 1,
        item_durability: 51,
        item_enchant_id: 0,
        item_soulbound: false,
        cod: 0,
        random_property_id: 0,
        delivery_delay_secs: 129_600,
        sender_kind: 3,
        sender_entry: 11811,
        mail_template_id: 88,
    }];
    let arrived: Vec<MailEscrow> = arrive(entry("game_mail_escrow", rows));
    let row = &arrived[0];
    assert_eq!(
        (
            row.escrow_id,
            row.money,
            row.delivery_delay_secs,
            row.sender_kind,
            row.sender_entry,
            row.mail_template_id,
            &*row.body
        ),
        (41, 1_000_000, 129_600, 3, 11811, 88, "Take this, $n.")
    );
    assert_eq!(row.item_text_id, 0);
}

fn field_names<T: SpacetimeType>() -> Vec<String> {
    use spacetimedb::sats::{typespace::TypespaceBuilder, AlgebraicType};
    struct Inline;
    impl TypespaceBuilder for Inline {
        fn add(
            &mut self,
            _: std::any::TypeId,
            _: Option<&'static str>,
            make_ty: impl FnOnce(&mut Self) -> AlgebraicType,
        ) -> AlgebraicType {
            make_ty(self)
        }
    }
    match T::make_type(&mut Inline) {
        AlgebraicType::Product(row) => row
            .elements
            .iter()
            .map(|e| e.name().map(|n| n.to_string()).unwrap_or_default())
            .collect(),
        other => panic!("a table row encodes as a product, got {other:?}"),
    }
}

#[test]
fn game_mail_has_the_shape_its_transfer_tag_names() {
    let tag = FORMATS
        .iter()
        .find(|(table, _)| *table == "game_mail")
        .map(|(_, tag)| *tag);
    assert_eq!(
        (tag, field_names::<Mail>()),
        (
            Some("game_mail@letter-text-1"),
            [
                "id",
                "recipient_guid",
                "sender_guid",
                "subject",
                "body",
                "item_entry",
                "item_stack_count",
                "item_durability",
                "item_enchant_id",
                "item_soulbound",
                "money",
                "cod",
                "was_read",
                "created_at",
                "random_property_id",
                "sender_kind",
                "sender_entry",
                "check_flags",
                "mail_template_id",
                "deliver_micros",
                "item_text_id",
            ]
            .map(String::from)
            .to_vec()
        ),
        "game_mail changed shape; add a FORMATS tag that decodes the old shape, then update this pin"
    );
    let previous = field_names::<MailHeaderMail>();
    assert_eq!(
        previous[..],
        field_names::<Mail>()[..previous.len()],
        "the previous shape must be a prefix of the current one, since columns are END-appended"
    );
}

#[test]
fn game_mail_escrow_has_the_shape_its_transfer_tag_names() {
    let tag = FORMATS
        .iter()
        .find(|(table, _)| *table == "game_mail_escrow")
        .map(|(_, tag)| *tag);
    assert_eq!(
        (tag, field_names::<MailEscrow>()),
        (
            Some("game_mail_escrow@letter-text-1"),
            [
                "escrow_id",
                "sender_guid",
                "recipient_guid",
                "subject",
                "body",
                "money",
                "postage",
                "created_micros",
                "delivered",
                "payout",
                "mail_id",
                "item_entry",
                "item_stack_count",
                "item_durability",
                "item_enchant_id",
                "item_soulbound",
                "cod",
                "random_property_id",
                "delivery_delay_secs",
                "sender_kind",
                "sender_entry",
                "mail_template_id",
                "item_text_id",
            ]
            .map(String::from)
            .to_vec()
        ),
        "game_mail_escrow changed shape; add a FORMATS tag that decodes the old shape, then update this pin"
    );
    let previous = field_names::<RewardHeaderMailEscrow>();
    assert_eq!(
        previous[..],
        field_names::<MailEscrow>()[..previous.len()],
        "the previous shape must be a prefix of the current one, since columns are END-appended"
    );
}

#[test]
fn game_auction_hold_has_the_shape_its_transfer_tag_names() {
    let tag = FORMATS
        .iter()
        .find(|(table, _)| *table == "game_auction_hold")
        .map(|(_, tag)| *tag);
    assert_eq!(
        (tag, field_names::<crate::auction::AuctionHold>()),
        (
            Some("game_auction_hold@letter-text-1"),
            [
                "operation_id",
                "seller_guid",
                "item_guid",
                "item_entry",
                "item_stack_count",
                "item_durability",
                "item_enchant_id",
                "item_soulbound",
                "start_bid",
                "buyout",
                "duration_minutes",
                "deposit",
                "created_micros",
                "expires_micros",
                "house",
                "deposit_rate",
                "consignment_rate",
                "random_property_id",
                "item_text_id",
            ]
            .map(String::from)
            .to_vec()
        ),
        "game_auction_hold changed shape; add a FORMATS tag that decodes the old shape, then update this pin"
    );
}

#[test]
fn game_item_instance_has_the_shape_its_transfer_tag_names() {
    let tag = FORMATS
        .iter()
        .find(|(table, _)| *table == "game_item_instance")
        .map(|(_, tag)| *tag);
    assert_eq!(
        (tag, field_names::<ItemInstance>()),
        (
            Some("game_item_instance@bank-position-1"),
            [
                "guid",
                "entry",
                "owner_identity",
                "owner_guid",
                "slot",
                "stack_count",
                "durability",
                "created_at",
                "enchant_id",
                "soulbound",
                "random_property_id",
                "item_text_id",
                "bank_position",
            ]
            .map(String::from)
            .to_vec()
        ),
        "game_item_instance changed shape; add a FORMATS tag that decodes the old shape, then update this pin"
    );
    let previous = field_names::<crate::items::StoredItem>();
    assert_eq!(
        previous[..],
        field_names::<ItemInstance>()[..previous.len()],
        "the previous shape must be a prefix of the current one, since columns are END-appended"
    );
}

#[test]
fn game_aura_has_the_shape_its_transfer_tag_names() {
    let mut current = field_names::<crate::spell::tables::LegacyAura>();
    current.push("modifier_mask_high".to_owned());
    assert_eq!(field_names::<crate::Aura>(), current);
    let mut payload = [TableRows {
        table: "game_aura".to_owned(),
        rows: Vec::new(),
    }];
    mark_current(&mut payload);
    assert_eq!(payload[0].table, "game_aura@modifier-mask-1");
    assert_eq!(prepare(&payload).unwrap()[0].table, "game_aura");
}

#[test]
fn game_hunter_pet_has_the_shape_its_transfer_tag_names() {
    let tag = FORMATS
        .iter()
        .find(|(table, _)| *table == "game_hunter_pet")
        .map(|(_, tag)| *tag);
    let mut presence = field_names::<LegacyHunterPet>();
    presence.extend(["presence", "display_id", "saved_health", "saved_power"].map(String::from));
    assert_eq!(field_names::<PresenceHunterPet>(), presence);
    let mut current = presence;
    current.push("stable_slot".to_owned());
    assert_eq!(field_names::<StableHunterPet>(), current);
    current.push("tame_spell".to_owned());
    assert_eq!(
        (tag, field_names::<HunterPet>()),
        (Some("game_hunter_pet@tame-spell-1"), current),
        "game_hunter_pet changed shape; add a FORMATS tag that decodes the old shape, then update this pin"
    );
}

#[test]
fn a_hunter_pet_that_travelled_before_stables_arrives_as_the_current_pet() {
    let at = Timestamp::from_micros_since_unix_epoch(1234);
    let arrived: Vec<HunterPet> = arrive(entry(
        "game_hunter_pet@presence-1",
        vec![PresenceHunterPet {
            pet_id: 73,
            owner_guid: 73,
            creature_entry: 51008,
            creature_family: 5,
            name: "Fang".to_owned(),
            rename_allowed: false,
            level: 12,
            pet_xp: 40,
            loyalty_level: 3,
            loyalty_progress: 900,
            happiness: 700_000,
            created_at: at,
            care_updated_at: at,
            loyalty_updated_at: at,
            name_timestamp: 99,
            presence: 2,
            display_id: 903,
            saved_health: 0,
            saved_power: 0,
        }],
    ));
    let row = &arrived[0];
    assert_eq!(
        (row.pet_id, &*row.name, row.presence, row.display_id),
        (73, "Fang", 2, 903)
    );
    assert_eq!(row.stable_slot, crate::creatures::hunter_pet::CURRENT_PET);
}

#[test]
fn a_hunter_pet_that_travelled_before_tame_spells_keeps_its_stable_slot() {
    let at = Timestamp::from_micros_since_unix_epoch(1234);
    let arrived: Vec<HunterPet> = arrive(entry(
        "game_hunter_pet@stable-slot-1",
        vec![StableHunterPet {
            pet_id: 73,
            owner_guid: 73,
            creature_entry: 51008,
            creature_family: 5,
            name: "Fang".to_owned(),
            rename_allowed: false,
            level: 12,
            pet_xp: 40,
            loyalty_level: 3,
            loyalty_progress: 900,
            happiness: 700_000,
            created_at: at,
            care_updated_at: at,
            loyalty_updated_at: at,
            name_timestamp: 99,
            presence: 2,
            display_id: 903,
            saved_health: 0,
            saved_power: 0,
            stable_slot: 2,
        }],
    ));
    let row = &arrived[0];
    assert_eq!(
        (row.pet_id, &*row.name, row.presence, row.display_id),
        (73, "Fang", 2, 903)
    );
    assert_eq!((row.stable_slot, row.tame_spell), (2, 0));
}

#[test]
fn a_hunter_pet_that_travelled_before_presence_arrives_dismissed_with_its_identity() {
    let at = Timestamp::from_micros_since_unix_epoch(1234);
    let arrived: Vec<HunterPet> = arrive(entry(
        "game_hunter_pet",
        vec![LegacyHunterPet {
            pet_id: 73,
            owner_guid: 73,
            creature_entry: 51008,
            creature_family: 5,
            name: "Fang".to_owned(),
            rename_allowed: false,
            level: 12,
            pet_xp: 40,
            loyalty_level: 3,
            loyalty_progress: 900,
            happiness: 700_000,
            created_at: at,
            care_updated_at: at,
            loyalty_updated_at: at,
            name_timestamp: 99,
        }],
    ));
    let row = &arrived[0];
    assert_eq!(
        (
            row.pet_id,
            &*row.name,
            row.level,
            row.loyalty_level,
            row.happiness,
            row.name_timestamp
        ),
        (73, "Fang", 12, 3, 700_000, 99)
    );
    assert_eq!(
        (
            row.presence,
            row.display_id,
            row.saved_health,
            row.saved_power,
            row.stable_slot
        ),
        (0, 0, 0, 0, 0)
    );
}

#[test]
fn current_item_formats_preserve_the_exact_encoded_values() {
    for (table, _) in FORMATS {
        let mut payload = vec![TableRows {
            table: (*table).to_owned(),
            rows: vec![1, 2, 3, 4],
        }];
        let original = payload.clone();
        mark_current(&mut payload);
        assert_ne!(payload[0].table, *table);
        assert_eq!(prepare(&payload).unwrap(), original);
    }
    let mut payload = vec![entry(
        "game_character_buyback",
        vec![BuybackEntry {
            id: 1,
            player_guid: 73,
            item_entry: 509_0001,
            stack_count: 1,
            price: 192,
            soulbound: true,
            random_property_id: 1182,
        }],
    )];
    mark_current(&mut payload);
    let arrived: Vec<BuybackEntry> = arrive(payload.remove(0));
    assert_eq!(arrived[0].random_property_id, 1182);
}

fn count_import(ctx: &Cell<usize>, _: u64, _: &mut RowIo<'_>) {
    ctx.set(ctx.get() + 1);
}

#[test]
fn the_previous_import_contract_refuses_new_formats_before_applying_rows() {
    let applied = Cell::new(0);
    let arms: &[TransportArm<'_, Cell<usize>>] = &[("game_item_instance", count_import)];
    let mut payload = vec![TableRows {
        table: "game_item_instance".to_owned(),
        rows: Vec::new(),
    }];
    mark_current(&mut payload);
    let error = import_rows_via(&applied, 73, &payload, arms).unwrap_err();
    assert!(error.contains("game_item_instance"));
    assert_eq!(applied.get(), 0);
}

#[test]
fn malformed_legacy_rows_and_duplicate_format_aliases_are_refused() {
    let malformed = TableRows {
        table: "game_mail".to_owned(),
        rows: vec![1],
    };
    assert!(prepare(&[malformed])
        .unwrap_err()
        .contains("legacy item rows"));
    let old = TableRows {
        table: "game_item_instance".to_owned(),
        rows: Vec::new(),
    };
    let mut new = vec![old.clone()];
    mark_current(&mut new);
    assert!(prepare(&[old, new.remove(0)])
        .unwrap_err()
        .contains("repeats table"));
    let repeated = TableRows {
        table: "game_aura".to_owned(),
        rows: Vec::new(),
    };
    assert!(prepare(&[repeated.clone(), repeated])
        .unwrap_err()
        .contains("repeats table"));
}

#[test]
fn neither_row_format_accepts_an_unconsumed_suffix() {
    let mut bytes = encode_rows(Vec::<LegacyMail>::new()).expect("an empty table serializes");
    bytes.extend_from_slice(&[1, 2, 3, 4]);
    let entry = TableRows {
        table: "game_mail".to_owned(),
        rows: bytes.clone(),
    };
    assert!(prepare(&[entry]).unwrap_err().contains("trailing bytes"));
    let mut outcome = Ok(());
    let rows = decode_rows::<Mail>(&bytes, &mut outcome);
    assert!(rows.is_empty());
    assert!(outcome.unwrap_err().contains("trailing bytes"));
}

#[test]
fn unrelated_and_empty_legacy_tables_keep_their_payloads() {
    let payload = vec![
        TableRows {
            table: "game_player_action".to_owned(),
            rows: vec![9, 1, 7],
        },
        TableRows {
            table: "game_mail".to_owned(),
            rows: Vec::new(),
        },
    ];
    assert_eq!(prepare(&payload).unwrap(), payload);
}

#[test]
fn pre_bank_transfer_preserves_text_and_the_old_flat_address() {
    let old = crate::items::StoredItem {
        guid: 1,
        entry: 25,
        owner_identity: Identity::ZERO,
        owner_guid: 73,
        slot: 69,
        stack_count: 1,
        durability: 51,
        created_at: Timestamp::UNIX_EPOCH,
        enchant_id: 0,
        soulbound: true,
        random_property_id: 0,
        item_text_id: 123,
    };
    let mut rows: Vec<ItemInstance> = arrive(entry("game_item_instance@item-text-1", vec![old]));
    assert_eq!(rows[0].item_text_id, 123);
    assert_eq!(rows[0].address().container(), Some((19, 32)));
    rows[0].slot = 68;
    rows[0].bank_position = 36;
    let mut payload = [entry("game_item_instance", rows)];
    mark_current(&mut payload);
    let [current] = payload;
    let rows: Vec<ItemInstance> = arrive(current);
    assert_eq!(rows[0].address().container(), Some((68, 35)));
}

#[test]
fn raid_lockouts_preserve_the_host_and_legacy_rows_use_the_default_owner() {
    use crate::raid_lockout::RaidLockout;
    let mut expected = field_names::<LegacyRaidLockout>();
    expected.push("world".into());
    assert_eq!(field_names::<RaidLockout>(), expected);
    let old = LegacyRaidLockout {
        id: 3,
        character_guid: 71,
        map_id: 533,
        instance_id: 42,
        reset_at_micros: 123456,
    };
    let mut rows: Vec<RaidLockout> = arrive(entry("game_raid_lockout", vec![old]));
    assert_eq!(rows[0].world, None);
    assert_eq!((rows[0].map_id, rows[0].instance_id), (533, 42));
    rows[0].world = Some(Identity::ZERO);
    let mut payload = [entry("game_raid_lockout", rows)];
    mark_current(&mut payload);
    assert_eq!(payload[0].table, "game_raid_lockout@host-1");
    let [tagged] = payload;
    let current: Vec<RaidLockout> = arrive(tagged);
    assert_eq!(current[0].world, Some(Identity::ZERO));
    assert_eq!(
        (current[0].character_guid, current[0].reset_at_micros),
        (71, 123456)
    );
}

#[test]
fn escrowed_player_spell_gains_the_default_inactive() {
    let row = LegacyPlayerSpell {
        id: 1,
        character_guid: 2,
        retired_identity: Identity::from_byte_array([3; 32]),
        spell_id: 4,
    };
    let rows: Vec<PlayerSpell> = arrive(entry("game_player_spell", vec![row]));
    let row = &rows[0];
    assert_eq!(row.id, 1);
    assert_eq!(row.character_guid, 2);
    assert_eq!(row.owner_identity, crate::tables::RETIRED_OWNER_IDENTITY);
    assert_eq!(row.spell_id, 4);
    assert!(!row.inactive);
}

#[test]
fn escrowed_spell_cd_gains_the_default_item_id() {
    let row = LegacySpellCd {
        id: 1,
        caster_guid: 2,
        spell_id: 3,
        ready_at: Timestamp::from_micros_since_unix_epoch(123),
        category: 5,
        category_ready_micros: 6,
    };
    let rows: Vec<SpellCd> = arrive(entry("game_spell_cd", vec![row]));
    let row = &rows[0];
    assert_eq!(row.id, 1);
    assert_eq!(row.caster_guid, 2);
    assert_eq!(row.spell_id, 3);
    assert_eq!(row.ready_at, Timestamp::from_micros_since_unix_epoch(123));
    assert_eq!(row.category, 5);
    assert_eq!(row.category_ready_micros, 6);
    assert_eq!(row.held_spell_ready_micros, 0);
    assert_eq!(row.item_id, 0);
}

#[test]
fn escrowed_loot_money_gains_the_default_disenchant() {
    let row = LegacyLootMoney {
        source_guid: 1,
        owner_guid: 2,
        money: 3,
    };
    let rows: Vec<LootMoney> = arrive(entry("game_loot_money", vec![row]));
    let row = &rows[0];
    assert_eq!(row.source_guid, 1);
    assert_eq!(row.owner_guid, 2);
    assert_eq!(row.money, 3);
    assert!(!row.disenchant);
}

#[test]
fn escrowed_pvp_countdown_pause_gains_the_default_in_enforced_zone() {
    let row = LegacyPvpCountdownPause {
        character_guid: 1,
        remaining_ms: 2,
    };
    let rows: Vec<PvpCountdownPause> = arrive(entry("game_pvp_countdown_pause", vec![row]));
    let row = &rows[0];
    assert_eq!(row.character_guid, 1);
    assert_eq!(row.remaining_ms, 2);
    assert!(!row.in_enforced_zone);
}
