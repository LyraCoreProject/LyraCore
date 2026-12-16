use super::*;
use crate::codec::corpse::{build_corpse_create_object, CorpseView};
use crate::codec::gameobject::{
    build_dynamicobject_create_object, build_gameobject_create_object,
    build_transport_create_object, GameObjectView, TransportView,
};
use crate::codec::item::{build_item_create_object, ItemInstanceView};
use crate::codec::test_fixtures::{
    proficiency, ranged_sheet_stats, sent, sent_raw, worn_item, SentUpdate,
};
use crate::codec::update_mask;
use crate::codec::values::build_sheet_stats_values;
use lyracore_shared::constants::speeds;
use wow_world_messages::vanilla::{Month, ServerMessage, Vector3d, Weekday};

fn self_sent(
    entity: &EntityView,
    inventory: &[ItemInstanceView],
    skills: &[SkillView],
) -> SentUpdate {
    sent(
        &build_self_create_object(entity, &DefenceView::default(), 0, inventory, skills, &[])
            .unwrap()
            .packet(),
    )
}

fn peer_sent(entity: &EntityView, equipment: &[ItemInstanceView]) -> SentUpdate {
    sent(
        &build_peer_create_object(entity, equipment)
            .unwrap()
            .packet(),
    )
}

/// What the client holds in a field: an unsent field stays zero.
fn value(update: &SentUpdate, index: u16) -> u32 {
    update.field(index).unwrap_or(0)
}

const VISIBLE_ITEM_ENTRY: u16 = 2;
const VISIBLE_ITEM_ENCHANTMENT: u16 = 3;

fn visible_item(slot: u16, word: u16) -> u16 {
    idx::PLAYER_VISIBLE_ITEM_1_CREATOR + slot * idx::VISIBLE_ITEM_WORDS + word
}

fn inventory_guid(update: &SentUpdate, slot: u16) -> u64 {
    let field = idx::PLAYER_FIELD_INV_SLOT_HEAD + slot * 2;
    u64::from(value(update, field)) | u64::from(value(update, field + 1)) << 32
}

#[test]
fn a_creature_can_have_no_race_but_a_character_must_have_one() {
    let mut unit = warrior_entity();
    unit.unit_bytes_0 = lyracore_shared::packing::unit_bytes_0(0, 8, 1, 0);
    assert!(build_peer_create_object(&unit, &[]).is_err());
    unit.type_mask = lyracore_shared::constants::type_mask::CREATURE;
    assert_eq!(
        value(&peer_sent(&unit, &[]), idx::UNIT_BYTES_0),
        0x0001_0800
    );
}

#[test]
fn a_new_map_object_beside_a_viewer_uses_create_kind_three() {
    for (name, mut create) in visibility_create_examples()
        .into_iter()
        .filter(|(name, _)| {
            matches!(
                *name,
                "creature" | "gameobject" | "corpse" | "dynamic object"
            )
        })
    {
        create.set_freshness(CreateFreshness::New);
        assert_eq!(sent(&create.packet()).update_type, 3, "{name}");
    }
}

#[test]
fn a_later_sighting_uses_create_kind_two_for_every_world_type() {
    for (name, mut create) in visibility_create_examples() {
        create.set_freshness(CreateFreshness::Known);
        assert_eq!(sent(&create.packet()).update_type, 2, "{name}");
    }
}

fn visibility_create_examples() -> Vec<(&'static str, ObjectCreate)> {
    let player = warrior_entity();
    let creature = EntityView {
        type_mask: 0,
        ..warrior_entity()
    };
    vec![
        (
            "self",
            build_self_create_object(&player, &DefenceView::default(), 0, &[], &[], &[]).unwrap(),
        ),
        ("peer", build_peer_create_object(&player, &[]).unwrap()),
        (
            "creature",
            build_peer_create_object(&creature, &[]).unwrap(),
        ),
        (
            "item",
            build_item_create_object(&ItemInstanceView::default()),
        ),
        (
            "container",
            build_item_create_object(&ItemInstanceView {
                container_slots: 8,
                ..Default::default()
            }),
        ),
        (
            "transport",
            build_transport_create_object(&TransportView::default()),
        ),
        (
            "gameobject",
            build_gameobject_create_object(&GameObjectView::default()),
        ),
        (
            "elevator",
            build_gameobject_create_object(&GameObjectView {
                type_id: lyracore_shared::constants::go_type::ELEVATOR,
                ..Default::default()
            }),
        ),
        (
            "moving transport",
            build_gameobject_create_object(&GameObjectView {
                type_id: lyracore_shared::constants::go_type::MO_TRANSPORT,
                ..Default::default()
            }),
        ),
        ("corpse", build_corpse_create_object(&CorpseView::default())),
        (
            "dynamic object",
            build_dynamicobject_create_object(1, 2, 3, 0.0, 0.0, 0.0, 1.0),
        ),
    ]
}

fn warrior_entity() -> EntityView {
    EntityView {
        guid: 1,
        map_id: 0,
        zone_id: 12,
        x: -8949.95,
        y: -132.493,
        z: 83.5312,
        scale_x: 1.0,
        type_mask: 0x19,
        health: 60,
        max_health: 60,
        power: 0,
        max_power: 1000,
        level: 1,
        run_speed: 7.0,
        faction_template: 1,
        unit_bytes_0: 1 | (1 << 8) | (1 << 24),
        display_id: 49,
        native_display_id: 49,
        ..Default::default()
    }
}

#[test]
fn create_shows_cast_speed_to_the_caster_and_observers() {
    for (speed, shown) in [
        (None, 1.0_f32),
        (Some(0.8), 0.8),
        (Some(0.0009), 0.0),
        (Some(0.001), 0.001),
    ] {
        let caster = EntityView {
            cast_speed: speed,
            ..warrior_entity()
        };
        for create in [self_sent(&caster, &[], &[]), peer_sent(&caster, &[])] {
            assert_eq!(
                create.field(idx::UNIT_MOD_CAST_SPEED),
                Some(shown.to_bits())
            );
        }
    }
}

#[test]
fn a_channel_in_progress_is_visible_to_the_caster_and_new_observers() {
    let caster = EntityView {
        channel: Some(ChannelView {
            object: Some(0xF130_0000_0E00_0001),
            spell_id: 15407,
        }),
        ..warrior_entity()
    };
    for create in [self_sent(&caster, &[], &[]), peer_sent(&caster, &[])] {
        assert_eq!(create.field(idx::UNIT_CHANNEL_OBJECT), Some(0x0E00_0001));
        assert_eq!(
            create.field(idx::UNIT_CHANNEL_OBJECT + 1),
            Some(0xF130_0000)
        );
        assert_eq!(create.field(idx::UNIT_CHANNEL_SPELL), Some(15407));
    }
}

#[test]
fn fresh_character_create_has_no_watched_faction() {
    let create = self_sent(&warrior_entity(), &[], &[]);
    assert_eq!(
        create.field(idx::PLAYER_FIELD_WATCHED_FACTION_INDEX),
        Some(u32::MAX)
    );
}

#[test]
fn character_create_reports_the_free_primary_profession_slots() {
    let skill = |line| SkillView {
        step: 0,
        line,
        current: 1,
        maximum: 75,
        temporary_bonus: 0,
        permanent_bonus: 0,
    };
    for (learned, expected) in [
        (vec![], 2),
        (vec![skill(185), skill(356)], 2),
        (vec![skill(171), skill(185)], 1),
        (vec![skill(171), skill(197), skill(356)], 0),
    ] {
        let create = self_sent(&warrior_entity(), &[], &learned);
        assert_eq!(value(&create, idx::PLAYER_CHARACTER_POINTS2), expected);
    }
}

#[test]
fn rested_balance_is_private_on_create() {
    let entity = EntityView {
        rested_xp: 17,
        ..warrior_entity()
    };
    assert_eq!(value(&self_sent(&entity, &[], &[]), 1175), 17);
    assert_eq!(peer_sent(&entity, &[]).field(1175), None);
}

#[test]
fn character_create_restores_the_private_watched_faction() {
    for index in [-1, 0, 19, 63] {
        let entity = EntityView {
            watched_faction_index: Some(index),
            ..warrior_entity()
        };
        assert_eq!(
            value(
                &self_sent(&entity, &[], &[]),
                idx::PLAYER_FIELD_WATCHED_FACTION_INDEX
            ),
            index as u32
        );
        assert_eq!(
            peer_sent(&entity, &[]).field(idx::PLAYER_FIELD_WATCHED_FACTION_INDEX),
            None
        );
    }
}

#[test]
fn set_faction_standing_raw_sends_the_rep_index_not_the_faction_id() {
    let (opcode, body) = build_set_faction_standing_raw(&[(19, 500)]);
    assert_eq!(opcode, 0x0124);
    assert_eq!(
        body.len(),
        12,
        "count(u32) + rep_index(u32) + standing(u32)"
    );
    assert_eq!(
        u32::from_le_bytes(body[0..4].try_into().unwrap()),
        1,
        "count = 1"
    );
    assert_eq!(
        u32::from_le_bytes(body[4..8].try_into().unwrap()),
        19,
        "the rep-index (19), NOT faction_id 72"
    );
    assert_eq!(
        u32::from_le_bytes(body[8..12].try_into().unwrap()) as i32,
        500,
        "standing survives"
    );
    let (_, neg) = build_set_faction_standing_raw(&[(19, -42000)]);
    assert_eq!(
        u32::from_le_bytes(neg[8..12].try_into().unwrap()) as i32,
        -42000
    );
}

#[test]
fn set_faction_standing_raw_lists_every_faction_in_the_order_given() {
    let (_, body) = build_set_faction_standing_raw(&[(21, 100), (18, -25)]);
    let expected: Vec<u8> = [2, 21, 100, 18, -25]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    assert_eq!(body, expected, "count, then each index and standing");
}

#[test]
fn create_object_builds_unit_for_a_creature() {
    let chicken = EntityView {
        guid: lyracore_shared::guid::creature(620, 1),
        map_id: 0,
        type_mask: lyracore_shared::constants::type_mask::CREATURE,
        entry: 620,
        scale_x: 1.0,
        health: 42,
        max_health: 42,
        level: 1,
        run_speed: 7.0,
        faction_template: 31,
        unit_bytes_0: 0x0101,
        display_id: 304,
        native_display_id: 304,
        ..Default::default()
    };
    let create = peer_sent(&chicken, &[]);
    assert_eq!(create.update_type, 2, "CREATE_OBJECT");
    assert_eq!(create.guid, chicken.guid);
    assert_eq!(create.object_type, Some(3), "TYPEID_UNIT");
    assert_eq!(create.field(idx::OBJECT_TYPE), Some(0x09), "OBJECT | UNIT");
}

#[test]
fn a_create_names_the_charm_and_the_charmer_and_a_creature_charmed_by_a_creature_no_summoner() {
    let guid_at = |update: &SentUpdate, index: u16| {
        u64::from(value(update, index)) | u64::from(value(update, index + 1)) << 32
    };
    let master = lyracore_shared::guid::creature(68, 1);
    let thrall = EntityView {
        guid: lyracore_shared::guid::creature(68, 2),
        type_mask: lyracore_shared::constants::type_mask::CREATURE,
        entry: 68,
        scale_x: 1.0,
        health: 100,
        max_health: 100,
        level: 30,
        run_speed: 7.0,
        unit_bytes_0: 0x0101,
        charmer_guid: master,
        ..Default::default()
    };
    let create = peer_sent(&thrall, &[]);
    assert_eq!(guid_at(&create, idx::UNIT_CHARMEDBY), master);
    assert_eq!(create.field(idx::UNIT_SUMMONEDBY), None);
    assert_eq!(create.field(idx::UNIT_CREATEDBY), None);

    let pet = EntityView {
        owner_guid: 0x15,
        charmer_guid: 0x15,
        ..thrall.clone()
    };
    let create = peer_sent(&pet, &[]);
    assert_eq!(
        (
            guid_at(&create, idx::UNIT_CHARMEDBY),
            guid_at(&create, idx::UNIT_SUMMONEDBY)
        ),
        (0x15, 0x15),
        "a pet under Eyes of the Beast names its owner in both"
    );

    let priest = EntityView {
        charm_guid: thrall.guid,
        ..warrior_entity()
    };
    for create in [peer_sent(&priest, &[]), self_sent(&priest, &[], &[])] {
        assert_eq!(guid_at(&create, idx::UNIT_CHARM), thrall.guid);
        assert_eq!(create.field(idx::UNIT_CHARMEDBY), None);
    }
}

#[test]
fn creature_create_carries_its_virtual_items() {
    let bow = VirtualItemView {
        display_id: 8106,
        class: 2,
        subclass: 2,
        material: 2,
        inventory_type: 15,
        sheath: 2,
    };
    let guard = EntityView {
        guid: lyracore_shared::guid::creature(68, 1),
        type_mask: lyracore_shared::constants::type_mask::CREATURE,
        entry: 68,
        scale_x: 1.0,
        health: 100,
        max_health: 100,
        level: 55,
        run_speed: 7.0,
        unit_bytes_0: 0x0101,
        virtual_items: [VirtualItemView::default(), VirtualItemView::default(), bow],
        ..Default::default()
    };
    let create = peer_sent(&guard, &[]);
    assert_eq!(create.field(39), Some(8106), "ranged display");
    assert_eq!(
        create.field(44),
        Some(u32::from_le_bytes([2, 2, 2, 15])),
        "ranged item info"
    );
    assert_eq!(create.field(45), Some(2), "ranged sheath");
    assert_eq!(create.field(37), None, "the empty main hand is left out");
}

// Build 5875: UNIT_FIELD_BOUNDINGRADIUS 129, UNIT_FIELD_COMBATREACH 130, UNIT_FIELD_BYTES_1 138,
// UNIT_NPC_EMOTESTATE 148.
#[test]
fn creature_create_carries_its_stand_state_emote_state_and_model_extents() {
    let miner = EntityView {
        guid: lyracore_shared::guid::creature(68, 1),
        type_mask: lyracore_shared::constants::type_mask::CREATURE,
        entry: 68,
        scale_x: 1.0,
        health: 100,
        max_health: 100,
        level: 55,
        run_speed: 7.0,
        unit_bytes_0: 0x0101,
        unit_bytes_1: 8,
        emote_state: 233,
        model_extents: Some(ModelExtents {
            bounding_radius: 0.306,
            combat_reach: 1.5,
        }),
        ..Default::default()
    };
    let create = peer_sent(&miner, &[]);
    assert_eq!(create.field(138), Some(8), "kneeling");
    assert_eq!(create.field(148), Some(233));
    assert_eq!(create.field(129), Some(0.306_f32.to_bits()));
    assert_eq!(create.field(130), Some(1.5_f32.to_bits()));

    let plain = EntityView {
        unit_bytes_1: 0,
        emote_state: 0,
        model_extents: None,
        ..miner
    };
    let create = peer_sent(&plain, &[]);
    for field in [129, 130, 138, 148] {
        assert_eq!(create.field(field), None, "field {field}");
    }
}

#[test]
fn a_character_create_carries_its_model_extents_and_dance() {
    let character = EntityView {
        emote_state: 10,
        model_extents: Some(ModelExtents {
            bounding_radius: 0.306,
            combat_reach: 1.5,
        }),
        ..warrior_entity()
    };
    let create = peer_sent(&character, &[]);
    assert_eq!(create.field(129), Some(0.306_f32.to_bits()));
    assert_eq!(create.field(130), Some(1.5_f32.to_bits()));
    assert_eq!(create.field(148), Some(10));
}

// Build 5875: UNIT_FIELD_POWER1 23, UNIT_FIELD_MAXPOWER1 29.
#[test]
fn creature_create_carries_its_mana_and_leaves_out_an_empty_pool() {
    let caster = |power, max_power| EntityView {
        guid: lyracore_shared::guid::creature(474, 1),
        type_mask: lyracore_shared::constants::type_mask::CREATURE,
        entry: 474,
        scale_x: 1.0,
        health: 100,
        max_health: 100,
        power,
        max_power,
        level: 10,
        run_speed: 7.0,
        unit_bytes_0: 0x0101,
        ..Default::default()
    };
    let create = peer_sent(&caster(250, 300), &[]);
    assert_eq!((create.field(23), create.field(29)), (Some(250), Some(300)));
    let without_mana = peer_sent(&caster(0, 0), &[]);
    assert_eq!(
        (without_mana.field(23), without_mana.field(29)),
        (None, None)
    );
}

#[test]
fn creature_create_carries_npc_flags() {
    let vendor = EntityView {
        guid: lyracore_shared::guid::creature(6741, 1),
        map_id: 0,
        type_mask: lyracore_shared::constants::type_mask::CREATURE,
        entry: 6741,
        scale_x: 1.0,
        health: 100,
        max_health: 100,
        level: 30,
        run_speed: 7.0,
        faction_template: 12,
        unit_bytes_0: 0x0101,
        display_id: 2068,
        native_display_id: 2068,
        npc_flags: 0x1 | 0x4,
        ..Default::default()
    };
    assert_eq!(
        peer_sent(&vendor, &[]).field(idx::UNIT_NPC_FLAGS),
        Some(0x1 | 0x4)
    );
    assert_eq!(
        self_sent(&warrior_entity(), &[], &[]).field(idx::UNIT_NPC_FLAGS),
        None
    );
}

#[test]
fn create_object_carries_guid_position_speeds() {
    let e = warrior_entity();
    let create = self_sent(&e, &[], &[]);
    assert_eq!(create.update_type, 3, "CREATE_OBJECT2");
    assert_eq!(create.guid, 1);
    assert_eq!(create.object_type, Some(4), "TYPEID_PLAYER");
    let living = create.living.expect("living block");
    assert_eq!(living.position[0], e.x);
    assert_eq!(living.speeds[5], speeds::TURN_RATE);
    assert_eq!(living.speeds[1], speeds::RUN);
}

#[test]
fn peer_create_uses_existing_object_type_and_unit_movement_flags() {
    for entity in [
        warrior_entity(),
        EntityView {
            type_mask: lyracore_shared::constants::type_mask::CREATURE,
            ..warrior_entity()
        },
    ] {
        let create = peer_sent(&entity, &[]);
        assert_eq!(create.update_type, 2, "an existing peer uses CREATE_OBJECT");
        assert_eq!(create.update_flags, 0x70, "HAS_POSITION, LIVING and ALL");
        assert_eq!(create.living.unwrap().speeds[5], 3.141_594_f32);
    }
}

#[test]
fn flying_create_carries_full_spline_and_elapsed_time_on_the_wire() {
    let mut entity = warrior_entity();
    let nodes = [
        (-100.0, -200.0, 0.0),
        (0.0, 0.0, 0.0),
        (100.0, 200.0, 30.0),
        (200.0, 0.0, 60.0),
        (200.0, 0.0, 60.0),
    ];
    entity.x = 75.0;
    entity.y = 150.0;
    entity.spline = Some(CreateSpline {
        leg: None,
        nodes: nodes.map(|(x, y, z)| Vector3d { x, y, z }).to_vec(),
        time_passed_ms: 12_500,
        duration_ms: 60_000,
        id: 42,
    });

    let living = peer_sent(&entity, &[]).living.unwrap();
    let spline = living.spline.expect("missing CREATE spline");
    assert_eq!((living.position[0], living.position[1]), (75.0, 150.0));
    assert_eq!(spline.flags, 0x0000_0300, "FLYING and RUNMODE");
    assert_eq!(spline.time_passed_ms, 12_500);
    assert_eq!(spline.duration_ms, 60_000);
    assert_eq!(spline.id, 42);
    let nodes = nodes.map(|(x, y, z)| [x, y, z]);
    assert_eq!(&spline.nodes[..4], &nodes[..4]);
    assert_eq!(spline.nodes[4][2], 60.0 + 0.02);
    assert_eq!(spline.final_node, nodes[4]);
}

#[test]
fn flying_create_offsets_consecutive_identical_controls_but_not_the_destination() {
    let mut entity = warrior_entity();
    let nodes = [
        (0.0, 0.0, 0.0),
        (1.0, 1.0, 1.0),
        (1.0, 1.0, 1.0),
        (1.0, 1.0, 1.0),
        (2.0, 2.0, 2.0),
    ];
    entity.spline = Some(CreateSpline {
        leg: None,
        nodes: nodes.map(|(x, y, z)| Vector3d { x, y, z }).to_vec(),
        time_passed_ms: 1,
        duration_ms: 100,
        id: 7,
    });

    let spline = peer_sent(&entity, &[]).living.unwrap().spline.unwrap();
    let nodes = nodes.map(|(x, y, z)| [x, y, z]);
    assert_eq!(spline.nodes[1], nodes[1]);
    assert_eq!(spline.nodes[2][2], 1.0 + 0.02);
    assert_eq!(spline.nodes[3][2], 1.0 + 0.01);
    assert_eq!(spline.nodes[4], nodes[4]);
    assert_eq!(spline.final_node, nodes[4]);
}

#[test]
fn self_player_create_object_carries_player_controlled_unit_flag_on_the_wire() {
    let mut entity = warrior_entity();
    let player_controlled = lyracore_shared::constants::unit_flags::PLAYER_CONTROLLED;
    entity.unit_flags |= player_controlled;
    assert_ne!(
        value(&self_sent(&entity, &[], &[]), idx::UNIT_FLAGS) & player_controlled,
        0,
        "self-player CREATE_OBJECT2 must preserve PLAYER_CONTROLLED"
    );
}

#[test]
fn create_object_uses_exact_entity_run_speed() {
    let mut e = warrior_entity();
    e.run_speed = 7.0 * 1.14286;
    assert_eq!(
        self_sent(&e, &[], &[]).living.unwrap().speeds[1],
        7.0 * 1.14286,
        "template speed retains sub-basis-point precision"
    );
}

#[test]
fn self_and_peer_create_carry_the_self_flag_on_only_the_self_side() {
    let e = warrior_entity();
    assert_eq!(
        self_sent(&e, &[], &[]).update_flags & 0x01,
        0x01,
        "a self CREATE must carry the movement SELF flag"
    );
    assert_eq!(
        peer_sent(&e, &[]).update_flags & 0x01,
        0,
        "a peer CREATE must NOT carry the SELF flag"
    );
}

#[test]
fn warrior_create_carries_skills_and_serializes() {
    let entity = EntityView {
        strength: 23,
        agility: 20,
        stamina: 22,
        intellect: 19,
        spirit: 21,
        ..warrior_entity()
    };
    let defence = DefenceView {
        armor: 75,
        magic_resistances: [1, 2, 3, 4, 5, 6],
    };
    let create = sent(
        &build_self_create_object(&entity, &defence, 2, &[], &[], &[])
            .unwrap()
            .packet(),
    );
    assert_eq!(create.field(idx::PLAYER_CHARACTER_POINTS1), Some(2));
    let tabs = |slot: u16| idx::PLAYER_SKILL_INFO_1_1 + slot * 3;
    assert!((0..128).all(|slot| create.field(tabs(slot)).unwrap_or_default() == 0));
    let fury = SkillView {
        step: 0,
        line: 256,
        current: 1,
        maximum: 1,
        temporary_bonus: 0,
        permanent_bonus: 0,
    };
    let learned = self_sent(&entity, &[], &[fury]);
    assert!(
        (0..128).any(|slot| {
            let field = tabs(slot);
            (learned.field(field), learned.field(field + 1)) == (Some(256), Some(1 << 16 | 1))
        }),
        "learned Fury must anchor the Battle Shout spellbook tab"
    );
    for (offset, stat) in (0..).zip([23, 20, 22, 19, 21]) {
        assert_eq!(create.field(idx::UNIT_STAT0 + offset), Some(stat));
    }
    for (offset, resistance) in (0..).zip([75, 1, 2, 3, 4, 5, 6]) {
        assert_eq!(
            create.field(idx::UNIT_RESISTANCES + offset),
            Some(resistance)
        );
    }
}

#[test]
fn destroy_object_carries_guid() {
    let msg = build_destroy_object(42);
    let mut buf = Vec::new();
    msg.write_unencrypted_server(&mut buf).unwrap();
    match ServerOpcodeMessage::read_unencrypted(&mut buf.as_slice()).unwrap() {
        ServerOpcodeMessage::SMSG_DESTROY_OBJECT(m) => assert_eq!(m.guid.guid(), 42),
        other => panic!("expected SMSG_DESTROY_OBJECT, got {other}"),
    }
}

#[test]
fn player_create_seeds_inventory_slot_descriptor() {
    let item_guid = lyracore_shared::guid::compose(lyracore_shared::guid::ITEM, (1 << 8) | 23);
    let create = self_sent(&warrior_entity(), &[worn_item(23, item_guid, 25, 0)], &[]);
    assert_eq!(
        inventory_guid(&create, 23),
        item_guid,
        "the item must occupy backpack slot 0"
    );
    assert!(
        (0..idx::VISIBLE_ITEM_SLOTS * idx::VISIBLE_ITEM_WORDS)
            .all(|word| create.field(visible_item(0, word)).is_none()),
        "a backpack item must NOT set any equipment VISIBLE_ITEM"
    );
}

#[test]
fn learned_step_changes_the_skill_index_even_when_the_cap_is_unchanged() {
    let raw = SkillView {
        line: 186,
        current: 225,
        maximum: 300,
        ..Default::default()
    };
    let trained = SkillView { step: 4, ..raw };
    let field = idx::PLAYER_SKILL_INFO_1_1;
    let create = |skill| self_sent(&warrior_entity(), &[], &[skill]).field(field);
    assert_eq!(create(raw), Some(186));
    assert_eq!(create(trained), Some(4 << 16 | 186));
    let mut delta = crate::codec::update_mask::UpdateMaskValues::new();
    crate::codec::add_skill_change(&mut delta, 0, raw.slot(), trained.slot());
    assert_eq!(delta.iter().collect::<Vec<_>>(), [(field, 4 << 16 | 186)]);
}

#[test]
fn skill_block_contains_only_supplied_rows() {
    let skill = |line, current| SkillView {
        step: 0,
        line,
        current,
        maximum: 75,
        temporary_bonus: 0,
        permanent_bonus: 0,
    };
    let create = self_sent(
        &warrior_entity(),
        &[],
        &[skill(95, 37), skill(186, 12), skill(999_999, 1)],
    );
    let ranks = |line: u32| {
        (0..21).find_map(|slot| {
            let field = idx::PLAYER_SKILL_INFO_1_1 + slot * 3;
            (create.field(field) == Some(line)).then(|| value(&create, field + 1))
        })
    };
    assert_eq!(
        ranks(95),
        Some(75 << 16 | 37),
        "Defense keeps its saved rank"
    );
    assert_eq!(ranks(186), Some(75 << 16 | 12), "learned Mining appends");
    assert_eq!(
        ranks(185),
        None,
        "the Cooking fixture is gone unless learned"
    );
}

#[test]
fn feed_pet_adds_beast_mastery_after_the_hunters_starting_skills() {
    let line = Skill::BeastMastery.as_int();
    let learned = SkillView {
        step: 0,
        line: u32::from(line),
        current: 60,
        maximum: 60,
        temporary_bonus: 0,
        permanent_bonus: 0,
    };
    // The Dwarf Hunter has twelve starter lines including both languages.
    let mut rows = [44, 46, 51, 95, 98, 101, 111, 162, 163, 183, 414, 415]
        .map(|line| SkillView { line, ..learned })
        .to_vec();
    let before = skill_slot_layout(&rows);
    assert!(before.iter().all(|skill| skill.line != line));
    rows.push(learned);
    let after = skill_slot_layout(&rows);
    assert_eq!(&after[..12], &before);
    let values = crate::codec::values::build_skill_values(9, 12, after[12]).unwrap();
    let update = sent_raw(&values);
    assert_eq!(update.field(754), Some(50));
    assert_eq!(update.field(755), Some(60 << 16 | 60));
}

#[test]
fn skill_values_carry_the_temporary_bonus_low_and_the_permanent_bonus_high() {
    let layout = skill_slot_layout(&[SkillView {
        step: 0,
        line: 43,
        current: 1,
        maximum: 5,
        temporary_bonus: -100,
        permanent_bonus: 5,
    }]);
    let slot = layout.iter().position(|skill| skill.line == 43).unwrap();
    let values = crate::codec::values::build_skill_values(0x9, slot as u8, layout[slot]).unwrap();
    // PLAYER_SKILL_INFO_1_1 is field 718; each slot holds line, ranks and bonuses.
    let bonuses = 718 + 3 * slot as u16 + 2;
    assert_eq!(
        sent_raw(&values).field(bonuses),
        Some((5 << 16) | u32::from(-100i16 as u16))
    );
}

#[test]
fn create_object_carries_the_sheath_state_for_player_and_creature() {
    let mut e = warrior_entity();
    e.unit_bytes_2 = 0xAB_CD_EF_01;
    assert_eq!(
        self_sent(&e, &[], &[]).field(idx::UNIT_BYTES_2),
        Some(0xAB_CD_EF_01),
        "player CREATE must carry UNIT_FIELD_BYTES_2 with the sheath state in byte 0"
    );

    let mut c = warrior_entity();
    c.type_mask = lyracore_shared::constants::type_mask::CREATURE;
    c.unit_bytes_2 = 1;
    assert_eq!(
        peer_sent(&c, &[]).field(idx::UNIT_BYTES_2),
        Some(1),
        "creature CREATE must carry the sheath state too"
    );
}

#[test]
fn player_create_equips_mainhand_renders_visible_item() {
    let item_guid = lyracore_shared::guid::compose(lyracore_shared::guid::ITEM, (1 << 8) | 15);
    let create = self_sent(&warrior_entity(), &[worn_item(15, item_guid, 25, 0)], &[]);
    assert_eq!(
        inventory_guid(&create, 15),
        item_guid,
        "the weapon must occupy the main-hand equipment slot"
    );
    assert_eq!(
        create.field(visible_item(15, VISIBLE_ITEM_ENTRY)),
        Some(25),
        "VISIBLE_ITEM must carry the item entry (drives the model)"
    );
}

#[test]
fn login_sequence_dedupes_known_spells_and_builds_the_action_bar() {
    let msgs = login_sequence_messages(
        &warrior_entity(),
        &[6603, 100, 100, 200],
        &[],
        &[(0, 6603, 0), (1, 100, 0), (2, 200, 0)],
        WorldEntry::FreshLogin,
        1_781_524_800,
    )
    .unwrap();
    let spells = msgs
        .iter()
        .find_map(|m| match m {
            ServerOpcodeMessage::SMSG_INITIAL_SPELLS(s) => Some(s),
            _ => None,
        })
        .expect("SMSG_INITIAL_SPELLS must be in the sequence");
    let ids: Vec<u16> = spells.initial_spells.iter().map(|s| s.spell_id).collect();
    assert_eq!(
        ids,
        vec![6603, 100, 200],
        "duplicates of ATTACK_SPELL and a learned id must be deduped"
    );

    let bar = msgs
        .iter()
        .find_map(|m| match m {
            ServerOpcodeMessage::SMSG_ACTION_BUTTONS(b) => Some(b),
            _ => None,
        })
        .expect("SMSG_ACTION_BUTTONS must be in the sequence");
    assert_eq!(&bar.data[0..3], &[6603, 100, 200]);
    assert!(
        bar.data[3..].iter().all(|&b| b == 0),
        "unused action-bar slots stay zero"
    );
}

#[test]
fn login_sequence_sends_verify_world_at_fresh_login_only() {
    let fresh = login_sequence_messages(
        &warrior_entity(),
        &[],
        &[],
        &[],
        WorldEntry::FreshLogin,
        1_781_524_800,
    )
    .unwrap();
    assert!(
        matches!(
            fresh.first(),
            Some(ServerOpcodeMessage::SMSG_LOGIN_VERIFY_WORLD(_))
        ),
        "a fresh login's sequence must START with SMSG_LOGIN_VERIFY_WORLD"
    );

    let port = login_sequence_messages(
        &warrior_entity(),
        &[],
        &[],
        &[],
        WorldEntry::WorldPort,
        1_781_524_800,
    )
    .unwrap();
    assert!(
        !port
            .iter()
            .any(|m| matches!(m, ServerOpcodeMessage::SMSG_LOGIN_VERIFY_WORLD(_))),
        "a world-port re-entry must never resend SMSG_LOGIN_VERIFY_WORLD"
    );
}

#[test]
fn world_port_sends_only_the_map_entry_packets_in_reference_order() {
    use ServerOpcodeMessage::*;
    let port = login_sequence_messages(
        &warrior_entity(),
        &[],
        &[],
        &[],
        WorldEntry::WorldPort,
        1_781_524_800,
    )
    .unwrap();
    assert!(matches!(
        port.as_slice(),
        [
            SMSG_SET_REST_START(_),
            SMSG_BINDPOINTUPDATE(_),
            SMSG_TUTORIAL_FLAGS(_),
            SMSG_INITIAL_SPELLS(_),
            SMSG_ACTION_BUTTONS(_),
            SMSG_INITIALIZE_FACTIONS(_),
            SMSG_LOGIN_SETTIMESPEED(_),
        ]
    ));
}

#[test]
fn login_sequence_caps_the_action_bar_at_120_slots_but_not_the_spellbook() {
    let learned: Vec<u32> = (1000..1130).collect();
    let msgs = login_sequence_messages(
        &warrior_entity(),
        &learned,
        &[],
        &learned
            .iter()
            .enumerate()
            .map(|(index, id)| (index as u8, *id, 0))
            .collect::<Vec<_>>(),
        WorldEntry::FreshLogin,
        1_781_524_800,
    )
    .unwrap();
    let spells = msgs
        .iter()
        .find_map(|m| match m {
            ServerOpcodeMessage::SMSG_INITIAL_SPELLS(s) => Some(s),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        spells.initial_spells.len(),
        131,
        "ATTACK_SPELL + all 130 learned spells must be known"
    );

    let bar = msgs
        .iter()
        .find_map(|m| match m {
            ServerOpcodeMessage::SMSG_ACTION_BUTTONS(b) => Some(b),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        bar.data.len(),
        120,
        "the action-bar array is fixed at 120 slots"
    );
    assert_eq!(bar.data[0], 1000);
    assert_eq!(bar.data[119], 1119);
}

#[test]
fn login_sequence_folds_reputation_by_index_and_ignores_out_of_range_slots() {
    // FactionFlags: 0x01 visible, 0x02 at war, 0x14 hidden and peace forced.
    let reps = [(5, 100, 0x14), (63, -250, 0x03), (64, 999, 0x01)];
    let msgs = login_sequence_messages(
        &warrior_entity(),
        &[],
        &reps,
        &[],
        WorldEntry::FreshLogin,
        1_781_524_800,
    )
    .unwrap();
    let factions = msgs
        .iter()
        .find_map(|m| match m {
            ServerOpcodeMessage::SMSG_INITIALIZE_FACTIONS(f) => Some(f),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        factions.factions.len(),
        64,
        "the client's fixed 64-slot rep array"
    );
    assert_eq!(factions.factions[5].standing, 100);
    assert_eq!(
        factions.factions[63].standing as i32, -250,
        "a negative standing bit-cast through u32"
    );
    assert_eq!(factions.factions[63].flag.as_int(), 0x03);
    assert_eq!(
        factions.factions[5].flag.as_int(),
        0x14,
        "each slot carries its flag byte as given"
    );
    for i in (0..64).filter(|&i| i != 5 && i != 63) {
        assert_eq!(
            factions.factions[i].standing, 0,
            "slot {i} must stay at the default 0 standing"
        );
        assert_eq!(factions.factions[i].flag.as_int(), 0, "slot {i} flags");
    }
}

#[test]
fn both_login_packets_preserve_a_cleared_bar_with_known_spells() {
    let msgs = login_sequence_messages(
        &warrior_entity(),
        &[100, 200],
        &[],
        &[],
        WorldEntry::FreshLogin,
        1_781_524_800,
    )
    .unwrap();
    let bars: Vec<_> = msgs
        .iter()
        .filter_map(|message| match message {
            ServerOpcodeMessage::SMSG_ACTION_BUTTONS(bar) => Some(&bar.data),
            _ => None,
        })
        .collect();
    assert_eq!(bars.len(), 2);
    assert!(bars.iter().all(|bar| **bar == [0; 120]));
}

#[test]
fn login_sequence_builds_the_bar_from_imported_player_actions_packing_the_type_byte() {
    let rows = [(0u8, 6603u32, 0u8), (1u8, 78u32, 0u8), (5u8, 1234u32, 4u8)];
    let msgs = login_sequence_messages(
        &warrior_entity(),
        &[100, 200],
        &[],
        &rows,
        WorldEntry::FreshLogin,
        1_781_524_800,
    )
    .unwrap();
    let bar = msgs
        .iter()
        .find_map(|m| match m {
            ServerOpcodeMessage::SMSG_ACTION_BUTTONS(b) => Some(b),
            _ => None,
        })
        .expect("SMSG_ACTION_BUTTONS must be in the sequence");
    assert_eq!(bar.data[0], 6603);
    assert_eq!(bar.data[1], 78);
    assert_eq!(bar.data[5], 1234 | (4 << 24));
    for slot in [2usize, 3, 4, 6, 7, 119] {
        assert_eq!(
            bar.data[slot], 0,
            "slot {slot} must stay 0 when imported actions exist"
        );
    }
}

#[test]
fn login_sequence_drops_an_out_of_range_imported_button() {
    let rows = [(255u8, 999u32, 0u8)];
    let msgs = login_sequence_messages(
        &warrior_entity(),
        &[],
        &[],
        &rows,
        WorldEntry::FreshLogin,
        1_781_524_800,
    )
    .unwrap();
    let bar = msgs
        .iter()
        .find_map(|m| match m {
            ServerOpcodeMessage::SMSG_ACTION_BUTTONS(b) => Some(b),
            _ => None,
        })
        .unwrap();
    assert!(
        bar.data.iter().all(|&b| b == 0),
        "an out-of-range button must be dropped silently"
    );
}

#[test]
fn create_object_carries_stored_melee_and_ranged_sheet_projection() {
    let e = EntityView {
        level: 10,
        strength: 20,
        base_attack_time_ms: 2800,
        sheet_ap_base: 50,
        sheet_dmg_min: 11.0,
        sheet_dmg_max: 13.0,
        sheet_ranged_ap: 30,
        sheet_ranged_dmg_min: 14.0,
        sheet_ranged_dmg_max: 18.0,
        ..warrior_entity()
    };
    let create = self_sent(&e, &[], &[]);
    assert_eq!(create.field(idx::UNIT_ATTACK_POWER), Some(50));
    assert_eq!(create.float(idx::UNIT_MINDAMAGE), Some(11.0));
    assert_eq!(create.float(idx::UNIT_MAXDAMAGE), Some(13.0));
    assert_eq!(create.field(idx::UNIT_RANGED_ATTACK_POWER), Some(30));
    assert_eq!(value(&create, idx::UNIT_RANGED_ATTACK_POWER_MODS), 0);
    assert_eq!(create.float(idx::UNIT_MINRANGEDDAMAGE), Some(14.0));
    assert_eq!(create.float(idx::UNIT_MAXRANGEDDAMAGE), Some(18.0));
}

#[test]
fn create_object_carries_a_negative_base_and_the_attack_power_multipliers() {
    let e = EntityView {
        sheet_ap_base: -5,
        sheet_ranged_ap: -9,
        sheet_ap_multiplier: 0.1,
        sheet_ranged_ap_multiplier: 0.25,
        ..warrior_entity()
    };
    let create = self_sent(&e, &[], &[]);
    assert_eq!(create.field(idx::UNIT_ATTACK_POWER), Some(-5i32 as u32));
    assert_eq!(
        create.field(idx::UNIT_RANGED_ATTACK_POWER),
        Some(-9i32 as u32)
    );
    assert_eq!(create.float(idx::UNIT_ATTACK_POWER_MULTIPLIER), Some(0.1));
    assert_eq!(
        create.float(idx::UNIT_RANGED_ATTACK_POWER_MULTIPLIER),
        Some(0.25)
    );
}

#[test]
fn create_object_leaves_a_zero_attack_power_multiplier_unset() {
    let create = self_sent(&warrior_entity(), &[], &[]);
    assert_eq!(create.field(idx::UNIT_ATTACK_POWER_MULTIPLIER), None);
    assert_eq!(create.field(idx::UNIT_RANGED_ATTACK_POWER_MULTIPLIER), None);
}

#[test]
fn create_object_carries_a_zero_stored_sheet_projection() {
    let create = self_sent(&warrior_entity(), &[], &[]);
    assert_eq!(value(&create, idx::UNIT_ATTACK_POWER), 0);
    assert_eq!(value(&create, idx::UNIT_MINDAMAGE), 0.0f32.to_bits());
    assert_eq!(value(&create, idx::UNIT_MAXDAMAGE), 0.0f32.to_bits());
    assert_eq!(
        create.float(idx::PLAYER_FIELD_MOD_DAMAGE_DONE_PCT),
        Some(1.0),
        "the paperdoll divides damage by this multiplier"
    );
}

#[test]
fn create_object_carries_a_flat_wand_projection() {
    let e = EntityView {
        sheet_ranged_dmg_min: 8.0,
        sheet_ranged_dmg_max: 12.0,
        ..warrior_entity()
    };
    let create = self_sent(&e, &[], &[]);
    assert_eq!(value(&create, idx::UNIT_RANGED_ATTACK_POWER), 0);
    assert_eq!(create.float(idx::UNIT_MINRANGEDDAMAGE), Some(8.0));
    assert_eq!(create.float(idx::UNIT_MAXRANGEDDAMAGE), Some(12.0));
}

#[test]
fn active_taxi_mount_is_present_in_the_player_create_mask() {
    let mut entity = warrior_entity();
    entity.mount_display_id = 1147;
    entity.unit_flags |= lyracore_shared::constants::unit_flags::TAXI_FLIGHT;

    let create = self_sent(&entity, &[], &[]);
    assert_eq!(create.field(idx::UNIT_MOUNTDISPLAYID), Some(1147));
    assert_eq!(create.field(idx::UNIT_FLAGS), Some(entity.unit_flags));
    assert_eq!(
        self_sent(&warrior_entity(), &[], &[]).field(idx::UNIT_MOUNTDISPLAYID),
        None
    );
}

#[test]
fn a_land_mount_display_is_present_in_the_peer_create_mask() {
    let mut entity = warrior_entity();
    entity.mount_display_id = 1147;
    for (viewer, create) in [
        ("peer", peer_sent(&entity, &[])),
        ("self", self_sent(&entity, &[], &[])),
    ] {
        assert_eq!(
            create.field(idx::UNIT_MOUNTDISPLAYID),
            Some(1147),
            "{viewer}"
        );
        assert_eq!(
            value(&create, idx::UNIT_FLAGS),
            0,
            "a land mount must not set TAXI_FLIGHT ({viewer})"
        );
    }
}

#[test]
fn visible_item_index_boundary_stops_after_equipment_slot_18() {
    let (g18, g19) = (
        lyracore_shared::guid::compose(lyracore_shared::guid::ITEM, 18),
        lyracore_shared::guid::compose(lyracore_shared::guid::ITEM, 19),
    );
    let create = self_sent(
        &warrior_entity(),
        &[worn_item(18, g18, 100, 0), worn_item(19, g19, 200, 0)],
        &[],
    );
    assert_eq!(
        create.field(visible_item(18, VISIBLE_ITEM_ENTRY)),
        Some(100),
        "slot 18's own entry must be the one rendered, not slot 19's"
    );
    assert_eq!(
        inventory_guid(&create, 19),
        g19,
        "slot 19 still gets its inv-slot pointer, just no VISIBLE_ITEM"
    );
    assert!(!create.fields.values().any(|&value| value == 200));
}

#[test]
fn player_create_carries_each_worn_items_permanent_enchant_for_self_and_peer() {
    let bracer = worn_item(
        8,
        lyracore_shared::guid::compose(lyracore_shared::guid::ITEM, 8),
        25,
        724,
    );
    let items = std::slice::from_ref(&bracer);
    for (viewer, create) in [
        ("self", self_sent(&warrior_entity(), items, &[])),
        ("peer", peer_sent(&warrior_entity(), items)),
    ] {
        assert_eq!(
            [
                create.field(visible_item(8, VISIBLE_ITEM_ENTRY)),
                create.field(visible_item(8, VISIBLE_ITEM_ENCHANTMENT)),
                create.field(visible_item(8, VISIBLE_ITEM_ENCHANTMENT + 1)),
            ],
            [Some(25), Some(724), None],
            "{viewer}"
        );
    }
}

#[test]
fn login_sequence_carries_both_proficiency_masks_with_the_initial_state() {
    let msgs = login_sequence_messages(
        &warrior_entity(),
        &[196, 198, 201, 2382, 9125, 8737, 9077, 9078, 9116, 196],
        &[],
        &[],
        WorldEntry::FreshLogin,
        1_781_524_800,
    )
    .unwrap();
    let masks: Vec<_> = msgs
        .iter()
        .take_while(|m| matches!(m, ServerOpcodeMessage::SMSG_SET_PROFICIENCY(_)))
        .map(|m| {
            (
                proficiency(m).class.as_int(),
                proficiency(m).item_sub_class_mask,
            )
        })
        .collect();
    assert_eq!(
        masks,
        [
            (2, 1),
            (2, 17),
            (2, 145),
            (2, 16529),
            (4, 1),
            (4, 9),
            (4, 13),
            (4, 15),
            (4, 79)
        ]
    );
    assert!(matches!(
        msgs[masks.len()],
        ServerOpcodeMessage::SMSG_LOGIN_VERIFY_WORLD(_)
    ));
}

#[test]
fn realm_datetime_year_rollover() {
    let before = realm_datetime(1_798_761_540);
    assert_eq!(before.years_after_2000(), 26);
    assert_eq!(before.month(), Month::December);
    assert_eq!(
        before.month_day() + 1,
        31,
        "month_day is zero-based; +1 is the calendar day"
    );
    assert_eq!(before.weekday(), Weekday::Thursday);
    assert_eq!(before.hours(), 23);
    assert_eq!(before.minutes(), 59);

    let after = realm_datetime(1_798_761_600);
    assert_eq!(after.years_after_2000(), 27);
    assert_eq!(after.month(), Month::January);
    assert_eq!(after.month_day() + 1, 1);
    assert_eq!(after.weekday(), Weekday::Friday);
    assert_eq!(after.hours(), 0);
    assert_eq!(after.minutes(), 0);
}

#[test]
fn realm_datetime_month_rollover() {
    let before = realm_datetime(1_801_406_220);
    assert_eq!(before.month(), Month::January);
    assert_eq!(before.month_day() + 1, 31);
    assert_eq!(before.weekday(), Weekday::Sunday);
    assert_eq!(before.hours(), 14);
    assert_eq!(
        before.minutes(),
        37,
        "minute precision: 14:37 must not truncate to the hour"
    );

    let after = realm_datetime(1_801_440_300);
    assert_eq!(after.month(), Month::February);
    assert_eq!(after.month_day() + 1, 1);
    assert_eq!(after.weekday(), Weekday::Monday);
    assert_eq!(after.hours(), 0);
    assert_eq!(after.minutes(), 5);
}

#[test]
fn realm_datetime_leap_year_boundary() {
    let dt = realm_datetime(1_835_417_700);
    assert_eq!(dt.years_after_2000(), 28);
    assert_eq!(dt.month(), Month::February);
    assert_eq!(dt.month_day() + 1, 29);
    assert_eq!(dt.weekday(), Weekday::Tuesday);
    assert_eq!(dt.hours(), 6);
    assert_eq!(dt.minutes(), 15);
}

#[test]
fn realm_datetime_round_trips_through_display() {
    let dt = realm_datetime(1_781_524_800);
    assert_eq!(dt.weekday(), Weekday::Monday, "2026-06-15 is a Monday");
    assert_eq!(
        dt.month_day() + 1,
        15,
        "month_day() + 1 is the calendar day"
    );
    assert_eq!(
        dt.to_string(),
        "Monday 2026-6-15T12:0",
        "Display must show the intended calendar date"
    );
}

#[test]
fn login_sequence_uses_the_modules_clock() {
    let msgs = login_sequence_messages(
        &warrior_entity(),
        &[],
        &[],
        &[],
        WorldEntry::FreshLogin,
        1_781_524_800,
    )
    .unwrap();

    assert!(
        matches!(
            msgs.iter().nth_back(1),
            Some(ServerOpcodeMessage::SMSG_LOGIN_SETTIMESPEED(_))
        ),
        "the clock precedes the second login action bar"
    );
    let settimespeed = msgs
        .iter()
        .find_map(|m| match m {
            ServerOpcodeMessage::SMSG_LOGIN_SETTIMESPEED(s) => Some(s),
            _ => None,
        })
        .expect("SMSG_LOGIN_SETTIMESPEED must be in the sequence");
    assert_eq!(settimespeed.timescale, 0.016_666_668);

    assert_eq!(settimespeed.datetime.to_string(), "Monday 2026-6-15T12:0");
}

#[test]
fn self_create_preserves_non_quest_fields_and_movement() {
    let entity = warrior_entity();
    let inventory = [worn_item(23, 0x4000_0000_0000_0042, 25, 0)];
    let skills = [SkillView {
        step: 0,
        line: 164,
        current: 37,
        maximum: 75,
        temporary_bonus: 0,
        permanent_bonus: 0,
    }];
    let quests = [update_mask::QuestLogSlot {
        slot: 19,
        quest_id: 777,
        counts: vec![3],
        state: 0,
        timer: 123456,
    }];
    let create = |quests: &[update_mask::QuestLogSlot]| {
        build_self_create_object(
            &entity,
            &DefenceView::default(),
            0,
            &inventory,
            &skills,
            quests,
        )
        .unwrap()
        .packet()
    };
    let (without, with) = (sent(&create(&[])), sent(&create(&quests)));
    let quest_log =
        idx::PLAYER_QUEST_LOG_1_1..update_mask::quest_log_field(idx::QUEST_LOG_SLOTS, 0);
    let outside = |update: &SentUpdate| {
        update
            .fields
            .iter()
            .filter(|(index, _)| !quest_log.contains(index))
            .map(|(&index, &value)| (index, value))
            .collect::<Vec<_>>()
    };
    assert_eq!(outside(&without), outside(&with));
    assert_eq!(
        without.living.as_ref().unwrap().movement_info,
        with.living.as_ref().unwrap().movement_info
    );
    let slot = update_mask::quest_log_field(19, 0);
    assert_eq!(
        [with.field(slot), with.field(slot + 1), with.field(slot + 2)],
        [Some(777), Some(3), Some(123456)]
    );
}

#[test]
fn a_pending_logout_preserves_the_other_three_bytes_in_create_and_values() {
    let mut create =
        build_self_create_object(&warrior_entity(), &DefenceView::default(), 0, &[], &[], &[])
            .unwrap();
    let bytes = crate::codec::PlayerFieldBytes {
        controlling_pet: false,
        aura_flags: 0,
        track_stealthed: false,
        logging_out: true,
        release_timer: true,
        combo_points: 2,
        action_bars: 3,
        highest_honor_rank: 9,
    };
    crate::codec::set_create_player_field_bytes(&mut create, bytes);
    let values = crate::codec::build_logout_values(create.guid(), None, Some(bytes));
    for update in [sent(&create.packet()), sent_raw(&values)] {
        assert_eq!(update.field(idx::PLAYER_FIELD_BYTES), Some(0x0903_020c));
    }
}

#[test]
fn a_self_create_carries_only_the_nonzero_power_cost_fields() {
    let mut create =
        build_self_create_object(&warrior_entity(), &DefenceView::default(), 0, &[], &[], &[])
            .unwrap();
    let mut values = crate::codec::values::PowerCostValues::default();
    values.modifier[6] = -500;
    values.multiplier[2] = 1.0;
    set_create_power_costs(&mut create, &values);
    let cost_fields: Vec<_> = sent(&create.packet())
        .fields
        .into_iter()
        .filter(|(index, _)| (173..187).contains(index))
        .collect();
    assert_eq!(
        cost_fields,
        [(179, (-500i32) as u32), (182, 1.0f32.to_bits())]
    );
}

#[test]
fn spell_9329_and_demoralizing_shout_keep_both_attack_power_halves_in_create_and_values() {
    let modifiers = 16 | (u32::from((-35i16) as u16) << 16);
    let entity = EntityView {
        sheet_ap_modifiers: modifiers,
        sheet_ranged_ap_modifiers: 16,
        ..warrior_entity()
    };
    let mut stats = ranged_sheet_stats(0, 0, 0);
    stats.ap_modifiers = modifiers;
    stats.ranged_ap_modifiers = 16;
    for update in [
        self_sent(&entity, &[], &[]),
        sent_raw(&build_sheet_stats_values(1, &stats)),
    ] {
        assert_eq!(update.field(idx::UNIT_ATTACK_POWER_MODS), Some(modifiers));
        assert_eq!(update.field(idx::UNIT_RANGED_ATTACK_POWER_MODS), Some(16));
    }
}

#[test]
fn a_create_carries_the_auras_in_their_client_slots() {
    let aura = |slot, spell_id, flags, level, stacks| update_mask::AuraSlot {
        slot,
        spell_id,
        flags,
        level,
        stacks,
        charges: 0,
    };
    let entity = EntityView {
        auras: vec![
            aura(0, 2457, 9, 1, 1),
            aura(1, 21156, 1, 20, 1),
            aura(9, 6673, 9, 7, 1),
            aura(17, 7386, 9, 60, 5),
        ],
        ..warrior_entity()
    };
    for (viewer, create) in [
        ("peer", peer_sent(&entity, &[])),
        ("self", self_sent(&entity, &[], &[])),
    ] {
        let fields = &create.fields;
        // Build 5875 UNIT_FIELD_AURA, AURAFLAGS (4 bits a slot), AURALEVELS and AURAAPPLICATIONS
        // (8 bits a slot).
        for (index, value) in [
            (47, 2457),
            (48, 21156),
            (56, 6673),
            (64, 7386),
            (95, 0x19),
            (96, 0x90),
            (97, 0x90),
            (101, 20 << 8 | 1),
            (103, 7 << 8),
            (105, 60 << 8),
            (117, 4 << 8),
        ] {
            assert_eq!(
                fields.get(&index),
                Some(&value),
                "{viewer} field {index}: {fields:?}"
            );
        }
        assert!(
            !fields.keys().any(|index| (113..117).contains(index)),
            "{viewer} sends no applications for single applications: {fields:?}"
        );
    }
}

#[test]
fn character_creates_include_all_class_power_maximums() {
    use lyracore_shared::packing::{power_type, unit_bytes_0};

    for (race, class) in [
        (2, 1),
        (1, 2),
        (3, 3),
        (1, 4),
        (1, 5),
        (2, 7),
        (1, 8),
        (1, 9),
        (4, 11),
    ] {
        let power = power_type::for_class(class);
        let character = EntityView {
            unit_bytes_0: unit_bytes_0(race, class, 0, power),
            max_power: match power {
                power_type::RAGE => 1000,
                power_type::ENERGY => 100,
                _ => 650,
            },
            ..warrior_entity()
        };
        for create in [self_sent(&character, &[], &[]), peer_sent(&character, &[])] {
            let mana = (power == power_type::MANA).then_some(650);
            assert_eq!(
                [29, 30, 31, 32, 33].map(|index| create.field(index)),
                [mana, Some(1000), None, Some(100), None],
                "class {class}"
            );
            assert_eq!(create.field(24), None, "no current rage for class {class}");
        }
    }
}

#[test]
fn character_create_projects_partial_energy_to_owner_and_peers() {
    let warrior = EntityView {
        hidden_energy: 60,
        ..warrior_entity()
    };
    for create in [peer_sent(&warrior, &[]), self_sent(&warrior, &[], &[])] {
        assert_eq!((create.field(26), create.field(32)), (Some(60), Some(100)));
    }
}

#[test]
fn a_create_carries_the_shown_pool_and_the_reserve_pool_to_owner_and_peers() {
    let druid_in_bear_form = EntityView {
        power: 20,
        max_power: 1000,
        unit_bytes_0: 4 | (11 << 8) | (1 << 24),
        reserve_pool: Some(PowerPoolView {
            power_type: 0,
            current: 650,
            max: 900,
        }),
        ..warrior_entity()
    };
    for (viewer, create) in [
        ("peer", peer_sent(&druid_in_bear_form, &[])),
        ("self", self_sent(&druid_in_bear_form, &[], &[])),
    ] {
        assert_eq!(
            (create.field(24), create.field(30)),
            (Some(20), Some(1000)),
            "{viewer} sees rage"
        );
        assert_eq!(
            (create.field(23), create.field(29)),
            (Some(650), Some(900)),
            "{viewer} sees the reserved mana"
        );
    }
}

#[test]
fn bank_contents_never_replace_the_bag_or_write_buyback_fields() {
    for socket in 63..=68 {
        let bag = worn_item(socket, 1234, 4496, 0);
        let mut child = worn_item(socket, 5678, 25, 0);
        child.bank_position = 36;
        child.contained_guid = Some(bag.guid);
        let create = self_sent(&warrior_entity(), &[bag, child], &[]);
        assert_eq!(inventory_guid(&create, u16::from(socket)), 1234);
        for slot in 69..=80 {
            assert_eq!(inventory_guid(&create, slot), 0);
        }
    }
}

#[test]
fn battle_shout_adds_fury_in_warrior_slot_thirteen() {
    let fury = SkillView {
        step: 0,
        line: 256,
        current: 1,
        maximum: 1,
        temporary_bonus: 0,
        permanent_bonus: 0,
    };
    assert_eq!(skill_slot_layout(&[fury])[0].line, 256);
    let mut rows = [26, 43, 44, 54, 95, 98, 162, 183, 413, 414, 415, 433, 754]
        .map(|line| SkillView { line, ..fury })
        .to_vec();
    let before = skill_slot_layout(&rows);
    rows.push(fury);
    let after = skill_slot_layout(&rows);
    assert_eq!(&after[..before.len()], &before);
    assert_eq!(after[13].line, 256);
    let update = crate::codec::values::build_skill_values(9, 13, after[13]).unwrap();
    assert_eq!(sent_raw(&update).field(757), Some(256));
}

#[test]
fn feigning_player_create_shows_dynamic_flags_to_owner_and_peer() {
    let player = EntityView {
        dynamic_flags: 0x20,
        ..warrior_entity()
    };
    for create in [self_sent(&player, &[], &[]), peer_sent(&player, &[])] {
        assert_eq!(create.field(idx::UNIT_DYNAMIC_FLAGS), Some(0x20));
    }
}

#[test]
fn empathy_adds_only_the_two_damage_ranges_and_seven_resistances() {
    let fields = empathy_fields(
        [1.5, 3.0],
        [0.0, 0.0],
        &DefenceView {
            armor: 500,
            magic_resistances: [1, 2, 3, 4, 5, 6],
        },
    );
    assert_eq!(fields.iter().count(), 11);
    assert_eq!(fields.get(134), Some(1.5f32.to_bits()));
    assert_eq!(fields.get(137), Some(0));
    assert_eq!(fields.get(155), Some(500));
    assert_eq!(fields.get(161), Some(6));
}
