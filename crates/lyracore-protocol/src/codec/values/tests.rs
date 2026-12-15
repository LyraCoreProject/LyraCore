use super::*;
use crate::codec::item::ItemInstanceView;
use crate::codec::test_fixtures::{ranged_sheet_stats, sent_raw, worn_item};
use crate::codec::update_object::SMSG_UPDATE_OBJECT_OPCODE;
use wow_world_messages::vanilla::ServerMessage;

#[test]
fn every_values_builder_serializes_without_the_object_type_bit() {
    let g = 0x9u64;
    let msgs: Vec<(&str, (u16, Vec<u8>))> = vec![
        ("health", build_health_values(g, 41, 60)),
        (
            "player_flags",
            build_player_flags_values(g, Some(0x10), None),
        ),
        ("dynamic_flags", build_dynamic_flags_values(g, 1)),
        ("unit_flags", build_unit_flags_values(g, 0x80000)),
        (
            "taxi_presentation",
            build_taxi_presentation_values(g, 1147, 0x0010_0000),
        ),
        ("mount_display", build_mount_display_values(g, 1147)),
        ("display", build_display_values(g, 1825)),
        (
            "model_extents",
            build_model_extents_values(
                g,
                crate::codec::ModelExtents {
                    bounding_radius: 0.306,
                    combat_reach: 1.5,
                },
            ),
        ),
        ("target", build_target_values(g, 0xF130_0000_0000_0001)),
        ("coinage", build_coinage_values(g, 900)),
        ("player_bytes_3", build_player_bytes_3_values(g, 0x3201)),
        ("ammo", build_player_ammo_id_values(g, 2512)),
        (
            "owner_summon",
            build_owner_summon_values(g, 0xF130_0000_0000_0009),
        ),
        (
            "owner_pet",
            build_owner_pet_values(g, 0xF130_0000_0000_0009, PlayerFieldBytes::default()),
        ),
        (
            "skill",
            build_skill_values(
                g,
                3,
                SkillSlot {
                    line: 356,
                    current: 100,
                    maximum: 150,
                    ..Default::default()
                },
            )
            .unwrap(),
        ),
        ("talent_points", build_talent_points_values(g, 2)),
        (
            "free_primary_professions",
            build_free_primary_professions_values(g, 1),
        ),
        ("xp", build_player_xp_values(g, Some(400), Some(1000))),
        (
            "inv_slot",
            build_inv_slot_values(g, 15, 0x4000_0000_0000_0001).unwrap(),
        ),
        (
            "visible_item",
            build_visible_item_values(
                g,
                15,
                &ItemInstanceView {
                    entry: 25,
                    random_property_id: 117,
                    enchantment: 823,
                    ..Default::default()
                },
            )
            .unwrap(),
        ),
        (
            "item",
            build_item_values(0x4000_0000_0000_0001, Some(5), Some(70)),
        ),
        (
            "item_enchantment",
            build_item_enchantment_values(0x4000_0000_0000_0001, 823),
        ),
    ];
    for (name, m) in msgs {
        let update = sent_raw(&m);
        assert_eq!(update.update_type, 0, "{name}: VALUES");
        assert_eq!(
            update.field(idx::OBJECT_TYPE),
            None,
            "{name}: OBJECT_FIELD_TYPE leaked into a VALUES partial (5875 crash class)"
        );
        assert!(!update.fields.is_empty(), "{name}: empty VALUES mask");
    }
}

fn assert_no_object_type(body: &[u8]) {
    assert_eq!(
        sent_raw(&(SMSG_UPDATE_OBJECT_OPCODE, body.to_vec())).field(idx::OBJECT_TYPE),
        None,
        "OBJECT_FIELD_TYPE must not be re-sent in a partial VALUES update; body {body:02x?}"
    );
}

#[test]
fn raw_values_body_matches_gtker_envelope() {
    use crate::codec::update_mask::{self, AuraSlot};
    let mut mask = UpdateMaskValues::new();
    update_mask::write_auras(
        &mut mask,
        &[AuraSlot {
            slot: 0,
            spell_id: 6673,
            flags: 0x09,
            level: 1,
            stacks: 1,
            charges: 0,
        }],
    );
    mask.set_u32(idx::UNIT_AURAAPPLICATIONS, 0);
    // Captured from gtker's writer: fields 47, 95, 101 and 113 in four mask blocks.
    let expected = [
        1, 0, 0, 0, 0, 0, 0x01, 0x42, 4, 0, 0, 0, 0, 0, 0x80, 0, 0, 0, 0, 0, 0x80, 0x20, 0, 0x02,
        0, 0x11, 0x1A, 0, 0, 9, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0,
    ];
    assert_eq!(
        build_values_update_raw(0x42, &mask),
        (SMSG_UPDATE_OBJECT_OPCODE, expected.to_vec())
    );
}

#[test]
fn creature_virtual_items_write_displays_and_item_info_without_object_type() {
    let guid = 0xF130_0000_0000_002Au64;
    let sword = VirtualItemView {
        display_id: 2196,
        class: 2,
        subclass: 7,
        material: 1,
        inventory_type: 13,
        sheath: 3,
    };
    let shield = VirtualItemView {
        display_id: 2716,
        class: 4,
        subclass: 6,
        material: 1,
        inventory_type: 14,
        sheath: 4,
    };
    let (opcode, body) =
        build_virtual_item_values(guid, &[sword, shield, VirtualItemView::default()]);
    assert_eq!(opcode, 0x00A9);

    // Two mask blocks; fields 37..=45 are bits 5..=13 of the second, with no OBJECT_FIELD_TYPE bit.
    let expected = [
        2, 0, 0, 0, 0, 0xE0, 0x3F, 0, 0, 0x94, 0x08, 0, 0, 0x9C, 0x0A, 0, 0, 0, 0, 0, 0, 2, 7, 1,
        13, 3, 0, 0, 0, 4, 6, 1, 14, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    assert!(body.ends_with(&expected), "{body:02X?}");
}

#[test]
fn health_values_update_pairs_health_and_maximum_without_object_type() {
    let guid = lyracore_shared::guid::creature(620, 1);
    let (_, body) = build_health_values(guid, 20, 50);
    let update = sent_raw(&(SMSG_UPDATE_OBJECT_OPCODE, body.clone()));
    assert_eq!(update.guid, guid);
    assert_eq!(
        (
            update.field(idx::UNIT_HEALTH),
            update.field(idx::UNIT_MAXHEALTH)
        ),
        (Some(20), Some(50))
    );
    assert!(
        body.ends_with(&[0x01, 0x00, 0x00, 0x40, 0x10, 20, 0, 0, 0, 50, 0, 0, 0]),
        "VALUES mask must be health and maximum health (bits 22, 28) with no OBJECT_FIELD_TYPE; tail was {:02x?}",
        &body[body.len().saturating_sub(16)..]
    );
}

#[test]
fn dynamic_flags_values_is_unit_only_no_object_type() {
    let update = sent_raw(&build_dynamic_flags_values(
        lyracore_shared::guid::creature(620, 1),
        0x20,
    ));
    assert_eq!(update.guid, lyracore_shared::guid::creature(620, 1));
    assert_eq!(update.field(idx::UNIT_DYNAMIC_FLAGS), Some(0x20));
    assert_eq!(update.field(idx::OBJECT_TYPE), None);
}

#[test]
fn rest_balance_updates_even_without_a_state_byte_change() {
    for balance in [12, 13, 0] {
        let update = sent_raw(&build_rested_xp_values(1, balance));
        assert_eq!(update.guid, 1);
        assert_eq!(update.field(1175), Some(balance));
        assert_eq!(update.field(idx::PLAYER_BYTES_2), None);
        assert_eq!(update.field(idx::OBJECT_TYPE), None);
    }
}

#[test]
fn talent_reset_combines_points_and_coinage() {
    let update = sent_raw(&build_talent_reset_values(5, 51, 0));
    assert_eq!(update.guid, 5);
    assert_eq!(update.field(idx::PLAYER_CHARACTER_POINTS1), Some(51));
    assert_eq!(update.field(idx::PLAYER_FIELD_COINAGE), Some(0));
}

#[test]
fn coinage_values_is_player_mask_without_object_type() {
    let update = sent_raw(&build_coinage_values(1, 0x111));
    assert_eq!(update.guid, 1);
    assert_eq!(update.field(idx::PLAYER_FIELD_COINAGE), Some(0x111));
    assert_eq!(update.field(idx::OBJECT_TYPE), None);
}

#[test]
fn bank_purchase_values_combine_coinage_and_bank_slots_without_object_type() {
    let update = sent_raw(&build_bank_purchase_values(5, 9_000, 0x0201_0000));
    assert_eq!(update.guid, 5);
    assert_eq!(update.field(idx::PLAYER_FIELD_COINAGE), Some(9_000));
    assert_eq!(update.field(idx::PLAYER_BYTES_2), Some(0x0201_ee00));
    assert_eq!(update.field(idx::OBJECT_TYPE), None);
}

#[test]
fn combo_points_values_set_the_combo_target_and_byte_1_of_player_field_bytes() {
    let (opcode, body) = build_combo_points_values(
        0x10,
        0xF130_0000_0000_0042,
        PlayerFieldBytes {
            combo_points: 3,
            action_bars: 0,
            highest_honor_rank: 0,
            ..Default::default()
        },
    );
    assert_eq!(opcode, SMSG_UPDATE_OBJECT_OPCODE);
    let mut expected = vec![1, 0, 0, 0, 0, 0, 0x01, 0x10, 39];
    let mut mask = [0u32; 39];
    mask[714 / 32] |= 1 << (714 % 32) | 1 << (715 % 32);
    mask[1222 / 32] |= 1 << (1222 % 32);
    for word in mask {
        expected.extend_from_slice(&word.to_le_bytes());
    }
    expected.extend_from_slice(&0x0000_0042u32.to_le_bytes());
    expected.extend_from_slice(&0xF130_0000u32.to_le_bytes());
    expected.extend_from_slice(&[0, 3, 0, 0]);
    assert_eq!(body, expected);
}

#[test]
fn combo_points_values_keep_the_highest_honor_rank_in_byte_3() {
    let update = sent_raw(&build_combo_points_values(
        0x10,
        0x42,
        PlayerFieldBytes {
            combo_points: 2,
            action_bars: 0,
            highest_honor_rank: 9,
            ..Default::default()
        },
    ));
    assert_eq!(update.field(idx::PLAYER_FIELD_BYTES), Some(0x0900_0200));
}

#[test]
fn combo_points_values_keep_the_action_bars_in_byte_2() {
    let update = sent_raw(&build_combo_points_values(
        0x10,
        0x42,
        PlayerFieldBytes {
            combo_points: 2,
            action_bars: 5,
            release_timer: true,
            highest_honor_rank: 9,
            ..Default::default()
        },
    ));
    assert_eq!(update.field(idx::PLAYER_FIELD_BYTES), Some(0x0905_0208));
}

#[test]
fn aura_values_is_player_mask_without_object_type() {
    use crate::codec::update_mask::{self, AuraSlot};
    let win = |b: &[u8], needle: &[u8]| b.windows(needle.len()).any(|w| w == needle);

    let mask = update_mask::full_aura_mask(&[AuraSlot {
        slot: 0,
        spell_id: 6673,
        flags: 0x09,
        level: 1,
        stacks: 1,
        charges: 0,
    }]);
    assert!(
        mask.get(idx::OBJECT_TYPE).is_none(),
        "live aura mask must never carry OBJECT_FIELD_TYPE"
    );
    let (_op, body) = build_values_update_raw(1, &mask);
    assert!(
        win(&body, &[0x11, 0x1a, 0x00, 0x00]),
        "expected aura spell-id 6673; body {:02x?}",
        body
    );

    let clear = update_mask::full_aura_mask(&[]);
    assert!(
        clear.get(idx::OBJECT_TYPE).is_none(),
        "cleared aura mask must never carry OBJECT_FIELD_TYPE"
    );
    let (_op, clear_body) = build_values_update_raw(1, &clear);
    assert_no_object_type(&clear_body);
}

#[test]
fn ghost_values_is_player_mask_without_object_type() {
    let update = sent_raw(&build_player_flags_values(1, Some(0x10), Some(0x0100_0000)));
    assert_eq!(update.guid, 1);
    assert_eq!(update.field(idx::PLAYER_FLAGS), Some(0x10));
    assert_eq!(update.field(idx::UNIT_BYTES_1), Some(0x0100_0000));
    assert_eq!(update.field(idx::OBJECT_TYPE), None);
}

#[test]
fn player_flags_values_only_write_changed_fields() {
    for (flags, bytes, expected) in [
        (Some(0x20), None, vec![(190, 0x20)]),
        (None, Some(0x0100_0000), vec![(138, 0x0100_0000)]),
        (
            Some(0x20),
            Some(0x0100_0000),
            vec![(138, 0x0100_0000), (190, 0x20)],
        ),
    ] {
        let update = sent_raw(&build_player_flags_values(0x1234, flags, bytes));
        assert_eq!(update.fields.into_iter().collect::<Vec<_>>(), expected);
    }
}

#[test]
fn player_bytes_3_values_carry_gender_and_drunk_value_in_field_195() {
    let update = sent_raw(&build_player_bytes_3_values(0x1234, 0x0000_3201));
    assert_eq!(
        update.fields.into_iter().collect::<Vec<_>>(),
        [(195, 0x0000_3201)]
    );
}

#[test]
fn level_values_is_player_mask_without_object_type() {
    let update = sent_raw(&build_level_values(1, 2));
    assert_eq!(update.guid, 1);
    assert_eq!(update.field(idx::UNIT_LEVEL), Some(2));
    assert_eq!(update.field(idx::OBJECT_TYPE), None);
}

#[test]
fn unit_flags_values_is_unit_only_no_object_type() {
    let update = sent_raw(&build_unit_flags_values(7, 0x0008_0000));
    assert_eq!(update.guid, 7);
    assert_eq!(update.field(idx::UNIT_FLAGS), Some(0x0008_0000));
    assert_eq!(update.field(idx::OBJECT_TYPE), None);
}

#[test]
fn power_values_carry_the_power_type_and_each_pool_on_its_own_descriptors() {
    let (opcode, body) = build_power_values(
        7,
        Some(0x0100_0B04),
        &[
            PowerFields {
                power_type: 1,
                current: Some(0),
                max: Some(1000),
            },
            PowerFields {
                power_type: 0,
                current: Some(650),
                max: None,
            },
            PowerFields {
                power_type: 5,
                current: Some(9),
                max: Some(9),
            },
        ],
    );
    assert_eq!(opcode, SMSG_UPDATE_OBJECT_OPCODE);
    let updates = crate::codec::values_mask::parse_values_updates(&body);
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].guid, 7);
    assert_eq!(
        updates[0].fields,
        [(23, 650), (24, 0), (30, 1000), (36, 0x0100_0B04)],
        "POWER1 23, POWER2 24, MAXPOWER2 30 and UNIT_FIELD_BYTES_0 36; no sixth pool"
    );
    assert_no_object_type(&body);
}

#[test]
fn swing_time_values_carry_each_changed_hand_on_its_own_descriptor() {
    let (opcode, body) = build_swing_time_values(7, Some(2600), Some(1400));
    assert_eq!(opcode, SMSG_UPDATE_OBJECT_OPCODE);
    let updates = crate::codec::values_mask::parse_values_updates(&body);
    assert_eq!(updates[0].guid, 7);
    assert_eq!(updates[0].fields, [(126, 2600), (127, 1400)]);
    let (_, main_only) = build_swing_time_values(7, Some(1500), None);
    let updates = crate::codec::values_mask::parse_values_updates(&main_only);
    assert_eq!(updates[0].fields, [(126, 1500)]);
    assert_no_object_type(&body);
}

#[test]
fn target_values_is_unit_only_no_object_type() {
    let update = sent_raw(&build_target_values(1, 555));
    assert_eq!(update.guid, 1);
    assert_eq!(update.field(idx::UNIT_TARGET), Some(555));
    assert_eq!(update.field(idx::UNIT_TARGET + 1), Some(0));
    assert_eq!(update.field(idx::OBJECT_TYPE), None);
}

#[test]
fn player_ammo_id_values_is_player_only_no_object_type() {
    let update = sent_raw(&build_player_ammo_id_values(1, 2512));
    assert_eq!(update.field(idx::PLAYER_AMMO_ID), Some(2512));
    assert_eq!(update.field(idx::OBJECT_TYPE), None);
}

#[test]
fn self_res_spell_values_sets_only_field_1224() {
    let (_, body) = build_self_res_spell_values(1, 3026);
    let mut tail = vec![39u8];
    tail.extend(std::iter::repeat_n(0u8, 38 * 4));
    tail.extend([0x00, 0x01, 0x00, 0x00]);
    tail.extend([0xD2, 0x0B, 0x00, 0x00]);
    assert!(
        body.ends_with(&tail),
        "the VALUES mask must carry field 1224 alone; tail was {:02x?}",
        &body[body.len().saturating_sub(tail.len())..]
    );

    let (_, cleared) = build_self_res_spell_values(1, 0);
    tail.truncate(tail.len() - 4);
    tail.extend([0x00; 4]);
    assert!(cleared.ends_with(&tail), "spell 0 clears the field");
}

#[test]
fn player_xp_values_carries_xp_and_next_level_no_object_type() {
    let update = sent_raw(&build_player_xp_values(1, Some(450), Some(1000)));
    assert_eq!(update.field(idx::PLAYER_XP), Some(450));
    assert_eq!(update.field(idx::PLAYER_NEXT_LEVEL_XP), Some(1000));
    assert_eq!(update.field(idx::OBJECT_TYPE), None);
}

#[test]
fn player_xp_values_leaves_an_unchanged_next_level_unset() {
    let update = sent_raw(&build_player_xp_values(1, Some(110), None));
    assert_eq!(update.field(idx::PLAYER_XP), Some(110));
    assert_eq!(update.field(idx::PLAYER_NEXT_LEVEL_XP), None);
}

#[test]
fn item_values_clamps_zero_stack_count_to_one_and_carries_durability() {
    let update = sent_raw(&build_item_values(1, Some(0), Some(15)));
    assert_eq!(
        update.field(idx::ITEM_STACK_COUNT),
        Some(1),
        "a zero stack count must clamp to 1"
    );
    assert_eq!(update.field(idx::ITEM_DURABILITY), Some(15));
    assert_eq!(update.field(idx::OBJECT_TYPE), None);
    assert_eq!(
        sent_raw(&build_item_values(1, Some(5), Some(15))).field(idx::ITEM_STACK_COUNT),
        Some(5)
    );
}

#[test]
fn container_slot_values_computes_the_field_index_from_the_bag_slot() {
    let (bag_guid, item_guid) = (0x4000_0000_0000_0001u64, 0x4000_0000_0000_0099u64);
    let update = sent_raw(&build_container_slot_values(bag_guid, 2, item_guid));
    assert_eq!(
        update.fields.into_iter().collect::<Vec<_>>(),
        [(54, 0x99), (55, 0x4000_0000)],
        "slot 2 must set field index 54 (CONTAINER_FIELD_SLOT_1 + 2*2)"
    );
    let cleared = sent_raw(&build_container_slot_values(bag_guid, 2, 0));
    assert_eq!(
        cleared.fields.into_iter().collect::<Vec<_>>(),
        [(54, 0), (55, 0)]
    );
}

#[test]
fn inv_slot_values_sets_the_slot_pointer_or_none_for_an_invalid_slot() {
    let item_guid = lyracore_shared::guid::compose(lyracore_shared::guid::ITEM, (1 << 8) | 23);
    // PLAYER_FIELD_INV_SLOT_HEAD 486 plus two words for each slot; slot 23 is the backpack's first.
    let backpack = 486 + 23 * 2;
    let update = sent_raw(&build_inv_slot_values(1, 23, item_guid).expect("slot 23 is valid"));
    assert_eq!(
        (update.field(backpack), update.field(backpack + 1)),
        (Some(item_guid as u32), Some((item_guid >> 32) as u32))
    );
    let cleared = sent_raw(&build_inv_slot_values(1, 23, 0).unwrap());
    assert_eq!(
        (cleared.field(backpack), cleared.field(backpack + 1)),
        (Some(0), Some(0))
    );
    assert!(build_inv_slot_values(1, 113, item_guid).is_none());
    assert!(build_inv_slot_values(1, 255, item_guid).is_none());
}

#[test]
fn aura_duration_carries_the_slot_and_remaining_window() {
    let msg = build_aura_duration(3, 12_000);
    assert_eq!(msg.aura_slot, 3);
    assert_eq!(msg.aura_duration, 12_000);
    let mut buf = Vec::new();
    msg.write_unencrypted_server(&mut buf).unwrap();
    assert!(!buf.is_empty());
}

fn assert_sheet_values_projection(stats: SheetStatsValues, expected: (i32, f32, f32)) {
    let update = sent_raw(&build_sheet_stats_values(1, &stats));
    assert_eq!(update.field(idx::UNIT_ATTACK_POWER), Some(50));
    assert_eq!(update.float(idx::UNIT_MINDAMAGE), Some(11.0));
    assert_eq!(update.float(idx::UNIT_MAXDAMAGE), Some(13.0));
    assert_eq!(
        update.field(idx::UNIT_RANGED_ATTACK_POWER),
        Some(expected.0 as u32)
    );
    assert_eq!(update.field(idx::UNIT_RANGED_ATTACK_POWER_MODS), Some(0));
    assert_eq!(update.float(idx::UNIT_MINRANGEDDAMAGE), Some(expected.1));
    assert_eq!(update.float(idx::UNIT_MAXRANGEDDAMAGE), Some(expected.2));
}

#[test]
fn sheet_values_carry_the_same_melee_and_ranged_projection() {
    assert_sheet_values_projection(ranged_sheet_stats(30, 14, 18), (30, 14.0, 18.0));
}

#[test]
fn sheet_values_carry_a_negative_base_and_the_attack_power_multipliers() {
    let mut stats = ranged_sheet_stats(-9, 0, 0);
    stats.attack_power = -5;
    stats.ap_multiplier = 0.1;
    stats.ranged_ap_multiplier = 0.25;
    let update = sent_raw(&build_sheet_stats_values(1, &stats));
    assert_eq!(update.field(idx::UNIT_ATTACK_POWER), Some(-5i32 as u32));
    assert_eq!(
        update.field(idx::UNIT_RANGED_ATTACK_POWER),
        Some(-9i32 as u32)
    );
    assert_eq!(update.float(idx::UNIT_ATTACK_POWER_MULTIPLIER), Some(0.1));
    assert_eq!(
        update.float(idx::UNIT_RANGED_ATTACK_POWER_MULTIPLIER),
        Some(0.25)
    );
}

#[test]
fn sheet_values_carry_the_private_ranged_attack_time_when_known() {
    let unknown = sent_raw(&build_sheet_stats_values(1, &ranged_sheet_stats(0, 0, 0)));
    assert_eq!(unknown.field(idx::UNIT_RANGEDATTACKTIME), None);
    let mut stats = ranged_sheet_stats(0, 0, 0);
    stats.ranged_attack_time_ms = 2_158;
    let update = sent_raw(&build_sheet_stats_values(1, &stats));
    assert_eq!(update.field(idx::UNIT_RANGEDATTACKTIME), Some(2_158));
}

#[test]
fn track_hidden_preserves_pet_logout_release_combo_bars_and_rank() {
    let mut bytes = PlayerFieldBytes {
        controlling_pet: true,
        aura_flags: 0,
        track_stealthed: true,
        logging_out: true,
        release_timer: true,
        combo_points: 2,
        action_bars: 3,
        highest_honor_rank: 9,
    };
    for (tracking, word) in [(true, 0x0903020f), (false, 0x0903020d)] {
        bytes.track_stealthed = tracking;
        let update = sent_raw(&build_player_field_bytes_values(1, bytes));
        assert_eq!(update.field(idx::PLAYER_FIELD_BYTES), Some(word));
    }
}

#[test]
fn equipment_sheet_changes_send_tracking_and_avoidance_and_clear_removed_bonuses() {
    let old = ranged_sheet_stats(0, 0, 0);
    let mut new = ranged_sheet_stats(0, 0, 0);
    new.track_creatures = 16;
    new.track_resources = 64;
    new.block_pct = 6.0;
    new.dodge_pct = 7.25;
    new.parry_pct = 8.0;
    let update = sent_raw(&build_sheet_change_values(1, &old, &new, None).unwrap());
    assert_eq!(update.field(0x450), Some(16));
    assert_eq!(update.field(0x451), Some(64));
    assert_eq!(update.float(0x452), Some(6.0));
    assert_eq!(update.float(0x453), Some(7.25));
    assert_eq!(update.float(0x454), Some(8.0));
    let removed = sent_raw(&build_sheet_change_values(1, &new, &old, None).unwrap());
    for field in 0x450..=0x454 {
        assert_eq!(removed.field(field), Some(0));
    }
}

#[test]
fn spell_7598_updates_both_melee_and_ranged_crit_fields() {
    let mut stats = ranged_sheet_stats(180, 48, 68);
    stats.crit_pct = 7.0;
    stats.ranged_crit_pct = 7.0;
    let update = sent_raw(&build_sheet_stats_values(1, &stats));
    assert_eq!(update.float(idx::PLAYER_CRIT_PERCENTAGE), Some(7.0));
    assert_eq!(update.float(idx::PLAYER_RANGED_CRIT_PERCENTAGE), Some(7.0));
}

#[test]
fn a_sheet_change_carries_only_the_changed_fields_and_the_ammunition() {
    let old = ranged_sheet_stats(30, 14, 18);
    assert!(build_sheet_change_values(1, &old, &old, None).is_none());
    let new = ranged_sheet_stats(30, 15, 20);
    let update = sent_raw(&build_sheet_change_values(1, &old, &new, Some(2512)).unwrap());
    assert_eq!(update.float(idx::UNIT_MINRANGEDDAMAGE), Some(15.0));
    assert_eq!(update.float(idx::UNIT_MAXRANGEDDAMAGE), Some(20.0));
    assert_eq!(update.field(idx::PLAYER_AMMO_ID), Some(2512));
    assert_eq!(update.field(idx::UNIT_RANGED_ATTACK_POWER), None);
    assert_eq!(update.field(idx::UNIT_ATTACK_POWER), None);
}

#[test]
fn sheet_values_carry_a_flat_wand_projection() {
    assert_sheet_values_projection(ranged_sheet_stats(0, 8, 12), (0, 8.0, 12.0));
}

#[test]
fn creature_pose_values_carry_only_the_fields_they_are_given() {
    let both = sent_raw(&build_creature_pose_values(0x1234, Some(3), Some(233)));
    assert_eq!(both.field(idx::UNIT_BYTES_1), Some(3));
    assert_eq!(both.field(idx::UNIT_NPC_EMOTESTATE), Some(233));
    let stood_up = sent_raw(&build_creature_pose_values(0x1234, Some(0), None));
    assert_eq!(stood_up.field(idx::UNIT_BYTES_1), Some(0));
    assert_eq!(stood_up.field(idx::UNIT_NPC_EMOTESTATE), None);
    let cleared = sent_raw(&build_creature_pose_values(0x1234, None, Some(0)));
    assert_eq!(cleared.field(idx::UNIT_BYTES_1), None);
    assert_eq!(cleared.field(idx::UNIT_NPC_EMOTESTATE), Some(0));
}

#[test]
fn mount_display_values_carries_the_display_it_is_given() {
    for display in [1147u32, 0] {
        assert_eq!(
            sent_raw(&build_mount_display_values(0x1234, display)).field(idx::UNIT_MOUNTDISPLAYID),
            Some(display)
        );
    }
}

#[test]
fn display_values_carries_only_the_current_appearance() {
    for display in [1825u32, 49] {
        let update = sent_raw(&build_display_values(0x1234, display));
        assert_eq!(update.guid, 0x1234);
        assert_eq!(
            update.fields.into_iter().collect::<Vec<_>>(),
            [(131, display)]
        );
    }
}

// Build 5875: UNIT_FIELD_BOUNDINGRADIUS 129, UNIT_FIELD_COMBATREACH 130.
#[test]
fn model_extents_values_carry_the_bounding_radius_and_combat_reach_in_yards() {
    let extents = crate::codec::ModelExtents {
        bounding_radius: 0.306,
        combat_reach: 1.5,
    };
    let update = sent_raw(&build_model_extents_values(0x1234, extents));
    assert_eq!(update.guid, 0x1234);
    assert_eq!(
        update.fields.into_iter().collect::<Vec<_>>(),
        [(129, 0.306f32.to_bits()), (130, 1.5f32.to_bits())]
    );
}

#[test]
fn a_peer_main_hand_update_matches_a_fresh_create_after_login_recovery() {
    use crate::codec::{build_peer_create_object, EntityView};
    let player = EntityView {
        guid: 1,
        type_mask: lyracore_shared::constants::type_mask::PLAYER,
        unit_bytes_0: lyracore_shared::packing::unit_bytes_0(1, 1, 0, 1),
        hidden_energy: 100,
        ..Default::default()
    };
    let initial = build_peer_create_object(&player, &[worn_item(15, 1, 25, 0)]).unwrap();
    let mut client: std::collections::BTreeMap<_, _> = initial.sent_fields().into_iter().collect();
    assert_eq!(client[&440], 25);
    for gear in [vec![], vec![worn_item(15, 2, 12282, 0)]] {
        let item = gear.first().cloned().unwrap_or_default();
        client.extend(sent_raw(&build_visible_item_values(1, 15, &item).unwrap()).fields);
        let fresh = build_peer_create_object(&player, &gear).unwrap();
        for field in [26, 440] {
            assert_eq!(client[&field], fresh.field_value(field));
        }
    }
}

#[test]
fn visible_item_values_render_and_clear_equipment_slots_only() {
    let sword = ItemInstanceView {
        random_property_id: 117,
        ..worn_item(15, 1, 25, 0)
    };
    // PLAYER_VISIBLE_ITEM_1_CREATOR 258 and twelve words per slot: entry at 2, properties at 10.
    let mainhand = 258 + 15 * 12;
    let update = sent_raw(&build_visible_item_values(1, 15, &sword).expect("slot 15 is equipment"));
    assert_eq!(update.field(mainhand + 10), Some(117));
    assert_eq!(
        update.field(mainhand + 2),
        Some(25),
        "the mainhand VISIBLE_ITEM must carry the equipped entry"
    );
    let cleared =
        sent_raw(&build_visible_item_values(1, 15, &ItemInstanceView::default()).unwrap());
    assert_eq!(cleared.field(mainhand + 2), Some(0));
    assert_eq!(
        (cleared.field(mainhand + 3), cleared.field(mainhand + 4)),
        (Some(0), Some(0)),
        "an unequip clears the enchant words too"
    );
    assert!(build_visible_item_values(1, 23, &sword).is_none());
    assert!(build_visible_item_values(1, 19, &sword).is_none());
    assert!(build_visible_item_values(1, 120, &sword).is_none());
}

#[test]
fn visible_item_values_carry_the_permanent_enchant_in_the_first_enchant_word() {
    let bracer = worn_item(8, 1, 25, 823);
    let wrist = 258 + 8 * 12;
    let update = sent_raw(&build_visible_item_values(1, 8, &bracer).expect("slot 8 is equipment"));
    assert_eq!(update.field(wrist + 2), Some(25));
    assert_eq!(
        (update.field(wrist + 3), update.field(wrist + 4)),
        (Some(823), Some(0)),
        "slot 0 is permanent, slot 1 temporary"
    );
    assert_eq!(
        update.field(idx::OBJECT_TYPE),
        None,
        "OBJECT_FIELD_TYPE must stay off the partial update"
    );
    assert_eq!(
        update.fields.values().filter(|&&word| word == 823).count(),
        1
    );
}

#[test]
fn item_enchantment_values_set_only_the_first_enchantment_word() {
    let update = sent_raw(&build_item_enchantment_values(0x4000_0000_0000_0007, 823));
    assert_eq!(
        update.fields.into_iter().collect::<Vec<_>>(),
        [(22, 823)],
        "only ITEM_FIELD_ENCHANTMENT is written, never OBJECT_FIELD_TYPE"
    );
}

#[test]
fn demoralizing_shouts_negative_attack_power_is_signed_on_the_wire() {
    let mut stats = ranged_sheet_stats(0, 0, 0);
    stats.ap_modifiers = u32::from((-35i16) as u16) << 16;
    assert_eq!(
        sent_raw(&build_sheet_stats_values(1, &stats)).field(idx::UNIT_ATTACK_POWER_MODS),
        Some(0xFFDD_0000)
    );
}

#[test]
fn school_damage_values_preserve_signed_bonuses_and_float_multipliers_without_type() {
    let mut values = DamageBonusValues::default();
    values.positive[2] = 20;
    values.negative[0] = -3;
    values.percent[0] = 1.3;
    let (_, body) = build_damage_bonus_values(1, &values);
    let updates = crate::codec::values_mask::parse_values_updates(&body);
    let fields = &updates[0].fields;
    assert!(!fields.iter().any(|(index, _)| *index == 2));
    assert!(fields.contains(&(1203, 20)));
    assert!(fields.contains(&(1208, (-3i32) as u32)));
    assert!(fields.contains(&(1215, 1.3f32.to_bits())));
    assert!(fields.contains(&(1221, 1.0f32.to_bits())));
}

#[test]
fn power_cost_values_carry_a_signed_flat_cost_and_a_multiplier_offset_by_school() {
    let mut values = PowerCostValues::default();
    values.modifier[6] = -500;
    values.multiplier[1] = -1.0;
    let (_, body) = build_power_cost_values(1, &values);
    let updates = crate::codec::values_mask::parse_values_updates(&body);
    let fields = &updates[0].fields;
    assert!(!fields.iter().any(|(index, _)| *index == 2));
    assert!(fields.contains(&(179, (-500i32) as u32)));
    assert!(fields.contains(&(173, 0)));
    assert!(fields.contains(&(181, (-1.0f32).to_bits())));
    assert!(fields.contains(&(180, 0.0f32.to_bits())));
}

#[test]
fn player_resistance_values_carry_each_schools_total_buff_and_malus_without_type() {
    let mut values = ResistanceValues::default();
    values.total[0] = 60;
    values.total[4] = 25;
    values.buff[0] = 20.0;
    values.buff[2] = 7.0;
    values.malus[6] = -9.0;
    let (_, body) = build_player_resistance_values(1, &values);
    let updates = crate::codec::values_mask::parse_values_updates(&body);
    let fields = &updates[0].fields;
    assert!(!fields.iter().any(|(index, _)| *index == 2));
    assert!(fields.contains(&(155, 60)));
    assert!(fields.contains(&(159, 25)));
    // vmangos sends these floats as `uint32(value)`; build 5875 reads them as integers.
    assert!(fields.contains(&(1187, 20)));
    assert!(fields.contains(&(1189, 7)));
    assert!(fields.contains(&(1200, -9i32 as u32)));
    assert!(fields.contains(&(1194, 0)));
    assert_eq!(fields.len(), 21);
}

#[test]
fn sheet_stat_bonuses_are_integers_in_the_pos_and_neg_stat_fields() {
    let mut stats = ranged_sheet_stats(0, 0, 0);
    stats.agi_bonus = 7;
    stats.spi_bonus = -4;
    let update = sent_raw(&build_sheet_stats_values(1, &stats));
    assert_eq!(update.field(idx::PLAYER_FIELD_POSSTAT0 + 1), Some(7));
    assert_eq!(
        update.field(idx::PLAYER_FIELD_NEGSTAT0 + 4),
        Some(-4i32 as u32)
    );
    assert_eq!(update.field(idx::PLAYER_FIELD_NEGSTAT0 + 1), Some(0));
}

// pet_stables Golden Trace: the owner's field 1222 (PLAYER_FIELD_BYTES) is 1 beside the summon
// link at unstable and 0 at stable; vmangos Unit::SetPet.
#[test]
fn the_owner_pet_link_carries_the_controlling_pet_bit_beside_the_other_bytes() {
    let link = sent_raw(&build_owner_pet_values(
        0x10,
        0xF140_0000_0000_0009,
        PlayerFieldBytes {
            controlling_pet: true,
            combo_points: 2,
            highest_honor_rank: 9,
            ..Default::default()
        },
    ));
    assert_eq!(link.field(idx::UNIT_SUMMON), Some(0x0000_0009));
    assert_eq!(link.field(idx::UNIT_SUMMON + 1), Some(0xF140_0000));
    assert_eq!(link.field(idx::PLAYER_FIELD_BYTES), Some(0x0900_0201));
    let unlinked = sent_raw(&build_owner_pet_values(
        0x10,
        0,
        PlayerFieldBytes::default(),
    ));
    assert_eq!(unlinked.field(idx::PLAYER_FIELD_BYTES), Some(0));
}
