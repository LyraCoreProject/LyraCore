use super::*;
use crate::codec::mail::{build_mail_list, MailView};
use crate::codec::test_fixtures::{proficiency, sent, SentUpdate};
use crate::codec::values::build_inv_slot_values;
use wow_world_messages::vanilla::opcodes::ServerOpcodeMessage;
use wow_world_messages::vanilla::{
    AllowedClass, AllowedRace, BagFamily, Bonding, Faction, InventoryType, ItemClassAndSubClass,
    ItemFlag, ItemQuality, Level, ServerMessage, SheatheType, Skill, SpellTriggerType,
};

fn framed(message: ServerOpcodeMessage) -> Vec<u8> {
    let mut wire = Vec::new();
    message.write_unencrypted_server(&mut wire).unwrap();
    wire
}

#[test]
fn sell_refusal_is_a_seventeen_byte_body_under_its_size_header() {
    let reply = build_sell_item_refusal(
        0xF130_0000_0000_0001,
        0x4000_0000_0000_0007,
        SellItemResult::CantSellItem,
    );
    assert_eq!(
        framed(ServerOpcodeMessage::SMSG_SELL_ITEM(Box::new(reply))),
        [
            0x00, 0x13, 0xA1, 0x01, // size 19 (big endian), opcode 0x01A1
            0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x30, 0xF1, // vendor guid
            0x07, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x40, // item guid
            0x02, // CantSellItem
        ]
    );
}

#[test]
fn a_not_in_combat_refusal_sends_equip_err_not_in_combat() {
    let reply = build_inventory_refusal(ItemRefusal::NotInCombat, 0x4000_0000_0000_0007, 0);
    assert_eq!(
        framed(ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(
            Box::new(reply)
        )),
        [
            0x00, 0x14, 0x12, 0x01, // size 20 (big endian), opcode 0x0112
            0x3C, // EQUIP_ERR_NOT_IN_COMBAT
            0x07, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x40, // item guid
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // no second item
            0x00, // bag type subclass
        ]
    );
}

#[test]
fn a_level_refusal_sends_equip_err_cant_equip_level_i_with_the_required_level() {
    let reply = build_inventory_refusal(ItemRefusal::CantEquipLevel(20), 0x4000_0000_0000_0007, 0);
    assert_eq!(
        framed(ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(
            Box::new(reply)
        )),
        [
            0x00, 0x18, 0x12, 0x01, // size 24 (big endian), opcode 0x0112
            0x01, // EQUIP_ERR_CANT_EQUIP_LEVEL_I
            0x14, 0x00, 0x00, 0x00, // required level 20
            0x07, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x40, // item guid
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // no second item
            0x00, // bag type subclass
        ]
    );
}

#[test]
fn a_cant_carry_more_refusal_sends_equip_err_cant_carry_more_of_this() {
    let reply = build_inventory_refusal(ItemRefusal::CantCarryMore, 0x4000_0000_0000_0007, 0);
    assert_eq!(
        framed(ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(
            Box::new(reply)
        )),
        [
            0x00, 0x14, 0x12, 0x01, // size 20 (big endian), opcode 0x0112
            0x11, // EQUIP_ERR_CANT_CARRY_MORE_OF_THIS
            0x07, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x40, // item guid
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // no second item
            0x00, // bag type subclass
        ]
    );
}

#[test]
fn item_name_response_is_the_entry_then_a_terminated_name() {
    let reply = build_item_name_query_response(25, "Axe".into());
    assert_eq!(
        framed(ServerOpcodeMessage::SMSG_ITEM_NAME_QUERY_RESPONSE(
            Box::new(reply)
        )),
        [
            0x00, 0x0A, 0xC5, 0x02, // size 10, opcode 0x02C5
            0x19, 0x00, 0x00, 0x00, // item entry 25
            b'A', b'x', b'e', 0x00,
        ]
    );
}

#[test]
fn read_item_failure_repeats_the_guid_after_the_reason() {
    let (opcode, body) = build_read_item_failed_raw(0x4000_0000_0000_0009);
    assert_eq!(opcode, 0x00AF);
    assert_eq!(
        body,
        [9, 0, 0, 0, 0, 0, 0, 0x40, 0, 9, 0, 0, 0, 0, 0, 0, 0x40]
    );
}

#[test]
fn hearthstone_query_names_the_client_use_spell() {
    let template = ItemTemplateView {
        entry: 6948,
        class: 15,
        spellid_1: 8690,
        spelltrigger_1: 0,
        ..Default::default()
    };
    let reply = build_item_query_response(6948, Some(&template));
    let message = ServerOpcodeMessage::SMSG_ITEM_QUERY_SINGLE_RESPONSE(Box::new(reply));
    let mut wire = Vec::new();
    message.write_unencrypted_server(&mut wire).unwrap();
    let ServerOpcodeMessage::SMSG_ITEM_QUERY_SINGLE_RESPONSE(reply) =
        ServerOpcodeMessage::read_unencrypted(&mut wire.as_slice()).unwrap()
    else {
        panic!("expected item query response");
    };
    let spell = reply.found.unwrap().spells[0];
    assert_eq!(spell.spell, 8690);
    assert_eq!(spell.spell_trigger, SpellTriggerType::OnUse);
}

fn charter(enchantment: u32) -> ItemInstanceView {
    ItemInstanceView {
        guid: 0x4000_0000_0000_0101,
        entry: lyracore_shared::guild::GUILD_CHARTER_ENTRY,
        owner_guid: 1,
        slot: 23,
        stack_count: 1,
        enchantment,
        ..ItemInstanceView::default()
    }
}

fn item_create(inst: &ItemInstanceView) -> SentUpdate {
    sent(&build_item_create_object(inst).packet())
}

#[test]
fn a_charter_create_carries_its_petition_id_in_the_first_enchantment_word() {
    assert_eq!(
        item_create(&charter(42)).field(idx::ITEM_ENCHANTMENT),
        Some(42)
    );
}

#[test]
fn a_permanent_enchant_create_carries_the_client_enchantment_id_in_word_22() {
    let bracer = ItemInstanceView {
        entry: 25,
        slot: 8,
        enchantment: 823,
        ..charter(0)
    };
    assert_eq!(item_create(&bracer).field(idx::ITEM_ENCHANTMENT), Some(823));
}

#[test]
fn an_item_without_an_enchantment_leaves_the_word_unwritten() {
    assert_eq!(item_create(&charter(0)).field(idx::ITEM_ENCHANTMENT), None);
}

#[test]
fn a_second_charter_answers_cant_carry_more_of_this() {
    let message = ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(Box::new(
        build_cant_carry_more_of_this(),
    ));
    let mut wire = Vec::new();
    message.write_unencrypted_server(&mut wire).unwrap();
    let mut expected = vec![0x11];
    expected.extend_from_slice(&[0; 16]);
    expected.push(0);
    assert_eq!(u16::from_le_bytes([wire[2], wire[3]]), 0x0112);
    assert_eq!(&wire[4..], expected.as_slice());
}

#[test]
fn the_petition_values_update_sets_only_word_twenty_two_of_the_charter() {
    let (opcode, body) = build_charter_petition_values(0x4000_0000_0000_0101, 42);
    assert_eq!(opcode, 0x00A9);
    let updates = crate::codec::values_mask::parse_values_updates(&body);
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].guid, 0x4000_0000_0000_0101);
    assert_eq!(updates[0].fields, vec![(22, 42)]);
}

fn suffix_item(random_property_enchant_ids: [u32; 3]) -> ItemInstanceView {
    ItemInstanceView {
        guid: 0x4000_0000_0000_0102,
        entry: 25,
        owner_guid: 1,
        slot: 23,
        stack_count: 1,
        random_property_id: 22,
        random_property_enchant_ids,
        ..ItemInstanceView::default()
    }
}

fn enchantment_slot_fields(inst: &ItemInstanceView) -> Vec<(u16, u32)> {
    let (opcode, body) = build_item_followup_values(inst).expect("a slot update");
    assert_eq!(opcode, 0x00A9);
    let updates = crate::codec::values_mask::parse_values_updates(&body);
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].guid, inst.guid);
    updates[0].fields.clone()
}

/// Enchantment slot k uses word 22 + 3k in the vanilla item descriptor.
#[test]
fn a_random_property_fills_enchantment_slots_three_to_five() {
    assert_eq!(
        enchantment_slot_fields(&suffix_item([73, 74, 75])),
        vec![(31, 73), (34, 74), (37, 75)]
    );
}

#[test]
fn a_single_enchant_random_property_leaves_the_other_slots_unwritten() {
    assert_eq!(
        enchantment_slot_fields(&suffix_item([73, 0, 0])),
        vec![(31, 73)]
    );
}

#[test]
fn an_item_without_property_or_temporary_enchantments_sends_no_slot_update() {
    assert_eq!(build_item_followup_values(&suffix_item([0; 3])), None);
}

fn charged_item(spell_charges: [i32; 5]) -> ItemInstanceView {
    ItemInstanceView {
        spell_charges,
        ..suffix_item([0; 3])
    }
}

#[test]
fn a_charged_item_create_carries_its_first_charges_word() {
    let item = charged_item([-3, 0, 0, 0, 0]);
    assert_eq!(
        item_create(&item).field(idx::ITEM_SPELL_CHARGES),
        Some(-3i32 as u32)
    );
    assert_eq!(build_item_followup_values(&item), None);
}

#[test]
fn an_uncharged_item_create_leaves_the_charges_word_unwritten() {
    assert_eq!(
        item_create(&charged_item([0; 5])).field(idx::ITEM_SPELL_CHARGES),
        None
    );
}

/// ITEM_FIELD_SPELL_CHARGES holds five signed words from word 16; the CREATE sends word 16.
#[test]
fn a_later_spell_slot_charge_follows_the_create_in_values() {
    assert_eq!(
        enchantment_slot_fields(&charged_item([-3, 0, 2, 0, 0])),
        vec![(18, 2)]
    );
}

#[test]
fn a_spent_charge_marks_only_its_word() {
    let guid = 0x4000_0000_0000_0102;
    let (opcode, body) =
        build_spell_charge_values(guid, [Some(0), None, Some(1), None, None]).unwrap();
    assert_eq!(opcode, 0x00A9);
    let updates = crate::codec::values_mask::parse_values_updates(&body);
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].fields, vec![(16, 0), (18, 1)]);
    assert_eq!(build_spell_charge_values(guid, [None; 5]), None);
}

#[test]
fn an_item_query_sends_charges_for_a_slot_with_a_spell_and_empty_slots_as_vmangos() {
    let template = ItemTemplateView {
        entry: 5232,
        spellid_1: 8690,
        spellid_5: 8691,
        spell_charges: [-1, 7, 0, 0, 5],
        ..Default::default()
    };
    let message = ServerOpcodeMessage::SMSG_ITEM_QUERY_SINGLE_RESPONSE(Box::new(
        build_item_query_response(5232, Some(&template)),
    ));
    let mut wire = Vec::new();
    message.write_unencrypted_server(&mut wire).unwrap();
    let ServerOpcodeMessage::SMSG_ITEM_QUERY_SINGLE_RESPONSE(reply) =
        ServerOpcodeMessage::read_unencrypted(&mut wire.as_slice()).unwrap()
    else {
        panic!("expected item query response");
    };
    let spells = reply.found.unwrap().spells;
    let charges: Vec<i32> = spells.iter().map(|spell| spell.spell_charges).collect();
    assert_eq!(charges, [-1, 0, 0, 0, 5]);
    assert_eq!(
        (spells[1].spell_cooldown, spells[1].spell_category_cooldown),
        (-1, -1)
    );
}

const INSTANT_POISON: TemporaryEnchantmentView = TemporaryEnchantmentView {
    enchantment: 323,
    duration_ms: 1_800_000,
    charges: 40,
};

#[test]
fn a_temporary_enchantment_fills_slot_one_with_its_id_duration_and_charges() {
    let dagger = ItemInstanceView {
        temporary_enchantment: INSTANT_POISON,
        ..suffix_item([73, 0, 0])
    };
    assert_eq!(
        enchantment_slot_fields(&dagger),
        vec![(25, 323), (26, 1_800_000), (27, 40), (31, 73)]
    );
}

#[test]
fn clearing_a_temporary_enchantment_zeroes_all_three_words() {
    let (_, body) = build_temporary_enchantment_values(7, TemporaryEnchantmentView::default());
    let updates = crate::codec::values_mask::parse_values_updates(&body);
    assert_eq!(updates[0].fields, vec![(25, 0), (26, 0), (27, 0)]);
}

#[test]
fn the_enchant_time_update_names_slot_one_in_seconds() {
    let message = ServerOpcodeMessage::SMSG_ITEM_ENCHANT_TIME_UPDATE(Box::new(
        build_item_enchant_time_update(0x4000_0000_0000_0102, 1, 1800),
    ));
    let mut wire = Vec::new();
    message.write_unencrypted_server(&mut wire).unwrap();
    assert_eq!(u16::from_le_bytes([wire[2], wire[3]]), 0x01EB);
    let mut expected = 0x4000_0000_0000_0102u64.to_le_bytes().to_vec();
    expected.extend_from_slice(&1u32.to_le_bytes());
    expected.extend_from_slice(&1800u32.to_le_bytes());
    expected.extend_from_slice(&1u64.to_le_bytes());
    assert_eq!(&wire[4..], expected.as_slice());
}

fn worn_shortsword() -> ItemTemplateView {
    ItemTemplateView {
        entry: 25,
        allowed_class: u32::MAX,
        allowed_race: u32::MAX,
        class: 2,
        subclass: 7,
        sheath: 3,
        name: "Worn Shortsword".to_string(),
        display_id: 1542,
        quality: 0,
        inventory_type: 21,
        item_level: 2,
        required_level: 1,
        max_durability: 20,
        buy_price: 35,
        sell_price: 7,
        max_stack: 1,
        damage_min: 1.0,
        damage_max: 3.0,
        delay_ms: 1900,
        ..Default::default()
    }
}

fn blackrock_gauntlets() -> ItemTemplateView {
    ItemTemplateView {
        entry: 1448,
        class: 4,
        subclass: 1,
        name: "Blackrock Gauntlets".to_string(),
        display_id: 7836,
        quality: 1,
        inventory_type: 10,
        item_level: 20,
        required_level: 15,
        max_durability: 30,
        buy_price: 2025,
        sell_price: 405,
        max_stack: 1,
        stat_armor: 105,
        stat_strength: 3,
        bonding: 2,
        ..Default::default()
    }
}

fn bound_on_pickup_relic() -> ItemTemplateView {
    ItemTemplateView {
        entry: 90001,
        class: 12,
        subclass: 0,
        name: "Ancient Relic".to_string(),
        display_id: 1542,
        quality: 1,
        inventory_type: 0,
        item_level: 1,
        required_level: 1,
        max_durability: 0,
        buy_price: 0,
        sell_price: 0,
        max_stack: 1,
        bonding: 1,
        ..Default::default()
    }
}

#[test]
fn item_query_suppresses_obsolete_consumable_subclasses() {
    for subclass in [1, 2] {
        let template = ItemTemplateView {
            class: 0,
            subclass,
            entry: 42,
            ..Default::default()
        };
        let reply = build_item_query_response(42, Some(&template));
        let bytes = framed(ServerOpcodeMessage::SMSG_ITEM_QUERY_SINGLE_RESPONSE(
            Box::new(reply),
        ));
        assert_eq!(&bytes[8..16], &[0; 8]);
    }
}

#[test]
fn item_query_range_depends_on_weapon_class_and_subclass() {
    let range = |class, subclass| {
        let item = ItemTemplateView {
            class,
            subclass,
            ..Default::default()
        };
        build_item_query_response(0, Some(&item))
            .found
            .unwrap()
            .ranged_range_modification
    };
    for subclass in [2, 3, 16, 18, 19] {
        assert_eq!(range(2, subclass), 100.0);
        assert_eq!(range(4, subclass), 0.0);
    }
    assert_eq!(range(2, 20), 3.0);
    assert_eq!(range(15, 0), 0.0);
}

#[test]
fn item_query_response_maps_worn_shortsword_and_serializes() {
    let t = worn_shortsword();
    let msg = build_item_query_response(t.entry, Some(&t));
    let mut buf = Vec::new();
    msg.write_unencrypted_server(&mut buf).unwrap();
    match ServerOpcodeMessage::read_unencrypted(&mut buf.as_slice()).unwrap() {
        ServerOpcodeMessage::SMSG_ITEM_QUERY_SINGLE_RESPONSE(m) => {
            assert_eq!(m.item, 25);
            let found = m.found.expect("Worn Shortsword must be found");
            assert_eq!(found.name1, "Worn Shortsword");
            assert_eq!(
                found.class_and_sub_class,
                ItemClassAndSubClass::OneHandedSword
            );
            assert_eq!(found.quality, ItemQuality::Poor);
            assert_eq!(found.inventory_type, InventoryType::WeaponMainHand);
            assert_eq!(found.max_durability, 20);
            assert_eq!(found.item_level, Level::new(2));
            assert_eq!(found.sheathe_type, SheatheType::LargeWeaponLeft);
            assert_eq!(found.sheathe_type.as_int(), 3);
            assert_eq!(found.damages[0].damage_minimum, 1.0);
            assert_eq!(found.damages[0].damage_maximum, 3.0);
            assert_eq!(found.delay, 1900);
            assert_eq!(found.allowed_class, AllowedClass::new(u32::MAX));
            assert_eq!(found.allowed_race, AllowedRace::new(u32::MAX));
            assert_eq!(found.ranged_range_modification, 0.0);
        }
        other => panic!("expected SMSG_ITEM_QUERY_SINGLE_RESPONSE, got {other}"),
    }
}

#[test]
fn item_query_response_armor_and_stats_reach_wire() {
    use wow_world_messages::vanilla::ItemStatType;
    let t = blackrock_gauntlets();
    let msg = build_item_query_response(t.entry, Some(&t));
    let mut buf = Vec::new();
    msg.write_unencrypted_server(&mut buf).unwrap();
    match ServerOpcodeMessage::read_unencrypted(&mut buf.as_slice()).unwrap() {
        ServerOpcodeMessage::SMSG_ITEM_QUERY_SINGLE_RESPONSE(m) => {
            let found = m.found.expect("Blackrock Gauntlets must be found");
            assert_eq!(found.armor, 105, "stat_armor must reach the wire");
            assert_eq!(
                found.stats[0].stat_type,
                ItemStatType::Strength,
                "first stat pair must be Strength"
            );
            assert_eq!(found.stats[0].value, 3, "Strength value must be 3");
            assert_eq!(
                found.stats[1].value, 0,
                "second stat slot must be padded to 0"
            );
            assert_eq!(found.block, 0, "non-shield block must be 0");
            assert_eq!(
                found.bonding,
                Bonding::Equip,
                "BoE template must carry bonding=2 (Equip) over the wire"
            );
        }
        other => panic!("expected SMSG_ITEM_QUERY_SINGLE_RESPONSE, got {other}"),
    }
}

#[test]
fn item_query_response_bop_template_carries_bonding_pickup() {
    let t = bound_on_pickup_relic();
    let msg = build_item_query_response(t.entry, Some(&t));
    let mut buf = Vec::new();
    msg.write_unencrypted_server(&mut buf).unwrap();
    match ServerOpcodeMessage::read_unencrypted(&mut buf.as_slice()).unwrap() {
        ServerOpcodeMessage::SMSG_ITEM_QUERY_SINGLE_RESPONSE(m) => {
            let found = m.found.expect("Ancient Relic must be found");
            assert_eq!(
                found.bonding,
                Bonding::PickUp,
                "BoP template must carry bonding=1 (PickUp) over the wire"
            );
        }
        other => panic!("expected SMSG_ITEM_QUERY_SINGLE_RESPONSE, got {other}"),
    }
}

#[test]
fn item_query_response_shield_carries_its_own_sheathe_byte() {
    let t = ItemTemplateView {
        entry: 1166,
        class: 4,
        subclass: 6,
        inventory_type: 14,
        sheath: 4,
        name: "Dented Buckler".to_string(),
        ..worn_shortsword()
    };
    let msg = build_item_query_response(t.entry, Some(&t));
    let mut buf = Vec::new();
    msg.write_unencrypted_server(&mut buf).unwrap();
    match ServerOpcodeMessage::read_unencrypted(&mut buf.as_slice()).unwrap() {
        ServerOpcodeMessage::SMSG_ITEM_QUERY_SINGLE_RESPONSE(m) => {
            let found = m.found.expect("Dented Buckler must be found");
            assert_eq!(
                found.sheathe_type.as_int(),
                4,
                "shield sheath byte must ride through unremapped"
            );
            assert_eq!(found.sheathe_type, SheatheType::LargeWeaponRight);
        }
        other => panic!("expected SMSG_ITEM_QUERY_SINGLE_RESPONSE, got {other}"),
    }
}

#[test]
fn item_query_response_names_the_items_set_and_sends_an_unknown_set_as_none() {
    let query = |item_set: u32| {
        let t = ItemTemplateView {
            item_set,
            ..worn_shortsword()
        };
        let msg = build_item_query_response(t.entry, Some(&t));
        let mut buf = Vec::new();
        msg.write_unencrypted_server(&mut buf).unwrap();
        match ServerOpcodeMessage::read_unencrypted(&mut buf.as_slice()).unwrap() {
            ServerOpcodeMessage::SMSG_ITEM_QUERY_SINGLE_RESPONSE(m) => {
                m.found.expect("the item must be found").item_set
            }
            other => panic!("expected SMSG_ITEM_QUERY_SINGLE_RESPONSE, got {other}"),
        }
    };
    use wow_world_messages::vanilla::ItemSet;
    assert_eq!(query(528), ItemSet::RedemptionArmor);
    assert_eq!(query(0), ItemSet::None);
    assert_eq!(query(70_000), ItemSet::None);
}

#[test]
fn item_query_response_default_bonding_is_no_bind() {
    let t = worn_shortsword();
    assert_eq!(t.bonding, 0);
    let msg = build_item_query_response(t.entry, Some(&t));
    let mut buf = Vec::new();
    msg.write_unencrypted_server(&mut buf).unwrap();
    match ServerOpcodeMessage::read_unencrypted(&mut buf.as_slice()).unwrap() {
        ServerOpcodeMessage::SMSG_ITEM_QUERY_SINGLE_RESPONSE(m) => {
            let found = m.found.expect("Worn Shortsword must be found");
            assert_eq!(found.bonding, Bonding::NoBind);
        }
        other => panic!("expected SMSG_ITEM_QUERY_SINGLE_RESPONSE, got {other}"),
    }
}

fn ring_of_fire_resistance() -> ItemTemplateView {
    ItemTemplateView {
        entry: 90002,
        class: 4,
        subclass: 0,
        name: "Ring of Fire Resistance".to_string(),
        display_id: 5001,
        quality: 2,
        inventory_type: 11,
        item_level: 15,
        required_level: 10,
        max_durability: 0,
        buy_price: 500,
        sell_price: 100,
        max_stack: 1,
        holy_res: 0,
        fire_res: 12,
        nature_res: 0,
        frost_res: 0,
        shadow_res: 0,
        arcane_res: 0,
        spellid_3: 12345,
        spelltrigger_3: 1,
        spellid_4: 12346,
        spelltrigger_4: 2,
        spellid_5: 12347,
        spelltrigger_5: 0,
        required_skill: 165,
        required_skill_rank: 150,
        required_reputation_faction: 69,
        required_reputation_rank: 3,
        max_count: 1,
        item_flags: 0x200,
        page_text: 999,
        start_quest: 777,
        bag_family: 6,
        allowed_class: 0x8000_0002,
        allowed_race: 0x8000_0004,
        random_property: 509_0100,
        ..Default::default()
    }
}

#[test]
fn item_query_preserves_the_five_spell_category_overrides() {
    let mut item = ring_of_fire_resistance();
    item.spellid_1 = 12343;
    item.spellid_2 = 12344;
    item.spell_categories = [30, 94, 1141, 0, 1160];
    let response = build_item_query_response(item.entry, Some(&item));
    let found = response.found.unwrap();
    assert_eq!(
        found.spells.map(|spell| spell.spell_category),
        [30, 94, 1141, 0, 1160]
    );
}

#[test]
fn item_query_sends_use_requirements_capacity_and_lock() {
    let template = ItemTemplateView {
        entry: 804,
        required_spell: 9787,
        required_honor_rank: 16,
        required_reputation_rank: 3,
        container_slots: 10,
        lock_id: 5,
        ..Default::default()
    };
    let response = build_item_query_response(template.entry, Some(&template));
    let mut buf = Vec::new();
    response.write_unencrypted_server(&mut buf).unwrap();
    let ServerOpcodeMessage::SMSG_ITEM_QUERY_SINGLE_RESPONSE(message) =
        ServerOpcodeMessage::read_unencrypted(&mut buf.as_slice()).unwrap()
    else {
        panic!("expected an item query response");
    };
    let found = message.found.unwrap();
    assert_eq!(found.required_spell, 9787);
    assert_eq!(found.required_honor_rank, 16);
    assert_eq!(found.required_faction_rank, 0, "no faction requirement");
    assert_eq!(found.container_slots, 10);
    assert_eq!(found.lock_id, 5);
}

#[test]
fn item_query_response_carries_resistances_extra_spells_and_requirements() {
    let t = ring_of_fire_resistance();
    let msg = build_item_query_response(t.entry, Some(&t));
    let mut buf = Vec::new();
    msg.write_unencrypted_server(&mut buf).unwrap();
    match ServerOpcodeMessage::read_unencrypted(&mut buf.as_slice()).unwrap() {
        ServerOpcodeMessage::SMSG_ITEM_QUERY_SINGLE_RESPONSE(m) => {
            let found = m.found.expect("Ring of Fire Resistance must be found");
            assert_eq!(found.random_property, 509_0100);
            assert_eq!(found.holy_resistance, 0);
            assert_eq!(found.fire_resistance, 12, "fire_res must reach the wire");
            assert_eq!(found.nature_resistance, 0);
            assert_eq!(found.frost_resistance, 0);
            assert_eq!(found.shadow_resistance, 0);
            assert_eq!(found.arcane_resistance, 0);
            assert_eq!(
                found.spells[2].spell, 12345,
                "spell slot 3 must reach the wire"
            );
            assert_eq!(found.spells[2].spell_trigger, SpellTriggerType::OnEquip);
            assert_eq!(
                found.spells[3].spell, 12346,
                "spell slot 4 must reach the wire"
            );
            assert_eq!(found.spells[3].spell_trigger, SpellTriggerType::ChanceOnHit);
            assert_eq!(
                found.spells[4].spell, 12347,
                "spell slot 5 must reach the wire"
            );
            assert_eq!(found.spells[4].spell_trigger, SpellTriggerType::OnUse);
            assert_eq!(found.required_skill, Skill::Leatherworking);
            assert_eq!(found.required_skill_rank, 150);
            assert_eq!(
                found.required_faction,
                Faction::Darnassus,
                "required_faction (69) must reach the wire"
            );
            assert_eq!(found.required_faction_rank, 3);
            assert_eq!(found.max_count, 1, "max_count must reach the wire");
            assert_eq!(
                found.flags,
                ItemFlag::new(0x200),
                "item_flags must reach the wire"
            );
            assert_eq!(found.page_text, 999);
            assert_eq!(found.start_quest, 777);
            assert_eq!(found.bag_family, BagFamily::Herbs);
            assert_eq!(found.allowed_class, AllowedClass::new(0x8000_0002));
            assert_eq!(found.allowed_race, AllowedRace::new(0x8000_0004));
        }
        other => panic!("expected SMSG_ITEM_QUERY_SINGLE_RESPONSE, got {other}"),
    }
}

#[test]
fn item_query_response_default_template_keeps_resistances_extra_spells_and_requirements_zero() {
    let t = worn_shortsword();
    let msg = build_item_query_response(t.entry, Some(&t));
    let mut buf = Vec::new();
    msg.write_unencrypted_server(&mut buf).unwrap();
    match ServerOpcodeMessage::read_unencrypted(&mut buf.as_slice()).unwrap() {
        ServerOpcodeMessage::SMSG_ITEM_QUERY_SINGLE_RESPONSE(m) => {
            let found = m.found.expect("Worn Shortsword must be found");
            assert_eq!(found.holy_resistance, 0);
            assert_eq!(found.fire_resistance, 0);
            assert_eq!(found.nature_resistance, 0);
            assert_eq!(found.frost_resistance, 0);
            assert_eq!(found.shadow_resistance, 0);
            assert_eq!(found.arcane_resistance, 0);
            assert_eq!(found.spells[2].spell, 0);
            assert_eq!(found.spells[3].spell, 0);
            assert_eq!(found.spells[4].spell, 0);
            assert_eq!(found.required_skill, Skill::None);
            assert_eq!(found.required_skill_rank, 0);
            assert_eq!(found.max_count, 0);
            assert_eq!(found.flags, ItemFlag::empty());
            assert_eq!(found.page_text, 0);
            assert_eq!(found.start_quest, 0);
            assert_eq!(found.bag_family, BagFamily::None);
        }
        other => panic!("expected SMSG_ITEM_QUERY_SINGLE_RESPONSE, got {other}"),
    }
}

#[test]
fn item_query_response_unknown_entry_is_not_found() {
    let msg = build_item_query_response(9999, None);
    let mut buf = Vec::new();
    msg.write_unencrypted_server(&mut buf).unwrap();
    assert!(matches!(
        benilla_protocol::messages::parse_server(0x0058, &buf[4..]).unwrap(),
        benilla_protocol::ServerPacket::ItemQueryResponse {
            entry: 9999,
            info: None
        }
    ));
}

#[test]
fn item_create_object_is_item_typed_and_serializes() {
    let inst = ItemInstanceView {
        guid: lyracore_shared::guid::compose(lyracore_shared::guid::ITEM, (1 << 8) | 23),
        entry: 25,
        owner_guid: 1,
        contained_guid: None,
        soulbound: false,
        unlocked: false,
        wrapped: false,
        creator_guid: 0,
        gift_creator_guid: 0,
        slot: 23,
        stack_count: 1,
        duration_secs: 0,
        durability: 20,
        max_durability: 20,
        container_slots: 0,
        random_property_id: 509_0101,
        random_property_enchant_ids: [0; 3],
        bank_position: 0,
        item_text_id: 0,
        enchantment: 0,
        temporary_enchantment: TemporaryEnchantmentView::default(),
        spell_charges: [0; 5],
    };
    let item = item_create(&inst);
    assert_eq!(item.object_type, Some(1), "TYPEID_ITEM");
    assert_eq!(item.field(idx::OBJECT_ENTRY), Some(25));
    assert_eq!(item.field(idx::ITEM_OWNER), Some(1));
    assert_eq!(item.field(idx::ITEM_CONTAINED), Some(1));
    assert_eq!(item.field(idx::ITEM_MAXDURABILITY), Some(20));
    assert_eq!(item.field(idx::ITEM_RANDOM_PROPERTIES_ID), Some(509_0101));
}

#[test]
fn a_copied_letters_create_block_carries_its_item_text_id() {
    let inst = ItemInstanceView {
        guid: lyracore_shared::guid::compose(lyracore_shared::guid::ITEM, (1 << 8) | 23),
        entry: 8383,
        owner_guid: 1,
        contained_guid: None,
        soulbound: false,
        unlocked: false,
        wrapped: false,
        creator_guid: 16,
        gift_creator_guid: 0,
        slot: 23,
        stack_count: 1,
        duration_secs: 0,
        durability: 0,
        max_durability: 0,
        container_slots: 0,
        random_property_id: 0,
        random_property_enchant_ids: [0; 3],
        bank_position: 0,
        item_text_id: 7,
        enchantment: 0,
        temporary_enchantment: TemporaryEnchantmentView::default(),
        spell_charges: [0; 5],
    };
    assert_eq!(item_create(&inst).field(idx::ITEM_TEXT_ID), Some(7));
    assert_eq!(item_create(&inst).field(idx::ITEM_CREATOR), Some(16));
    assert_eq!(item_create(&inst).field(idx::ITEM_CREATOR + 1), Some(0));
    let plain = ItemInstanceView {
        creator_guid: 0,
        item_text_id: 0,
        ..inst
    };
    assert_eq!(
        item_create(&plain).field(idx::ITEM_TEXT_ID),
        None,
        "a plain item must leave ITEM_FIELD_ITEM_TEXT_ID unset, byte-identical to before Letter Copy"
    );
}

#[test]
fn a_gifts_create_block_names_its_wrapper_and_an_unlocked_item_keeps_its_flags() {
    let gift = ItemInstanceView {
        guid: lyracore_shared::guid::compose(lyracore_shared::guid::ITEM, (1 << 8) | 23),
        entry: 5043,
        owner_guid: 1,
        wrapped: true,
        gift_creator_guid: 9,
        ..Default::default()
    };
    let create = item_create(&gift);
    assert_eq!(create.field(idx::ITEM_FLAGS), Some(0x8));
    assert_eq!(create.field(idx::ITEM_GIFTCREATOR), Some(9));

    let unsigned = ItemInstanceView {
        gift_creator_guid: 0,
        ..gift.clone()
    };
    let create = item_create(&unsigned);
    assert_eq!(create.field(idx::ITEM_FLAGS), Some(0x8));
    assert_eq!(create.field(idx::ITEM_GIFTCREATOR), None);

    let picked = ItemInstanceView {
        soulbound: true,
        unlocked: true,
        wrapped: false,
        gift_creator_guid: 0,
        ..gift
    };
    let create = item_create(&picked);
    assert_eq!(create.field(idx::ITEM_FLAGS), Some(0x5));
    assert_eq!(create.field(idx::ITEM_GIFTCREATOR), None);
}

#[test]
fn owner_create_links_only_occupied_slots_in_their_actual_bag() {
    for (slot, child_slot, bank_position) in [(19, 120, 0), (63, 63, 1)] {
        let bag = ItemInstanceView {
            guid: 0x4000_0000_0000_0007,
            owner_guid: 1,
            slot,
            container_slots: 8,
            ..Default::default()
        };
        let child = ItemInstanceView {
            guid: 0x4000_0000_0000_0099,
            owner_guid: 1,
            contained_guid: Some(bag.guid),
            slot: child_slot,
            bank_position,
            ..Default::default()
        };
        let other = ItemInstanceView {
            guid: 42,
            owner_guid: 1,
            contained_guid: Some(bag.guid + 1),
            slot: child_slot,
            bank_position,
            ..Default::default()
        };
        let create = sent(&build_inventory_item_create(&bag, &[child, other]).packet());
        assert_eq!(create.field(50), Some(0x99));
        assert_eq!(create.field(51), Some(0x4000_0000));
        assert_eq!(create.field(52), None);
    }
}

#[test]
fn item_create_object_bag_slots_build_a_container_with_num_slots() {
    let inst = ItemInstanceView {
        guid: lyracore_shared::guid::compose(lyracore_shared::guid::ITEM, (1 << 8) | 19),
        entry: 5000,
        owner_guid: 1,
        contained_guid: None,
        soulbound: false,
        unlocked: false,
        wrapped: false,
        creator_guid: 0,
        gift_creator_guid: 0,
        slot: 19,
        stack_count: 1,
        duration_secs: 0,
        durability: 0,
        max_durability: 0,
        container_slots: 8,
        random_property_id: 509_0101,
        random_property_enchant_ids: [0; 3],
        bank_position: 0,
        item_text_id: 0,
        enchantment: 0,
        temporary_enchantment: TemporaryEnchantmentView::default(),
        spell_charges: [0; 5],
    };
    let bag = item_create(&inst);
    assert_eq!(
        bag.object_type,
        Some(2),
        "a bag must build a CONTAINER object"
    );
    assert_eq!(
        bag.field(idx::OBJECT_TYPE),
        Some(0x07),
        "OBJECT | ITEM | CONTAINER"
    );
    assert_eq!(bag.field(idx::OBJECT_ENTRY), Some(5000));
    assert_eq!(bag.field(idx::ITEM_RANDOM_PROPERTIES_ID), Some(509_0101));
    assert_eq!(bag.field(idx::ITEM_OWNER), Some(1));
    assert_eq!(
        bag.field(idx::CONTAINER_NUM_SLOTS),
        Some(8),
        "the bag window needs its slot count"
    );
}

#[test]
fn a_felcloth_bag_shows_24_slots_and_addresses_its_last_position() {
    let bag_guid = lyracore_shared::guid::compose(lyracore_shared::guid::ITEM, 7);
    let felcloth_bag = ItemInstanceView {
        guid: bag_guid,
        entry: 21341,
        owner_guid: 1,
        contained_guid: None,
        soulbound: false,
        unlocked: false,
        wrapped: false,
        creator_guid: 0,
        gift_creator_guid: 0,
        slot: 20,
        stack_count: 1,
        duration_secs: 0,
        durability: 0,
        max_durability: 0,
        container_slots: 24,
        random_property_id: 0,
        random_property_enchant_ids: [0; 3],
        bank_position: 0,
        item_text_id: 0,
        enchantment: 0,
        temporary_enchantment: TemporaryEnchantmentView::default(),
        spell_charges: [0; 5],
    };
    assert_eq!(
        item_create(&felcloth_bag).field(idx::CONTAINER_NUM_SLOTS),
        Some(24)
    );
    let flat = inventory_slot(20, 23).expect("position 23 of the second bag has a flat slot");
    assert_eq!(bag_content_parts(flat), Some((20, 23)));
    let update = crate::codec::test_fixtures::sent_raw(
        &crate::codec::values::build_container_slot_values(bag_guid, 23, 0x99),
    );
    assert_eq!(
        update.fields.into_iter().collect::<Vec<_>>(),
        [(96, 0x99), (97, 0)],
        "position 23 is CONTAINER_FIELD_SLOT_1 + 23 * 2"
    );
}

#[test]
fn the_last_four_positions_update_only_the_container() {
    let bag = ItemInstanceView {
        entry: 21195,
        guid: lyracore_shared::guid::compose(lyracore_shared::guid::ITEM, 7),
        slot: 19,
        owner_guid: 1,
        stack_count: 1,
        container_slots: 36,
        ..Default::default()
    };
    assert_eq!(item_create(&bag).field(idx::CONTAINER_NUM_SLOTS), Some(36));
    for equipped in 19..=22 {
        for position in 32..36 {
            let flat = inventory_slot(equipped, position).unwrap();
            assert_eq!(bag_content_parts(flat), Some((equipped, position)));
            assert_eq!(inventory_slot(255, flat), None);
            assert!(build_inv_slot_values(1, flat, bag.guid).is_none());
        }
        assert_eq!(inventory_slot(equipped, 36), None);
    }
    let update = crate::codec::test_fixtures::sent_raw(
        &crate::codec::values::build_container_slot_values(bag.guid, 35, 0x4000_0000_0000_0099),
    );
    assert_eq!(
        update.fields.into_iter().collect::<Vec<_>>(),
        [(120, 0x99), (121, 0x4000_0000)]
    );
}

#[test]
fn a_second_quiver_or_ammo_pouch_sends_its_own_equip_error() {
    assert!(matches!(
        build_inventory_refusal(ItemRefusal::CanEquipOnlyOneQuiver, 7, 0),
        SMSG_INVENTORY_CHANGE_FAILURE::CanEquipOnly1Quiver { .. }
    ));
    assert!(matches!(
        build_inventory_refusal(ItemRefusal::CanEquipOnlyOneAmmoPouch, 7, 0),
        SMSG_INVENTORY_CHANGE_FAILURE::CanEquipOnly1Ammopouch { .. }
    ));
}

#[test]
fn set_proficiency_pins_both_masks_on_the_wire() {
    let msgs = build_set_proficiency_msgs(1, &[750, 196, 198, 201]);
    let bytes = |msg: &ServerOpcodeMessage| {
        let mut buf = Vec::new();
        proficiency(msg).write_unencrypted_server(&mut buf).unwrap();
        buf
    };
    assert_eq!(
        bytes(&msgs[0]),
        vec![0x00, 0x07, 0x27, 0x01, 2, 0x91, 0x40, 0x10, 0x00],
        "weapon mask = axe (0), mace (4), sword (7), misc (14), fishing pole (20)"
    );
    assert_eq!(
        bytes(&msgs[1]),
        vec![0x00, 0x07, 0x27, 0x01, 4, 0x5F, 0x00, 0x00, 0x00],
        "armor mask = misc|cloth|leather|mail|plate|shield"
    );
    let armor = proficiency(&msgs[1]).item_sub_class_mask;
    for subclass in [0u8, 1, 2, 3, 4, 6] {
        assert!(armor & (1 << subclass) != 0, "armor subclass {subclass}");
    }
    assert_eq!(armor & (1 << 5), 0, "subclass 5 is not an armor tier");
}

#[test]
fn the_armor_mask_follows_the_trained_passives_per_class() {
    let mask = |player_class, learned: &[u32]| {
        let msg = build_armor_proficiency_msg(player_class, learned);
        assert_eq!(proficiency(&msg).class.as_int(), 4);
        proficiency(&msg).item_sub_class_mask
    };
    const MAIL: u32 = 1 << 3;
    const PLATE: u32 = 1 << 4;

    assert_eq!(mask(1, &[]) & MAIL, MAIL);
    assert_eq!(mask(1, &[]) & PLATE, 0);
    assert_eq!(mask(1, &[750]) & (MAIL | PLATE), MAIL | PLATE);
    assert_eq!(mask(8, &[]), 0b11);
    assert_eq!(mask(8, &[750, 8737]), 0b11);
    assert_eq!(mask(3, &[]) & MAIL, 0);
    assert_eq!(mask(3, &[8737]) & MAIL, MAIL);
}

#[test]
fn the_weapon_mask_follows_the_learned_weapon_spells() {
    let mask = |learned: &[u32]| {
        let msg = build_weapon_proficiency_msg(1, learned);
        assert_eq!(proficiency(&msg).class.as_int(), 2);
        proficiency(&msg).item_sub_class_mask
    };
    const SWORD_2H: u32 = 1 << 8;

    assert_eq!(mask(&[201]) & SWORD_2H, 0);
    assert_eq!(mask(&[201, 202]) & SWORD_2H, SWORD_2H);
}

#[test]
fn item_push_and_mail_keep_the_instance_property() {
    let push = build_item_push_result(1, 0, 23, 25, 1, false, 117);
    assert_eq!(push.item_random_property_id, 117);
    let mail = MailView {
        item_entry: 25,
        random_property_id: 117,
        ..Default::default()
    };
    assert_eq!(
        build_mail_list(&[mail], 0).mails[0].item_random_property_id,
        117
    );
}

#[test]
fn item_guid_allocation_bits_survive_item_and_container_wire_updates() {
    for guid in [
        0x4000_8000_0000_0800,
        0x4000_8000_3b9a_ca01,
        0x4000_ffff_ffff_ffff,
    ] {
        for container_slots in [0, 8] {
            let item = ItemInstanceView {
                guid,
                entry: 25,
                owner_guid: 3_000_000_001,
                slot: 23,
                stack_count: 1,
                container_slots,
                ..Default::default()
            };
            let create = item_create(&item);
            assert_eq!(create.guid, guid);
            assert_eq!(
                create.object_type,
                Some(if container_slots == 0 { 1 } else { 2 })
            );
            assert_eq!(
                (
                    create.field(idx::OBJECT_GUID),
                    create.field(idx::OBJECT_GUID + 1)
                ),
                (Some(guid as u32), Some((guid >> 32) as u32))
            );
            let (_, slot_bytes) = build_inv_slot_values(item.owner_guid, item.slot, guid).unwrap();
            assert!(slot_bytes
                .windows(8)
                .any(|bytes| bytes == guid.to_le_bytes()));
        }
    }
}

#[test]
fn a_page_text_response_is_the_page_id_the_c_string_text_and_the_next_page() {
    assert_eq!(
        build_page_text_query_response(0x0102, "Hi\0lost", 7),
        (0x005B, vec![0x02, 0x01, 0, 0, b'H', b'i', 0, 7, 0, 0, 0])
    );
}

#[test]
fn a_read_item_ok_repeats_the_item_guid() {
    assert_eq!(
        build_read_item_ok_raw(0x4000_0000_0000_0007),
        (
            0x00AE,
            vec![7, 0, 0, 0, 0, 0, 0, 0x40, 7, 0, 0, 0, 0, 0, 0, 0x40]
        )
    );
}

#[test]
fn bank_addresses_cover_six_sockets_and_36_positions_each() {
    let mut addresses = std::collections::HashSet::new();
    for bag in 63..=68 {
        let socket = inventory_address(255, bag).unwrap();
        assert!(socket.bank_socket());
        assert!(addresses.insert(socket));
        for position in 0..36 {
            let address = inventory_address(bag, position).unwrap();
            assert_eq!(address.container(), Some((bag, position)));
            assert!(!address.bank_socket());
            assert!(addresses.insert(address));
        }
        assert_eq!(inventory_address(bag, 36), None);
    }
    for slot in 69..=80 {
        assert_eq!(inventory_address(255, slot), None);
        assert_eq!(inventory_address(slot, 0), None);
    }
}
