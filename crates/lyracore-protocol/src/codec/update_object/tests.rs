use crate::codec::corpse::{build_corpse_create_object, CorpseView};
use crate::codec::entity::{
    build_create_object, build_self_create_object, set_create_damage_bonuses, set_create_freshness,
    set_create_power_costs, set_create_sheet_stats, CreateFreshness, CreateKind, CreateSpline,
    EntityView, PowerPoolView, SkillView,
};
use crate::codec::gameobject::{
    build_dynamicobject_create_object, build_gameobject_create_object,
    build_gameobject_rotation_values, build_gameobject_values, build_transport_create_object,
    GameObjectView, TransportView,
};
use crate::codec::item::{build_item_create_object, ItemInstanceView};
use crate::codec::pet::{
    build_hunter_pet_identity_values, build_hunter_pet_values, HunterPetProtocolView,
};
use crate::codec::update_mask::{AuraSlot, QuestLogSlot};
use crate::codec::values::*;
use crate::world::Packet;
use wow_world_messages::vanilla::opcodes::ServerOpcodeMessage;
use wow_world_messages::vanilla::{Skill, SkillInfo, Vector3d, SMSG_UPDATE_OBJECT};

const FIXTURE: &str = include_str!("../../../tests/fixtures/update-object-5875.txt");

const CHARACTER: u64 = 0x42;
const PET: u64 = 0xF140_0012_3400_0007;
const CREATURE: u64 = 0xF130_0001_2B00_0123;

fn generated(message: SMSG_UPDATE_OBJECT) -> Packet {
    crate::world::encode(&ServerOpcodeMessage::SMSG_UPDATE_OBJECT(Box::new(message))).unwrap()
}

fn raw((opcode, body): (u16, Vec<u8>)) -> Packet {
    Packet { opcode, body }
}

fn both_freshnesses(name: &str, create: SMSG_UPDATE_OBJECT, cases: &mut Vec<(String, Packet)>) {
    cases.push((name.into(), generated(create.clone())));
    for (suffix, freshness) in [
        ("new", CreateFreshness::New),
        ("known", CreateFreshness::Known),
    ] {
        let mut create = create.clone();
        set_create_freshness(&mut create, freshness);
        cases.push((format!("{name}/{suffix}"), generated(create)));
    }
}

fn auras() -> Vec<AuraSlot> {
    vec![
        AuraSlot {
            slot: 0,
            spell_id: 6673,
            flags: 0x09,
            level: 12,
            stacks: 1,
            charges: 0,
        },
        AuraSlot {
            slot: 9,
            spell_id: 7386,
            flags: 0x1F,
            level: 60,
            stacks: 3,
            charges: 0,
        },
        AuraSlot {
            slot: 33,
            spell_id: 324,
            flags: 0x01,
            level: 8,
            stacks: 1,
            charges: 3,
        },
    ]
}

fn spline() -> CreateSpline {
    CreateSpline {
        nodes: vec![
            Vector3d {
                x: 1.0,
                y: 2.0,
                z: 3.0,
            },
            Vector3d {
                x: 1.0,
                y: 2.0,
                z: 3.0,
            },
            Vector3d {
                x: 1.0,
                y: 2.0,
                z: 3.0,
            },
            Vector3d {
                x: 10.0,
                y: 20.0,
                z: 30.0,
            },
            Vector3d {
                x: 10.0,
                y: 20.0,
                z: 30.0,
            },
        ],
        time_passed_ms: 1500,
        duration_ms: 9000,
        id: 77,
    }
}

fn character() -> EntityView {
    EntityView {
        guid: CHARACTER,
        map_id: 0,
        zone_id: 12,
        watched_faction_index: Some(3),
        x: -8949.95,
        y: -132.493,
        z: 83.5312,
        orientation: 1.25,
        last_move_ms: 12_345,
        movement_flags: 0x0000_1001,
        run_speed_mult_bp: 13_000,
        type_mask: 0x19,
        scale_x: 1.0,
        health: 120,
        max_health: 150,
        power: 30,
        max_power: 100,
        reserve_pool: Some(PowerPoolView {
            power_type: 0,
            current: 200,
            max: 300,
        }),
        level: 12,
        faction_template: 1,
        target_guid: 0xF130_0000_0000_0000,
        unit_bytes_0: 1 | (1 << 8) | (1 << 24),
        display_id: 49,
        native_display_id: 49,
        unit_flags: 0x0000_0008,
        base_attack_time_ms: 2000,
        offhand_attack_time_ms: Some(1500),
        player_bytes: 0x0102_0304,
        player_bytes_2: 0x0200_0001,
        player_bytes_3: 1,
        player_flags: 0x20,
        xp: 300,
        next_level_xp: 1500,
        money: 12_345,
        unit_bytes_2: 1,
        strength: 23,
        agility: 20,
        stamina: 22,
        intellect: 20,
        spirit: 21,
        sheet_ap_base: 40,
        sheet_ap_modifiers: 0xFFFB_0005,
        sheet_ranged_ap_modifiers: 3,
        sheet_ap_multiplier: 0.1,
        sheet_dmg_min: 5,
        sheet_dmg_max: 9,
        sheet_ranged_ap: 10,
        sheet_ranged_dmg_min: 2.5,
        sheet_ranged_dmg_max: 4.5,
        effective_armor: 250,
        magic_resistances: [1, 0, 3, 0, 5, 0],
        guild_id: 7,
        guild_rank: 2,
        auras: auras(),
        ..Default::default()
    }
}

fn minimal_character() -> EntityView {
    EntityView {
        guid: 1,
        zone_id: 12,
        x: -8949.95,
        y: -132.493,
        z: 83.5312,
        scale_x: 1.0,
        type_mask: 0x19,
        health: 60,
        max_health: 60,
        max_power: 1000,
        level: 1,
        run_speed_mult_bp: 10_000,
        faction_template: 1,
        unit_bytes_0: 1 | (1 << 8) | (1 << 24),
        display_id: 49,
        native_display_id: 49,
        ..Default::default()
    }
}

fn creature() -> EntityView {
    EntityView {
        guid: CREATURE,
        x: 10.0,
        y: -20.0,
        z: 30.5,
        orientation: 3.0,
        last_move_ms: 77,
        movement_flags: 0x1,
        run_speed_mult_bp: 10_000,
        type_mask: 0x09,
        entry: 299,
        scale_x: 1.3,
        health: 40,
        max_health: 55,
        power: 10,
        max_power: 20,
        level: 5,
        faction_template: 22,
        target_guid: CHARACTER,
        unit_bytes_0: 1 | (1 << 8) | (2 << 16),
        display_id: 1,
        native_display_id: 1,
        unit_flags: 0x40,
        base_attack_time_ms: 2000,
        unit_bytes_2: 1,
        dynamic_flags: 0x1,
        npc_flags: 0x3,
        auras: auras()[..1].to_vec(),
        virtual_items: [
            VirtualItemView {
                display_id: 1001,
                class: 2,
                subclass: 7,
                material: 1,
                inventory_type: 13,
                sheath: 1,
            },
            VirtualItemView::default(),
            VirtualItemView {
                display_id: 2002,
                class: 2,
                subclass: 2,
                material: 1,
                inventory_type: 15,
                sheath: 0,
            },
        ],
        ..Default::default()
    }
}

fn inventory() -> Vec<ItemInstanceView> {
    vec![
        ItemInstanceView {
            guid: 0x4000_0000_0000_0011,
            entry: 38,
            slot: 0,
            ..Default::default()
        },
        ItemInstanceView {
            guid: 0x4000_0000_0000_0012,
            entry: 25,
            slot: 15,
            enchantment: 37,
            random_property_id: 5,
            ..Default::default()
        },
        ItemInstanceView {
            guid: 0x4000_0000_0000_0013,
            entry: 4496,
            slot: 19,
            ..Default::default()
        },
        ItemInstanceView {
            guid: 0x4000_0000_0000_0014,
            entry: 6948,
            slot: 23,
            ..Default::default()
        },
        ItemInstanceView {
            guid: 0x4000_0000_0000_0015,
            entry: 159,
            slot: 120,
            ..Default::default()
        },
    ]
}

fn skills() -> Vec<SkillView> {
    vec![
        SkillView {
            line: 26,
            current: 5,
            maximum: 10,
            temporary_bonus: 2,
            permanent_bonus: -1,
        },
        SkillView {
            line: 164,
            current: 1,
            maximum: 75,
            temporary_bonus: 0,
            permanent_bonus: 0,
        },
        SkillView {
            line: 9999,
            current: 1,
            maximum: 1,
            temporary_bonus: 0,
            permanent_bonus: 0,
        },
    ]
}

fn quests() -> Vec<QuestLogSlot> {
    vec![
        QuestLogSlot {
            slot: 0,
            quest_id: 7,
            counts: vec![1, 2],
            state: 0,
            timer: 0,
        },
        QuestLogSlot {
            slot: 3,
            quest_id: 33,
            counts: vec![],
            state: 1,
            timer: 600,
        },
    ]
}

fn sheet() -> SheetStatsValues {
    SheetStatsValues {
        strength: 23,
        agility: 20,
        stamina: 0,
        intellect: 20,
        spirit: 21,
        str_bonus: 3,
        agi_bonus: -2,
        sta_bonus: 0,
        int_bonus: 0,
        spi_bonus: 1,
        attack_power: 50,
        ap_modifiers: 0x0002_0005,
        ranged_ap_modifiers: 0,
        ap_multiplier: 0.0,
        ranged_ap_multiplier: 0.25,
        dmg_min: 11,
        dmg_max: 13,
        ranged_attack_power: 30,
        ranged_dmg_min: 4.0,
        ranged_dmg_max: 7.0,
        crit_pct: 5.0,
        ranged_crit_pct: 4.5,
    }
}

fn damage_bonuses() -> DamageBonusValues {
    DamageBonusValues {
        positive: [0, 5, 0, 0, 0, 12, 0],
        negative: [0, 0, -3, 0, 0, 0, 0],
        percent: [1.0, 1.0, 1.0, 1.1, 1.0, 1.0, 1.0],
    }
}

fn power_costs() -> PowerCostValues {
    PowerCostValues {
        modifier: [0, -5, 0, 0, 0, 0, 0],
        multiplier: [0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0],
    }
}

fn passenger_movement() -> Vec<u8> {
    crate::codec::movement_info::passenger_movement_bytes(
        0x1,
        12_345,
        [-8949.95, -132.493, 83.5312, 1.25],
        0x1FC0_0000_0002_B074,
        [1.5, -2.0, 6.25, 0.5],
    )
}

fn self_creates(cases: &mut Vec<(String, Packet)>) {
    let mut full =
        build_self_create_object(&character(), &inventory(), &skills(), &quests()).unwrap();
    set_create_sheet_stats(&mut full, CHARACTER, &sheet()).unwrap();
    set_create_damage_bonuses(&mut full, &damage_bonuses()).unwrap();
    set_create_power_costs(&mut full, &power_costs()).unwrap();
    both_freshnesses("self character", full.clone(), cases);
    set_create_freshness(&mut full, CreateFreshness::Known);
    cases.push((
        "self passenger".into(),
        raw((
            SMSG_UPDATE_OBJECT_OPCODE,
            crate::codec::create_with_movement(&full, &passenger_movement()).unwrap(),
        )),
    ));

    let mut minimal = build_self_create_object(&minimal_character(), &[], &[], &[]).unwrap();
    set_create_sheet_stats(
        &mut minimal,
        1,
        &crate::codec::test_fixtures::ranged_sheet_stats(0, 0, 0),
    )
    .unwrap();
    set_create_damage_bonuses(&mut minimal, &DamageBonusValues::default()).unwrap();
    set_create_power_costs(&mut minimal, &PowerCostValues::default()).unwrap();
    both_freshnesses("self minimal", minimal, cases);

    let mounted = EntityView {
        mount_display_id: 14_376,
        unit_bytes_1: 0x0300_0000,
        sheet_ranged_ap_multiplier: 0.2,
        watched_faction_index: None,
        ..character()
    };
    both_freshnesses(
        "self mounted",
        build_create_object(&mounted, CreateKind::SelfPlayer, &[], &[]).unwrap(),
        cases,
    );
}

fn peer_creates(cases: &mut Vec<(String, Packet)>) {
    let peer = build_create_object(&character(), CreateKind::Peer, &inventory(), &[]).unwrap();
    both_freshnesses("peer character", peer.clone(), cases);
    cases.push((
        "peer passenger".into(),
        raw((
            SMSG_UPDATE_OBJECT_OPCODE,
            crate::codec::create_with_movement(&peer, &passenger_movement()).unwrap(),
        )),
    ));
    let flying = EntityView {
        mount_display_id: 1147,
        unit_flags: 0x0000_1000,
        spline: Some(spline()),
        offhand_attack_time_ms: None,
        ..character()
    };
    both_freshnesses(
        "peer flying",
        build_create_object(&flying, CreateKind::Peer, &[], &[]).unwrap(),
        cases,
    );
    both_freshnesses(
        "peer minimal",
        build_create_object(&minimal_character(), CreateKind::Peer, &[], &[]).unwrap(),
        cases,
    );
}

fn creature_creates(cases: &mut Vec<(String, Packet)>) {
    both_freshnesses(
        "creature",
        build_create_object(&creature(), CreateKind::Peer, &[], &[]).unwrap(),
        cases,
    );
    let pet = EntityView {
        guid: PET,
        owner_guid: CHARACTER,
        mount_display_id: 205,
        target_guid: 0,
        spline: Some(spline()),
        virtual_items: Default::default(),
        auras: Vec::new(),
        ..creature()
    };
    both_freshnesses(
        "pet",
        build_create_object(&pet, CreateKind::Peer, &[], &[]).unwrap(),
        cases,
    );
}

fn chest() -> GameObjectView {
    GameObjectView {
        guid: 0xF110_0000_0000_0001,
        template_entry: 50_100,
        x: -8949.0,
        y: -139.0,
        z: 83.5,
        orientation: 0.5,
        state: 1,
        type_id: 3,
        display_id: 259,
        size: 0.7,
        ..Default::default()
    }
}

fn world_object_creates(cases: &mut Vec<(String, Packet)>) {
    for (name, view) in [
        ("gameobject default", GameObjectView::default()),
        ("gameobject chest", chest()),
        (
            "gameobject elevator",
            GameObjectView {
                type_id: 11,
                ..chest()
            },
        ),
        (
            "gameobject moving transport",
            GameObjectView {
                type_id: 15,
                ..chest()
            },
        ),
        (
            "gameobject rotated",
            GameObjectView {
                rotation_2: 0.25,
                rotation_3: 0.96,
                state: 0,
                ..chest()
            },
        ),
    ] {
        both_freshnesses(name, build_gameobject_create_object(&view), cases);
        cases.push((
            format!("{name} rotation"),
            raw(build_gameobject_rotation_values(&view)),
        ));
        cases.push((
            format!("{name} values"),
            generated(build_gameobject_values(&view)),
        ));
    }
    both_freshnesses(
        "transport",
        build_transport_create_object(&TransportView {
            guid: 0x1FC0_0000_0002_B074,
            entry: 176_244,
            display_id: 3031,
            size: 1.0,
            flags: 40,
            x: 1.0,
            y: 2.0,
            z: 3.0,
            orientation: 0.75,
            path_progress_ms: 12_345,
        }),
        cases,
    );
    both_freshnesses(
        "transport default",
        build_transport_create_object(&TransportView::default()),
        cases,
    );
    both_freshnesses(
        "dynamic object",
        build_dynamicobject_create_object(0xF100_4000_0000_0005, CHARACTER, 10, 1.0, 2.0, 3.0, 8.0),
        cases,
    );
    let mut worn_items = vec![0; 19];
    worn_items[0] = 1234;
    worn_items[18] = 0x0200_0000;
    both_freshnesses(
        "corpse",
        build_corpse_create_object(&CorpseView {
            guid: 0xF101_0000_0000_0007,
            owner_guid: CHARACTER,
            x: 4.0,
            y: 5.0,
            z: 6.0,
            orientation: 2.0,
            display_id: 0,
            bytes_1: 0x0102_0304,
            bytes_2: 0x0506_0708,
            is_bones: false,
            guild_id: 7,
            hide_helm: true,
            hide_cloak: false,
            worn_items,
        })
        .unwrap(),
        cases,
    );
    both_freshnesses(
        "corpse bones",
        build_corpse_create_object(&CorpseView {
            is_bones: true,
            hide_cloak: true,
            display_id: 55,
            ..Default::default()
        })
        .unwrap(),
        cases,
    );
}

fn sword() -> ItemInstanceView {
    ItemInstanceView {
        guid: 0x4000_0000_0000_0012,
        entry: 25,
        owner_guid: CHARACTER,
        soulbound: true,
        slot: 15,
        stack_count: 1,
        durability: 30,
        max_durability: 40,
        random_property_id: 5,
        random_property_enchant_ids: [0, 77, 0],
        enchantment: 37,
        spell_charges: [-3, 0, 2, 0, 0],
        ..Default::default()
    }
}

fn item_creates(cases: &mut Vec<(String, Packet)>) {
    let bag = ItemInstanceView {
        guid: 0x4000_0000_0000_0013,
        entry: 4496,
        owner_guid: CHARACTER,
        contained_guid: Some(CHARACTER),
        slot: 19,
        stack_count: 0,
        container_slots: 16,
        item_text_id: 9,
        ..Default::default()
    };
    for (name, item) in [
        ("item default", ItemInstanceView::default()),
        ("item sword", sword()),
        (
            "item in a bag",
            ItemInstanceView {
                contained_guid: Some(0x4000_0000_0000_0013),
                slot: 121,
                stack_count: 20,
                ..sword()
            },
        ),
        ("container", bag),
    ] {
        both_freshnesses(name, build_item_create_object(&item), cases);
    }
    cases.push((
        "item followup".into(),
        raw(crate::codec::build_item_followup_values(&sword()).unwrap()),
    ));
}

fn values(cases: &mut Vec<(String, Packet)>) {
    let mut add = |name: &str, packet: Packet| cases.push((name.into(), packet));
    let g = CHARACTER;
    add(
        "watched faction",
        generated(build_watched_faction_values(g, -1)),
    );
    add("health", generated(build_health_values(CREATURE, 40, 55)));
    add(
        "player flags both",
        generated(build_player_flags_values(g, Some(0x20), Some(0x0300_0000))),
    );
    add(
        "player flags only",
        generated(build_player_flags_values(g, Some(0), None)),
    );
    add(
        "unit bytes 1 only",
        generated(build_player_flags_values(g, None, Some(0x0001_0000))),
    );
    add(
        "bank bag slots",
        generated(build_bank_bag_slots_values(g, 0x0201_0000)),
    );
    add(
        "player bytes 3",
        generated(build_player_bytes_3_values(g, 0x3201)),
    );
    add(
        "dynamic flags",
        generated(build_dynamic_flags_values(CREATURE, 0x4)),
    );
    add(
        "unit flags",
        generated(build_unit_flags_values(g, 0x0004_0008)),
    );
    add(
        "taxi presentation",
        generated(build_taxi_presentation_values(g, 1147, 0x0000_1008)),
    );
    add(
        "mount display",
        generated(build_mount_display_values(g, 14_376)),
    );
    add("display", generated(build_display_values(CREATURE, 892)));
    add("sheath", generated(build_sheath_values(g, 0x0000_2801)));
    add("target", generated(build_target_values(g, PET)));
    add("target cleared", generated(build_target_values(g, 0)));
    add(
        "sheet stats",
        generated(build_sheet_stats_values(g, &sheet())),
    );
    add("coinage", generated(build_coinage_values(g, 9_000)));
    add(
        "bank purchase",
        generated(build_bank_purchase_values(g, 9_000, 0x0201_0000)),
    );
    add("ammo id", generated(build_player_ammo_id_values(g, 2512)));
    add(
        "self res spell",
        generated(build_self_res_spell_values(g, 20_608)),
    );
    add("owner summon", generated(build_owner_summon_values(g, PET)));
    add(
        "skill",
        generated(
            build_skill_values(g, 3, SkillInfo::new(Skill::Fishing, 0, 100, 150, 2, 0xFFFF))
                .unwrap(),
        ),
    );
    add(
        "skill slot cleared",
        generated(build_skill_values(g, 127, SkillInfo::default()).unwrap()),
    );
    add("talent points", generated(build_talent_points_values(g, 3)));
    add(
        "free primary professions",
        generated(build_free_primary_professions_values(g, 1)),
    );
    add(
        "xp both",
        generated(build_player_xp_values(g, Some(400), Some(1600))),
    );
    add(
        "xp only",
        generated(build_player_xp_values(g, Some(0), None)),
    );
    add(
        "next level xp only",
        generated(build_player_xp_values(g, None, Some(1600))),
    );
    add(
        "inventory slot",
        generated(build_inv_slot_values(g, 23, 0x4000_0000_0000_0014).unwrap()),
    );
    add(
        "inventory slot cleared",
        generated(build_inv_slot_values(g, 112, 0).unwrap()),
    );
    add(
        "visible item",
        generated(build_visible_item_values(g, 15, &sword()).unwrap()),
    );
    add(
        "visible item cleared",
        generated(build_visible_item_values(g, 0, &ItemInstanceView::default()).unwrap()),
    );
    add(
        "item stack and durability",
        generated(build_item_values(0x4000_0000_0000_0012, 0, 30)),
    );
    add(
        "item enchantment",
        generated(build_item_enchantment_values(0x4000_0000_0000_0012, 37)),
    );
    add("level", generated(build_level_values(g, 13)));
    let pet = HunterPetProtocolView {
        pet_id: 0x1_0000_0009,
        owner_guid: g,
        live_pet_guid: PET,
        creature_entry: 299,
        name: "Wolf".into(),
        name_timestamp: 1_700_000_000,
        level: 12,
        pet_xp: 400,
        next_level_xp: 1500,
        happiness: 600_000,
        loyalty_level: 2,
    };
    add("hunter pet", generated(build_hunter_pet_values(&pet)));
    add(
        "hunter pet identity",
        generated(build_hunter_pet_identity_values(&pet)),
    );
    add(
        "power",
        raw(build_power_values(
            g,
            Some(0x0100_0101),
            &[
                PowerFields {
                    power_type: 1,
                    current: Some(0),
                    max: Some(1000),
                },
                PowerFields {
                    power_type: 3,
                    current: None,
                    max: Some(100),
                },
            ],
        )),
    );
    add("guild", raw(build_guild_values(g, 7, 2)));
    add(
        "explored zones",
        raw(build_explored_zones_values(g, 5, 0x10)),
    );
    add(
        "combo points",
        raw(build_combo_points_values(g, CREATURE, 3)),
    );
    add(
        "virtual items",
        raw(build_virtual_item_values(
            CREATURE,
            &creature().virtual_items,
        )),
    );
    add(
        "resistances",
        raw(build_player_resistance_values(
            g,
            &ResistanceValues {
                total: [250, 1, 0, 3, 0, 5, 0],
                buff: [10.0, 0.0, 0.0, 3.0, 0.0, 0.0, 0.0],
                malus: [0.0, 0.0, 0.0, 0.0, 0.0, -2.0, 0.0],
            },
        )),
    );
    add(
        "damage bonuses",
        raw(build_damage_bonus_values(g, &damage_bonuses())),
    );
    add(
        "power costs",
        raw(build_power_cost_values(g, &power_costs())),
    );
    add(
        "container slot",
        raw(build_container_slot_values(
            0x4000_0000_0000_0013,
            3,
            0x4000_0000_0000_0015,
        )),
    );
}

fn cases() -> Vec<(String, Packet)> {
    let mut cases = Vec::new();
    self_creates(&mut cases);
    peer_creates(&mut cases);
    creature_creates(&mut cases);
    world_object_creates(&mut cases);
    item_creates(&mut cases);
    values(&mut cases);
    cases
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn every_update_object_keeps_the_bytes_the_generated_codec_wrote() {
    let expected: Vec<(&str, &str)> = FIXTURE
        .lines()
        .map(|line| {
            line.rsplit_once(' ')
                .expect("fixture line is a name and hex")
        })
        .collect();
    let actual: Vec<(String, String)> = cases()
        .into_iter()
        .map(|(name, packet)| {
            assert_eq!(packet.opcode, SMSG_UPDATE_OBJECT_OPCODE, "{name}");
            (name, hex(&packet.body))
        })
        .collect();
    if std::env::var_os("LYRACORE_CAPTURE_UPDATE_OBJECT").is_some() {
        let lines: String = actual
            .iter()
            .map(|(name, body)| format!("{name} {body}\n"))
            .collect();
        std::fs::write(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/update-object-5875.txt"
            ),
            lines,
        )
        .unwrap();
        return;
    }
    assert_eq!(actual.len(), expected.len());
    for ((name, body), (expected_name, expected_body)) in actual.iter().zip(&expected) {
        assert_eq!(name, expected_name);
        assert_eq!(body, expected_body, "{name}");
    }
}
