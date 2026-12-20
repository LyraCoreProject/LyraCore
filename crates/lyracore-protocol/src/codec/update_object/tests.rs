use super::{CreateFreshness, ObjectCreate, UpdateObject, SMSG_UPDATE_OBJECT_OPCODE};
use crate::codec::corpse::{build_corpse_create_object, CorpseView};
use crate::codec::entity::{
    build_peer_create_object, build_self_create_object, set_create_damage_bonuses,
    set_create_power_costs, set_create_sheet_stats, CreateSpline, DefenceView, EntityView,
    PowerPoolView, SkillSlot, SkillView,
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
use crate::codec::test_fixtures::sent;
use crate::codec::update_mask::UpdateMaskValues;
use crate::codec::update_mask::{AuraSlot, QuestLogSlot};
use crate::codec::values::*;
use crate::world::Packet;
use wow_world_messages::vanilla::Vector3d;

const FIXTURE: &str = include_str!("../../../tests/fixtures/update-object-5875.txt");

const CHARACTER: u64 = 0x42;
const PET: u64 = 0xF140_0012_3400_0007;
const CREATURE: u64 = 0xF130_0001_2B00_0123;

fn raw((opcode, body): (u16, Vec<u8>)) -> Packet {
    Packet { opcode, body }
}

fn both_freshnesses(name: &str, create: ObjectCreate, cases: &mut Vec<(String, Packet)>) {
    cases.push((name.into(), create.packet()));
    for (suffix, freshness) in [
        ("new", CreateFreshness::New),
        ("known", CreateFreshness::Known),
    ] {
        let mut create = create.clone();
        create.set_freshness(freshness);
        cases.push((format!("{name}/{suffix}"), create.packet()));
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
        leg: None,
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
        run_speed: 7.0 * 1.3,
        type_mask: 0x19,
        scale_x: 1.0,
        health: 120,
        max_health: 150,
        power: 30,
        max_power: 100,
        hidden_energy: 100,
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
        sheet_dmg_min: 5.0,
        sheet_dmg_max: 9.0,
        sheet_ranged_ap: 10,
        sheet_ranged_dmg_min: 2.5,
        sheet_ranged_dmg_max: 4.5,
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
        hidden_energy: 100,
        level: 1,
        run_speed: 7.0,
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
        run_speed: 7.0,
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
            step: 0,
            line: 26,
            current: 5,
            maximum: 10,
            temporary_bonus: 2,
            permanent_bonus: -1,
        },
        SkillView {
            step: 0,
            line: 164,
            current: 1,
            maximum: 75,
            temporary_bonus: 0,
            permanent_bonus: 0,
        },
        SkillView {
            step: 0,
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
        penalties: [0; 5],
        offhand: [0.0; 2],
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
        dmg_min: 11.0,
        dmg_max: 13.0,
        ranged_attack_power: 30,
        ranged_dmg_min: 4.0,
        ranged_dmg_max: 7.0,
        crit_pct: 5.0,
        ranged_crit_pct: 4.5,
        track_creatures: 0,
        track_resources: 0,
        block_pct: 0.0,
        dodge_pct: 0.0,
        parry_pct: 0.0,
        ranged_attack_time_ms: 0,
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

fn defence() -> DefenceView {
    DefenceView {
        armor: 250,
        magic_resistances: [1, 0, 3, 0, 5, 0],
    }
}

// The generated 5875 packets describe a warrior with both combat tabs already
// learned, in slots 1 and 2. Keep that input independent of new-character defaults.
fn captured_warrior_skills(learned: &[SkillView]) -> Vec<SkillSlot> {
    let mut slots: Vec<_> = [
        (26, 1, 1),
        (256, 1, 1),
        (257, 1, 1),
        (95, 1, 5),
        (162, 1, 5),
        (43, 1, 5),
        (54, 1, 5),
        (44, 1, 5),
        (98, 300, 300),
    ]
    .into_iter()
    .map(|(line, current, maximum)| SkillSlot {
        step: 0,
        line,
        current,
        maximum,
        ..Default::default()
    })
    .collect();
    for slot in crate::codec::entity::skill_slot_layout(learned) {
        if slot.line == 26 {
            slots[0] = slot;
        } else if slot.line != 0 {
            slots.push(slot);
        }
    }
    slots
}

fn self_creates(cases: &mut Vec<(String, Packet)>) {
    let mut full = crate::codec::entity::build_self_create_with_slots(
        &character(),
        &defence(),
        3,
        &inventory(),
        &skills(),
        &captured_warrior_skills(&skills()),
        &quests(),
    )
    .unwrap();
    set_create_sheet_stats(&mut full, &sheet());
    set_create_damage_bonuses(&mut full, &damage_bonuses());
    set_create_power_costs(&mut full, &power_costs());
    both_freshnesses("self character", full.clone(), cases);
    full.set_freshness(CreateFreshness::Known);
    full.set_passenger_movement(&passenger_movement()).unwrap();
    cases.push(("self passenger".into(), full.packet()));

    let mut minimal = crate::codec::entity::build_self_create_with_slots(
        &minimal_character(),
        &DefenceView::default(),
        0,
        &[],
        &[],
        &captured_warrior_skills(&[]),
        &[],
    )
    .unwrap();
    set_create_sheet_stats(
        &mut minimal,
        &crate::codec::test_fixtures::ranged_sheet_stats(0, 0, 0),
    );
    set_create_damage_bonuses(&mut minimal, &DamageBonusValues::default());
    set_create_power_costs(&mut minimal, &PowerCostValues::default());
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
        crate::codec::entity::build_self_create_with_slots(
            &mounted,
            &defence(),
            3,
            &[],
            &[],
            &captured_warrior_skills(&[]),
            &[],
        )
        .unwrap(),
        cases,
    );
}

fn peer_creates(cases: &mut Vec<(String, Packet)>) {
    let mut peer = build_peer_create_object(&character(), &inventory()).unwrap();
    both_freshnesses("peer character", peer.clone(), cases);
    peer.set_passenger_movement(&passenger_movement()).unwrap();
    cases.push(("peer passenger".into(), peer.packet()));
    let flying = EntityView {
        mount_display_id: 1147,
        unit_flags: 0x0000_1000,
        spline: Some(spline()),
        offhand_attack_time_ms: None,
        ..character()
    };
    both_freshnesses(
        "peer flying",
        build_peer_create_object(&flying, &[]).unwrap(),
        cases,
    );
    both_freshnesses(
        "peer minimal",
        build_peer_create_object(&minimal_character(), &[]).unwrap(),
        cases,
    );
}

fn creature_creates(cases: &mut Vec<(String, Packet)>) {
    both_freshnesses(
        "creature",
        build_peer_create_object(&creature(), &[]).unwrap(),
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
    both_freshnesses("pet", build_peer_create_object(&pet, &[]).unwrap(), cases);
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
            raw(build_gameobject_values(&view)),
        ));
    }
    both_freshnesses(
        "transport",
        build_transport_create_object(&TransportView {
            faction: 0,
            guid: 0x1FC0_0000_0002_B074,
            entry: 176_244,
            display_id: 3031,
            size: 1.0,
            flags: 40,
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
            insignia: false,
            guild_id: 7,
            hide_helm: true,
            hide_cloak: false,
            worn_items,
        }),
        cases,
    );
    both_freshnesses(
        "corpse bones",
        build_corpse_create_object(&CorpseView {
            is_bones: true,
            hide_cloak: true,
            display_id: 55,
            ..Default::default()
        }),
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
    add("watched faction", raw(build_watched_faction_values(g, -1)));
    add("health", raw(build_health_values(CREATURE, 40, 55)));
    add(
        "player flags both",
        raw(build_player_flags_values(g, Some(0x20), Some(0x0300_0000))),
    );
    add(
        "player flags only",
        raw(build_player_flags_values(g, Some(0), None)),
    );
    add(
        "unit bytes 1 only",
        raw(build_player_flags_values(g, None, Some(0x0001_0000))),
    );
    add(
        "bank bag slots",
        raw(build_bank_bag_slots_values(g, 0x0201_0000)),
    );
    add(
        "player bytes 3",
        raw(build_player_bytes_3_values(g, 0x3201)),
    );
    add(
        "dynamic flags",
        raw(build_dynamic_flags_values(CREATURE, 0x4)),
    );
    add("unit flags", raw(build_unit_flags_values(g, 0x0004_0008)));
    add(
        "taxi presentation",
        raw(build_taxi_presentation_values(g, 1147, 0x0000_1008)),
    );
    add("mount display", raw(build_mount_display_values(g, 14_376)));
    add("display", raw(build_display_values(CREATURE, 892)));
    add("sheath", raw(build_sheath_values(g, 0x0000_2801)));
    add(
        "creature pose",
        raw(build_creature_pose_values(CREATURE, Some(8), Some(233))),
    );
    add("target", raw(build_target_values(g, PET)));
    add("target cleared", raw(build_target_values(g, 0)));
    add("sheet stats", raw(build_sheet_stats_values(g, &sheet())));
    add("coinage", raw(build_coinage_values(g, 9_000)));
    add(
        "bank purchase",
        raw(build_bank_purchase_values(g, 9_000, 0x0201_0000)),
    );
    add("ammo id", raw(build_player_ammo_id_values(g, 2512)));
    add(
        "self res spell",
        raw(build_self_res_spell_values(g, 20_608)),
    );
    add("owner summon", raw(build_owner_summon_values(g, PET)));
    add(
        "skill",
        raw(build_skill_values(
            g,
            3,
            SkillSlot {
                step: 0,
                line: 356,
                current: 100,
                maximum: 150,
                temporary_bonus: 2,
                permanent_bonus: -1,
            },
        )
        .unwrap()),
    );
    add(
        "skill slot cleared",
        raw(build_skill_values(g, 127, SkillSlot::default()).unwrap()),
    );
    add("talent points", raw(build_talent_points_values(g, 3)));
    add(
        "free primary professions",
        raw(build_free_primary_professions_values(g, 1)),
    );
    add(
        "xp both",
        raw(build_player_xp_values(g, Some(400), Some(1600))),
    );
    add("xp only", raw(build_player_xp_values(g, Some(0), None)));
    add(
        "next level xp only",
        raw(build_player_xp_values(g, None, Some(1600))),
    );
    add(
        "inventory slot",
        raw(build_inv_slot_values(g, 23, 0x4000_0000_0000_0014).unwrap()),
    );
    add(
        "inventory slot cleared",
        raw(build_inv_slot_values(g, 112, 0).unwrap()),
    );
    add(
        "visible item",
        raw(build_visible_item_values(g, 15, &sword()).unwrap()),
    );
    add(
        "visible item cleared",
        raw(build_visible_item_values(g, 0, &ItemInstanceView::default()).unwrap()),
    );
    add(
        "item stack and durability",
        raw(build_item_values(0x4000_0000_0000_0012, Some(0), Some(30))),
    );
    add(
        "item enchantment",
        raw(build_item_enchantment_values(0x4000_0000_0000_0012, 37)),
    );
    add("level", raw(build_level_values(g, 13)));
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
    add("hunter pet", raw(build_hunter_pet_values(&pet)));
    add(
        "hunter pet identity",
        raw(build_hunter_pet_identity_values(&pet)),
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
        raw(build_combo_points_values(
            g,
            CREATURE,
            PlayerFieldBytes {
                combo_points: 3,
                action_bars: 0,
                highest_honor_rank: 0,
                ..Default::default()
            },
        )),
    );
    add(
        "virtual items",
        raw(build_virtual_item_values(
            CREATURE,
            &creature().virtual_items,
        )),
    );
    stat_and_container_values(cases);
}

fn stat_and_container_values(cases: &mut Vec<(String, Packet)>) {
    let mut add = |name: &str, packet: Packet| cases.push((name.into(), packet));
    let g = CHARACTER;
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
    assert_eq!(actual.len(), expected.len());
    for ((name, body), (expected_name, expected_body)) in actual.iter().zip(&expected) {
        assert_eq!(name, expected_name);
        assert_eq!(body, expected_body, "{name}");
    }
}

fn unit_view(type_mask: u32) -> EntityView {
    EntityView {
        guid: 1,
        type_mask,
        scale_x: 1.0,
        health: 60,
        max_health: 60,
        level: 1,
        faction_template: 1,
        unit_bytes_0: 1 | (1 << 8) | (1 << 24),
        display_id: 49,
        native_display_id: 49,
        run_speed: 7.0,
        offhand_attack_time_ms: (type_mask & lyracore_shared::constants::type_mask::PLAYER != 0)
            .then_some(2000),
        ..Default::default()
    }
}

#[test]
fn a_character_create_keeps_guid_pairs_and_only_nonzero_visible_item_words() {
    let item = ItemInstanceView {
        guid: 7,
        entry: 38,
        slot: 0,
        ..Default::default()
    };
    let character = unit_view(lyracore_shared::constants::type_mask::PLAYER);
    for create in [
        build_self_create_object(
            &character,
            &DefenceView::default(),
            0,
            std::slice::from_ref(&item),
            &[],
            &[],
        )
        .unwrap(),
        build_peer_create_object(&character, std::slice::from_ref(&item)).unwrap(),
    ] {
        let fields = sent(&create.packet()).fields;
        // OBJECT_FIELD_GUID 0 and 1 go whole, though the high half is zero; target 16 and 17 are
        // zero; the off-hand timer is 127; guild 191; slot 0's visible item 258 to 269.
        for (index, sent) in [
            (0, true),
            (1, true),
            (16, false),
            (17, false),
            (127, true),
            (191, false),
            (258, false),
            (259, false),
            (260, true),
            (261, false),
        ] {
            assert_eq!(fields.contains_key(&index), sent, "field {index}");
        }
    }
}

#[test]
fn a_guid_whose_low_half_is_zero_still_sends_both_halves() {
    let creature = EntityView {
        target_guid: 0xF130_0000_0000_0000,
        ..unit_view(lyracore_shared::constants::type_mask::CREATURE)
    };
    let update = sent(&build_peer_create_object(&creature, &[]).unwrap().packet());
    assert_eq!(
        (update.field(16), update.field(17)),
        (Some(0), Some(0xF130_0000))
    );
}

#[test]
fn a_creature_create_omits_a_zero_target_guid() {
    let creature = EntityView {
        base_attack_time_ms: 2000,
        ..unit_view(lyracore_shared::constants::type_mask::CREATURE)
    };
    let update = sent(&build_peer_create_object(&creature, &[]).unwrap().packet());
    assert!(update.field(1).is_some());
    assert_eq!((update.field(16), update.field(17)), (None, None));
    assert_eq!(
        update.field(127),
        Some(2000),
        "a creature's off hand swings as its main"
    );
}

#[test]
fn a_reconnecting_passengers_self_create_contains_only_discovered_zone_words() {
    use crate::codec::update_mask::idx::EXPLORED_ZONES_WORDS;

    let character = unit_view(lyracore_shared::constants::type_mask::PLAYER);
    let mut create =
        build_self_create_object(&character, &DefenceView::default(), 0, &[], &[], &[]).unwrap();
    let mut words = [0; EXPLORED_ZONES_WORDS as usize];
    words[3] = 1 << 29;
    words[6] = 1 << 4;
    words[21] = 1 << 16;
    set_create_explored_zones(&mut create, &words);
    let update = sent(&create.packet());
    assert_eq!(update.field(1111), None);
    assert_eq!(update.field(1114), Some(1 << 29));
    assert_eq!(update.field(1117), Some(1 << 4));
    assert_eq!(update.field(1132), Some(1 << 16));
    assert_eq!(update.field(1174), None);
}

#[test]
fn a_character_create_carries_the_offhand_weapon_timer() {
    let character = EntityView {
        offhand_attack_time_ms: Some(1300),
        ..unit_view(lyracore_shared::constants::type_mask::PLAYER)
    };
    let update = sent(&build_peer_create_object(&character, &[]).unwrap().packet());
    assert_eq!(update.field(127), Some(1300));
}

#[test]
fn a_gameobject_create_keeps_its_forced_dynamic_flags() {
    let update = sent(
        &build_gameobject_create_object(&GameObjectView {
            guid: 1,
            size: 1.0,
            state: 1,
            ..Default::default()
        })
        .packet(),
    );
    assert!(update.field(1).is_some());
    assert_eq!(update.field(9), None, "zero GAMEOBJECT_FLAGS stay out");
    assert_eq!(update.field(19), Some(0), "GAMEOBJECT_DYN_FLAGS");
}

#[test]
fn a_transport_gameobject_create_omits_the_forced_dynamic_flags() {
    for type_id in [11, 15] {
        let update = sent(
            &build_gameobject_create_object(&GameObjectView {
                guid: 1,
                type_id,
                size: 1.0,
                ..Default::default()
            })
            .packet(),
        );
        assert_eq!(update.field(19), None, "type {type_id}");
    }
}

#[test]
fn only_a_transport_create_flags_the_packet_as_carrying_a_transport() {
    let transport = sent(&build_transport_create_object(&TransportView::default()).packet());
    let chest = sent(&build_gameobject_create_object(&chest()).packet());
    assert_eq!((transport.has_transport, chest.has_transport), (1, 0));
    assert_eq!(transport.transport_progress_ms, Some(0));
}

#[test]
fn a_passenger_create_carries_its_transport_movement_in_place_of_the_initial_pose() {
    let mut create = build_peer_create_object(&character(), &[]).unwrap();
    create
        .set_passenger_movement(&passenger_movement())
        .unwrap();
    let living = sent(&create.packet()).living.unwrap();
    assert_eq!(living.movement_info, passenger_movement());
    assert_eq!(living.speeds[1], 7.0 * 1.3);

    let mut flying = build_peer_create_object(
        &EntityView {
            spline: Some(spline()),
            ..character()
        },
        &[],
    )
    .unwrap();
    assert!(flying
        .set_passenger_movement(&passenger_movement())
        .is_err());
    let mut corpse = build_corpse_create_object(&CorpseView::default());
    assert!(corpse
        .set_passenger_movement(&passenger_movement())
        .is_err());
}

#[test]
fn walking_create_keeps_the_leg_clock_and_final_angle_on_land_and_on_deck() {
    let mut entity = character();
    entity.movement_flags = 0x101;
    entity.spline = Some(CreateSpline {
        leg: Some(crate::codec::CreaturePathMode {
            run: false,
            flying: false,
            facing: Some(1.25),
        }),
        time_passed_ms: 1225,
        duration_ms: 1776,
        ..spline()
    });
    let mut create = build_peer_create_object(&entity, &[]).unwrap();
    for aboard in [false, true] {
        if aboard {
            create
                .set_passenger_movement(&passenger_movement())
                .unwrap();
        }
        let living = sent(&create.packet()).living.unwrap();
        let flags = u32::from_le_bytes(living.movement_info[..4].try_into().unwrap());
        assert_eq!(flags, 0x0040_0101 | if aboard { 0x0200_0000 } else { 0 });
        let path = living.spline.unwrap();
        assert_eq!(path.flags, 0x0004_0000);
        assert_eq!(path.facing, Some(1.25));
        assert_eq!(
            (path.time_passed_ms, path.duration_ms, path.id),
            (1225, 1776, 77)
        );
    }
}

#[test]
fn update_object_counts_every_block_it_writes() {
    let mut fields = UpdateMaskValues::new();
    fields.set_u32(crate::codec::update_mask::idx::UNIT_HEALTH, 1);
    let packet = UpdateObject::new()
        .values(CREATURE, &fields)
        .create(&build_item_create_object(&sword()))
        .values(CHARACTER, &fields)
        .packet();
    assert_eq!(packet.body[..5], [3, 0, 0, 0, 0]);
}

#[test]
fn a_transport_refresh_removes_one_packed_guid() {
    let packet = UpdateObject::new()
        .out_of_range(0x1fc0_0000_0000_0042)
        .packet();
    assert_eq!(packet.opcode, SMSG_UPDATE_OBJECT_OPCODE);
    assert_eq!(
        packet.body,
        [1, 0, 0, 0, 0, 4, 1, 0, 0, 0, 0xc1, 0x42, 0xc0, 0x1f]
    );
}

#[test]
fn a_creature_create_writes_walk_and_run_speeds_independently() {
    for (walk_speed, expected) in [(None, 2.5_f32), (Some(4.), 4.), (Some(1.66667), 1.66667)] {
        let mover = EntityView {
            walk_speed,
            ..creature()
        };
        let create = build_peer_create_object(&mover, &[]).unwrap();
        let mut bytes = Vec::new();
        create.movement.write(&mut bytes);
        // Living flags, then 28 bytes of initial MovementInfo.
        assert_eq!(&bytes[29..33], &expected.to_le_bytes());
        assert_eq!(&bytes[33..37], &mover.run_speed.to_le_bytes());
    }
}

#[test]
fn a_melee_create_appends_the_packed_victim_after_the_all_word() {
    let mut create = build_peer_create_object(&minimal_character(), &[]).unwrap();
    let mut idle = Vec::new();
    create.movement.write(&mut idle);
    assert_eq!(idle[0], 0x70);
    assert_eq!(&idle[idle.len() - 4..], &1u32.to_le_bytes());
    create.set_melee_victim(0xf130_0000_0000_002a);
    let mut attacking = Vec::new();
    create.movement.write(&mut attacking);
    let mut expected = idle.clone();
    expected[0] |= 0x04;
    expected.extend([0xc1, 0x2a, 0x30, 0xf1]);
    assert_eq!(attacking, expected);
    create.set_melee_victim(0);
    let mut stopped = Vec::new();
    create.movement.write(&mut stopped);
    assert_eq!(stopped, idle);
}

#[test]
fn transport_removals_share_one_block_with_the_transport_header() {
    let guids = [0xf120_0254_2600_02dc, 0x1fc0_0000_0000_0001];
    let packet = super::UpdateObject::new()
        .remove_transports(&guids)
        .packet();
    assert_eq!(&packet.body[..10], &[1, 0, 0, 0, 1, 4, 2, 0, 0, 0]);
    let ordinary = super::UpdateObject::new()
        .out_of_range_guids(&guids)
        .packet();
    assert_eq!(ordinary.body[4], 0);
    assert_eq!(&ordinary.body[5..], &packet.body[5..]);
}
