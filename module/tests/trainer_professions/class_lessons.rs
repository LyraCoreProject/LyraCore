use super::*;
use lyracore_shared::spell::taxonomy::{
    CAST_FLAG_CHANNELED, CAST_FLAG_INCAP_OPENER, CAST_FLAG_REQ_BEHIND, CAST_FLAG_REQ_DAGGER,
    CAST_FLAG_REQ_OVERPOWER, CAST_FLAG_REQ_REVENGE, CAST_FLAG_REQ_STEALTH, E_LEARN_SPELL,
    T_TARGET_ALLY, T_TARGET_ENEMY,
};

// Use the stored values from before the importer fix. The trainer stands in front
// of the buyer and has neither stealth nor an active combat reaction.
fn install_lesson(shard: &Standalone, spell: u32, taught: u32, name: &str) {
    let flags = match name {
        "Backstab" => CAST_FLAG_REQ_BEHIND | CAST_FLAG_REQ_DAGGER,
        "Garrote" => CAST_FLAG_REQ_BEHIND | CAST_FLAG_REQ_STEALTH,
        "Ambush" => CAST_FLAG_REQ_BEHIND,
        "Sap" => CAST_FLAG_REQ_STEALTH | CAST_FLAG_INCAP_OPENER,
        "Overpower" => CAST_FLAG_REQ_OVERPOWER,
        "Revenge" => CAST_FLAG_REQ_REVENGE,
        "Arcane Missiles" => CAST_FLAG_CHANNELED,
        _ => 0,
    };
    let attributes = match name {
        "Backstab" | "Ambush" | "Corruption" => 256,
        "Sprint" => 262416,
        _ => 262400,
    };
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &name),
            ("visual_id", &107),
            ("range_yd", &30),
            ("attributes", &attributes),
            ("cast_flags", &flags),
            ("equipped_item_class", &-1),
        ],
    );
    let target = if name == "Slice and Dice" {
        T_TARGET_ENEMY
    } else {
        T_TARGET_ALLY
    };
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell, 0)),
            ("spell_id", &spell),
            ("kind", &E_LEARN_SPELL),
            ("target", &target),
            ("trigger_spell", &taught),
        ],
    );
    // Judgement teaches Seal of Righteousness as well.
    if spell == 10321 {
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, 1)),
                ("spell_id", &spell),
                ("effect_index", &1),
                ("kind", &E_LEARN_SPELL),
                ("target", &T_TARGET_ALLY),
                ("trigger_spell", &21084),
            ],
        );
    }
}

fn purchase(wire: &mut support::ReducerConnection, npc: &str, spell: u32) -> Vec<(u16, u32)> {
    use wow_world_messages::vanilla::opcodes::ServerOpcodeMessage;
    let trainer = npc.parse::<u64>().unwrap();
    let mut request = trainer.to_le_bytes().to_vec();
    request.extend(spell.to_le_bytes());
    let reply = wire
        .call(
            "native_world_receive",
            json!([CMSG_TRAINER_BUY_SPELL, request]),
        )
        .unwrap();
    assert!(
        reply.packets().iter().any(|packet| {
            packet.opcode == Some(SMSG_TRAINER_BUY_SUCCEEDED) && packet.body == request
        }),
        "purchase of {spell}"
    );

    if let Some(list) = reply
        .packets()
        .iter()
        .find(|p| p.opcode == Some(SMSG_TRAINER_LIST))
    {
        let rows = &list.body[TRAINER_LIST_HEADER_BYTES..];
        let row = rows
            .chunks_exact(TRAINER_SPELL_BYTES)
            .find(|row| row[..4] == spell.to_le_bytes())
            .unwrap();
        assert_eq!(row[4], 2);
    }

    let mut casts = Vec::new();
    for packet in reply.packets() {
        let Some(opcode @ (0x131 | 0x132)) = packet.opcode else {
            continue;
        };
        let mut frame = u16::try_from(packet.body.len() + 2)
            .unwrap()
            .to_be_bytes()
            .to_vec();
        frame.extend(opcode.to_le_bytes());
        frame.extend(&packet.body);
        let (caster, id) =
            match ServerOpcodeMessage::read_unencrypted(&mut frame.as_slice()).unwrap() {
                ServerOpcodeMessage::SMSG_SPELL_START(cast) => (cast.caster, cast.spell),
                ServerOpcodeMessage::SMSG_SPELL_GO(cast) => (cast.caster, cast.spell),
                _ => unreachable!(),
            };
        if caster == wow_world_messages::Guid::new(trainer) {
            casts.push((opcode, id));
        }
    }
    assert_eq!(
        reply
            .packets()
            .iter()
            .any(|p| p.opcode == Some(SMSG_TRAINER_LIST)),
        casts.is_empty(),
        "only a direct purchase needs a fresh list"
    );
    casts.sort_unstable();
    casts
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn a_direct_grant_teaches_garrote_without_showing_an_attack() {
    let (shard, npc) = fixture("direct-garrote");
    // A Realm imported before lesson selection can still have a direct offer.
    install_lesson(&shard, 6737, 703, "Garrote");
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &703),
            ("name", &"Garrote"),
            (
                "cast_flags",
                &(CAST_FLAG_REQ_BEHIND | CAST_FLAG_REQ_STEALTH),
            ),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(703, 0)),
            ("spell_id", &703),
            ("kind", &lyracore_shared::spell::taxonomy::A_PERIODIC_DAMAGE),
            ("target", &T_TARGET_ENEMY),
        ],
    );
    shard.insert_row(
        "game_trainer_spell",
        &[
            ("id", &5_200_059),
            ("trainer_entry", &PROFESSION_TRAINER_ENTRY),
            ("spell_id", &703),
            ("cost", &700),
            ("required_level", &14),
        ],
    );
    let mut wire = open_world(&shard);
    set_race_and_class(&shard, HUMAN, 4);
    shard.assert_sql(&format!("UPDATE game_creature_template SET trainer_type = 0, trainer_class = 4 WHERE entry = {PROFESSION_TRAINER_ENTRY}"));
    shard.assert_sql("UPDATE game_world_entity SET level = 14, money = 1400 WHERE guid = 1");
    assert_eq!(listed_among(&mut wire, &npc, &[703, 6737]), [703]);
    assert!(purchase(&mut wire, &npc, 703).is_empty());
    assert!(knows(&shard, 703));
    assert_eq!(money(&shard), 700);
    refused_purchase(&shard, &mut wire, &npc, 703, TRAIN_FAIL_NOT_ENOUGH_SKILL);
}

#[test]
#[ignore = "requires the local SpacetimeDB 2.14.0 CLI and debug Module"]
fn every_early_class_lesson_and_every_rank_with_combat_gates_can_be_bought_as_listed() {
    let (shard, npc) = fixture("class-lessons");
    let mut wire = open_world(&shard);
    let mut current_class = 0;
    let mut installed = std::collections::HashSet::new();
    for (index, &Lesson(class, level, cost, spell, taught, previous, name)) in
        LESSONS.iter().enumerate()
    {
        if current_class != class {
            current_class = class;
            let race = match class {
                3 | 7 => 2, // Orc
                11 => 4,    // Night Elf
                _ => 1,     // Human
            };
            set_race_and_class(&shard, race, class);
            shard.assert_sql("DELETE FROM game_player_spell WHERE character_guid = 1");
            shard.assert_sql(&format!(
                "DELETE FROM game_trainer_spell WHERE trainer_entry = {PROFESSION_TRAINER_ENTRY}"
            ));
            shard.assert_sql(&format!("UPDATE game_creature_template SET trainer_type = 0, trainer_class = {class} WHERE entry = {PROFESSION_TRAINER_ENTRY}"));
        }
        // Three classes share the same Parry lesson at different levels and prices.
        if installed.insert(spell) {
            install_lesson(&shard, spell, taught, name);
        }
        if previous != 0 {
            let (first, rank) = if taught == 2053 {
                (2050, 3)
            } else {
                (previous, 2)
            };
            shard.insert_row(
                "game_spell_chain",
                &[
                    ("spell_id", &taught),
                    ("prev_spell", &previous),
                    ("first_spell", &first),
                    ("rank", &rank),
                ],
            );
            if !knows(&shard, previous) {
                shard.assert_call("debug_learn_spell", &["1", &previous.to_string()]);
            }
        }
        shard.insert_row(
            "game_trainer_spell",
            &[
                ("id", &spell),
                ("trainer_entry", &PROFESSION_TRAINER_ENTRY),
                ("spell_id", &spell),
                ("cost", &cost),
                ("required_level", &level),
            ],
        );
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET level = {level}, money = {cost} WHERE guid = 1"
        ));
        // The supplement's direct grant must not compete with the listed lesson.
        offer(&shard, 5_200_000 + index as u32, taught, 0, 0);
        let list = listed(&mut wire, &npc);
        assert!(!list.iter().any(|row| row.0 == taught), "{name} {taught}");
        let &(_, state, price, _, _, required) = list.iter().find(|row| row.0 == spell).unwrap();
        assert_eq!((state, price, required), (0, cost, level), "{name} {spell}");
        if spell == 6737 {
            refused_purchase(&shard, &mut wire, &npc, taught, TRAIN_FAIL_UNAVAILABLE);
            assert!(!knows(&shard, taught));
        }
        assert_eq!(
            purchase(&mut wire, &npc, spell),
            [(0x131, spell), (0x132, spell)],
            "{name} {spell} -> {taught}"
        );
        assert_eq!(money(&shard), 0, "{name} {spell}");
        assert!(knows(&shard, taught), "{name} {spell} -> {taught}");
        assert!(!knows(&shard, spell), "{name} {spell}");
    }
}

// Build 5875 npc_trainer and npc_trainer_template joined to spell_template
// and spell_chain. Collapse identical offers across trainers, keeping each
// class, level, price, lesson, taught spell, prerequisite and name.
struct Lesson(u8, u8, u32, u32, u32, u32, &'static str);
const LESSONS: &[Lesson] = &[
    // All 101 distinct class offers through level 10.
    Lesson(1, 1, 10, 6674, 6673, 0, "Battle Shout"),
    Lesson(1, 4, 100, 1423, 772, 0, "Rend"),
    Lesson(1, 4, 100, 1738, 100, 0, "Charge"),
    Lesson(1, 6, 100, 1343, 6343, 0, "Thunder Clap"),
    Lesson(1, 6, 100, 3128, 3127, 0, "Parry"),
    Lesson(1, 8, 200, 1606, 284, 0, "Heroic Strike"),
    Lesson(1, 8, 200, 1716, 1715, 0, "Hamstring"),
    Lesson(1, 10, 600, 2688, 2687, 0, "Bloodrage"),
    Lesson(1, 10, 600, 6549, 6546, 0, "Rend"),
    Lesson(2, 1, 10, 1875, 465, 0, "Devotion Aura"),
    Lesson(2, 4, 100, 10321, 20271, 0, "Judgement"),
    Lesson(2, 4, 100, 19741, 19740, 0, "Blessing of Might"),
    Lesson(2, 6, 100, 1873, 639, 635, "Holy Light"),
    Lesson(2, 6, 100, 5572, 498, 0, "Divine Protection"),
    Lesson(2, 6, 100, 21083, 21082, 0, "Seal of the Crusader"),
    Lesson(2, 8, 100, 1937, 1152, 0, "Purify"),
    Lesson(2, 8, 100, 3128, 3127, 0, "Parry"),
    Lesson(2, 8, 100, 5584, 853, 0, "Hammer of Justice"),
    Lesson(2, 10, 300, 1878, 633, 0, "Lay on Hands"),
    Lesson(2, 10, 300, 1911, 1022, 0, "Blessing of Protection"),
    Lesson(2, 10, 300, 10294, 10290, 0, "Devotion Aura"),
    Lesson(2, 10, 300, 20437, 20287, 21084, "Seal of Righteousness"),
    Lesson(3, 1, 10, 1547, 1494, 0, "Track Beasts"),
    Lesson(3, 4, 100, 2003, 1978, 0, "Serpent Sting"),
    Lesson(3, 4, 100, 13164, 13163, 0, "Aspect of the Monkey"),
    Lesson(3, 6, 100, 3048, 3044, 0, "Arcane Shot"),
    Lesson(3, 6, 100, 5298, 1130, 0, "Hunter's Mark"),
    Lesson(3, 8, 200, 3128, 3127, 0, "Parry"),
    Lesson(3, 8, 200, 5117, 5116, 0, "Concussive Shot"),
    Lesson(3, 8, 200, 14332, 14260, 2973, "Raptor Strike"),
    Lesson(3, 10, 400, 6385, 13165, 0, "Aspect of the Hawk"),
    Lesson(3, 10, 400, 13556, 13549, 1978, "Serpent Sting"),
    Lesson(3, 10, 400, 20160, 19883, 0, "Track Humanoids"),
    Lesson(4, 1, 10, 1789, 1784, 0, "Stealth"),
    Lesson(4, 4, 100, 2592, 53, 0, "Backstab"),
    Lesson(4, 4, 100, 5167, 921, 0, "Pick Pocket"),
    Lesson(4, 6, 100, 1762, 1757, 0, "Sinister Strike"),
    Lesson(4, 6, 100, 1780, 1776, 0, "Gouge"),
    Lesson(4, 8, 200, 5278, 5277, 0, "Evasion"),
    Lesson(4, 8, 200, 6763, 6760, 0, "Eviscerate"),
    Lesson(4, 10, 300, 652, 6770, 0, "Sap"),
    Lesson(4, 10, 300, 1424, 674, 0, "Dual Wield"),
    Lesson(4, 10, 300, 2984, 2983, 0, "Sprint"),
    Lesson(4, 10, 300, 5175, 5171, 0, "Slice and Dice"),
    Lesson(5, 1, 10, 1255, 1243, 0, "Power Word: Fortitude"),
    Lesson(5, 4, 100, 1258, 589, 0, "Shadow Word: Pain"),
    Lesson(5, 4, 100, 2056, 2052, 2050, "Lesser Heal"),
    Lesson(5, 6, 100, 1275, 591, 585, "Smite"),
    Lesson(5, 6, 100, 2851, 17, 0, "Power Word: Shield"),
    Lesson(5, 8, 200, 1265, 586, 0, "Fade"),
    Lesson(5, 8, 200, 6073, 139, 0, "Renew"),
    Lesson(5, 10, 300, 1259, 594, 589, "Shadow Word: Pain"),
    Lesson(5, 10, 300, 2013, 2006, 0, "Resurrection"),
    Lesson(5, 10, 300, 2057, 2053, 2052, "Lesser Heal"),
    Lesson(5, 10, 300, 8093, 8092, 0, "Mind Blast"),
    Lesson(7, 1, 10, 8020, 8017, 0, "Rockbiter Weapon"),
    Lesson(7, 4, 100, 8043, 8042, 0, "Earth Shock"),
    Lesson(7, 6, 100, 1326, 332, 331, "Healing Wave"),
    Lesson(7, 6, 100, 2076, 2484, 0, "Earthbind Totem"),
    Lesson(7, 8, 100, 1303, 324, 0, "Lightning Shield"),
    Lesson(7, 8, 100, 1324, 529, 403, "Lightning Bolt"),
    Lesson(7, 8, 100, 5731, 5730, 0, "Stoneclaw Totem"),
    Lesson(7, 8, 100, 8021, 8018, 8017, "Rockbiter Weapon"),
    Lesson(7, 8, 100, 8047, 8044, 8042, "Earth Shock"),
    Lesson(7, 10, 400, 8025, 8024, 0, "Flametongue Weapon"),
    Lesson(7, 10, 400, 8051, 8050, 0, "Flame Shock"),
    Lesson(7, 10, 400, 8077, 8075, 0, "Strength of Earth Totem"),
    Lesson(8, 1, 10, 1472, 1459, 0, "Arcane Intellect"),
    Lesson(8, 4, 100, 1142, 116, 0, "Frostbolt"),
    Lesson(8, 4, 100, 5507, 5504, 0, "Conjure Water"),
    Lesson(8, 6, 100, 1173, 143, 133, "Fireball"),
    Lesson(8, 6, 100, 1249, 587, 0, "Conjure Food"),
    Lesson(8, 6, 100, 2141, 2136, 0, "Fire Blast"),
    Lesson(8, 8, 200, 1168, 118, 0, "Polymorph"),
    Lesson(8, 8, 200, 1191, 205, 116, "Frostbolt"),
    Lesson(8, 8, 200, 5146, 5143, 0, "Arcane Missiles"),
    Lesson(8, 10, 400, 1174, 7300, 168, "Frost Armor"),
    Lesson(8, 10, 400, 1194, 122, 0, "Frost Nova"),
    Lesson(8, 10, 400, 5565, 5505, 5504, "Conjure Water"),
    Lesson(9, 1, 10, 1374, 348, 0, "Immolate"),
    Lesson(9, 4, 100, 1393, 702, 0, "Curse of Weakness"),
    Lesson(9, 4, 100, 6221, 172, 0, "Corruption"),
    Lesson(9, 6, 100, 1381, 695, 686, "Shadow Bolt"),
    Lesson(9, 6, 100, 1476, 1454, 0, "Life Tap"),
    Lesson(9, 8, 200, 1296, 980, 0, "Curse of Agony"),
    Lesson(9, 8, 200, 5783, 5782, 0, "Fear"),
    Lesson(9, 10, 300, 1375, 707, 348, "Immolate"),
    Lesson(9, 10, 300, 1383, 696, 687, "Demon Skin"),
    Lesson(9, 10, 300, 6203, 6201, 0, "Create Healthstone (Minor)"),
    Lesson(9, 10, 300, 7662, 1120, 0, "Drain Soul"),
    Lesson(11, 1, 10, 5231, 1126, 0, "Mark of the Wild"),
    Lesson(11, 4, 100, 1428, 774, 0, "Rejuvenation"),
    Lesson(11, 4, 100, 8922, 8921, 0, "Moonfire"),
    Lesson(11, 6, 100, 1420, 467, 0, "Thorns"),
    Lesson(11, 6, 100, 5181, 5177, 5176, "Wrath"),
    Lesson(11, 8, 200, 1435, 339, 0, "Entangling Roots"),
    Lesson(11, 8, 200, 5190, 5186, 5185, "Healing Touch"),
    Lesson(11, 10, 300, 1429, 1058, 774, "Rejuvenation"),
    Lesson(11, 10, 300, 1736, 99, 0, "Demoralizing Roar"),
    Lesson(11, 10, 300, 5233, 5232, 1126, "Mark of the Wild"),
    Lesson(11, 10, 300, 8930, 8924, 8921, "Moonfire"),
    // Higher ranks affected by combat overrides.
    Lesson(1, 12, 1000, 7385, 7384, 0, "Overpower"),
    Lesson(1, 14, 1500, 6573, 6572, 0, "Revenge"),
    Lesson(1, 24, 8000, 6575, 6574, 0, "Revenge"),
    Lesson(1, 28, 11000, 7889, 7887, 0, "Overpower"),
    Lesson(1, 34, 16000, 7380, 7379, 0, "Revenge"),
    Lesson(1, 44, 34000, 11586, 11584, 0, "Overpower"),
    Lesson(1, 44, 34000, 11602, 11600, 0, "Revenge"),
    Lesson(1, 54, 56000, 11603, 11601, 0, "Revenge"),
    Lesson(1, 60, 62000, 11587, 11585, 0, "Overpower"),
    Lesson(4, 12, 800, 2593, 2589, 0, "Backstab"),
    Lesson(4, 14, 1200, 6737, 703, 0, "Garrote"),
    Lesson(4, 18, 2900, 8678, 8676, 0, "Ambush"),
    Lesson(4, 20, 3000, 2594, 2590, 0, "Backstab"),
    Lesson(4, 22, 4000, 8634, 8631, 0, "Garrote"),
    Lesson(4, 26, 6000, 8727, 8724, 0, "Ambush"),
    Lesson(4, 28, 8000, 2595, 2591, 0, "Backstab"),
    Lesson(4, 28, 8000, 6771, 2070, 0, "Sap"),
    Lesson(4, 30, 10000, 8635, 8632, 0, "Garrote"),
    Lesson(4, 34, 14000, 8728, 8725, 0, "Ambush"),
    Lesson(4, 36, 16000, 8723, 8721, 0, "Backstab"),
    Lesson(4, 38, 18000, 8636, 8633, 0, "Garrote"),
    Lesson(4, 42, 27000, 6775, 6774, 0, "Slice and Dice"),
    Lesson(4, 42, 27000, 11270, 11267, 0, "Ambush"),
    Lesson(4, 44, 29000, 11282, 11279, 0, "Backstab"),
    Lesson(4, 46, 31000, 11291, 11289, 0, "Garrote"),
    Lesson(4, 48, 33000, 11298, 11297, 0, "Sap"),
    Lesson(4, 50, 35000, 11271, 11268, 0, "Ambush"),
    Lesson(4, 52, 46000, 11283, 11280, 0, "Backstab"),
    Lesson(4, 54, 48000, 11292, 11290, 0, "Garrote"),
    Lesson(4, 58, 52000, 11272, 11269, 0, "Ambush"),
    Lesson(4, 60, 54000, 11284, 11281, 0, "Backstab"),
    // These two visual-107 lessons exist without a class offer at this build.
    Lesson(1, 60, 100, 25355, 25288, 0, "Revenge"),
    Lesson(4, 60, 100, 25411, 25300, 0, "Backstab"),
];
