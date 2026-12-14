mod support;

use std::io::Cursor;

use lyracore_package_delta::{packed_race_class_id, packed_spell_effect_id};
use lyracore_shared::constants::start_human_warrior as start;
use lyracore_shared::spell::taxonomy::{
    A_IMMUNITY, A_MOD_STAT, A_SELF_RESURRECT, A_STEALTH, P_MECHANIC, P_SPELL_ID, T_SELF,
    T_TARGET_ALLY,
};
use serde_json::json;
use support::Standalone;
use wow_world_messages::vanilla::{
    ClientMessage, SpellCastTargets, SpellCastTargets_SpellCastTargetFlags,
    SpellCastTargets_SpellCastTargetFlags_Unit, CMSG_USE_ITEM,
};
use wow_world_messages::Guid;

const HEARTHSTONE: u32 = 6948;
const SOULSTONE_AURA: u32 = 20707;
const SOULSTONE_SELF_RES: u32 = 3026;
const RECENTLY_BANDAGED_FIXTURE: u32 = 5_091_130;
const COSTLY_FIRST_SLOT: u32 = 5_091_131;
const SECOND_SLOT_AURA: u32 = 5_091_132;
const ITEM_USE_STEALTH: u32 = 5_091_133;
// `game_spell.aura_interrupt` bit 15, vmangos AURA_INTERRUPT_ITEM_USE_CANCELS.
const BREAKS_ON_ITEM_USE: u32 = 1 << 15;
const DISPEL_STEALTH: u32 = 5;
// vmangos SharedDefines.h MECHANIC_BANDAGE.
const MECHANIC_BANDAGE: u8 = 16;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_soulstone_used_on_a_friendly_player_places_the_aura_on_that_player() {
    let mut shard = Standalone::start("item-use-friendly-target");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"SOULSTONE\"", &credentials, &credentials],
    );
    let account = shard.query_rows("SELECT id FROM game_account WHERE username = 'SOULSTONE'")[0]
        ["id"]
        .clone();
    let warlock = create_warlock(&shard, &account, "Warlock");
    let ally = create_character(&shard, &account, "Ally", "1");
    shard.assert_call("debug_spawn_player_entity", &[&ally.to_string()]);

    let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    connection.call("native_world_open", json!([42])).unwrap();
    connection
        .call("debug_native_enter_world", json!([warlock]))
        .unwrap();
    soulstone_item(&shard, warlock);
    connection.drain_packets();
    let slot: u8 = shard.query_rows(&format!(
        "SELECT slot FROM game_item_instance WHERE owner_guid = {warlock} AND entry = {HEARTHSTONE}"
    ))[0]["slot"]
        .parse()
        .unwrap();
    let mut frame = Vec::new();
    CMSG_USE_ITEM {
        bag_index: 255,
        bag_slot: slot,
        spell_index: 0,
        targets: SpellCastTargets {
            target_flags: SpellCastTargets_SpellCastTargetFlags::new_unit(
                SpellCastTargets_SpellCastTargetFlags_Unit {
                    unit_target: Guid::new(ally),
                },
            ),
        },
    }
    .write_unencrypted_client(&mut Cursor::new(&mut frame))
    .unwrap();
    // A client frame is a two-byte size and a four-byte opcode before the body.
    // The same ally is inadmissible while this item requires a living quest creature.
    shard.assert_load_rows(
        "items",
        "game_item_required_target",
        "insert",
        &spacetimedb::sats::bsatn::to_vec(&vec![(1u32, HEARTHSTONE, 51008u32, false)]).unwrap(),
    );
    let refused = connection
        .call("native_world_receive", json!([0x0abu32, &frame[6..]]))
        .unwrap();
    let mut failure = SOULSTONE_AURA.to_le_bytes().to_vec();
    failure.extend([2, 0x0a]);
    assert!(refused.packets().iter().any(|p| p.opcode == Some(0x112)));
    assert!(refused
        .packets()
        .iter()
        .any(|p| p.opcode == Some(0x130) && p.body == failure));
    assert!(!has_aura(&shard, ally));
    shard.assert_load_rows(
        "items",
        "game_item_required_target",
        "clear",
        &0u32.to_le_bytes(),
    );
    connection
        .call("native_world_receive", json!([0x0abu32, &frame[6..]]))
        .unwrap();

    assert!(
        has_aura(&shard, ally),
        "the targeted ally holds the Soulstone"
    );
    assert!(!has_aura(&shard, warlock), "the Warlock does not");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_helpful_item_spell_on_an_ally_immune_to_its_mechanic_is_refused_and_keeps_the_item() {
    let mut shard = Standalone::start("item-use-immune-ally");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"IMMUNE\"", &credentials, &credentials],
    );
    let account =
        shard.query_rows("SELECT id FROM game_account WHERE username = 'IMMUNE'")[0]["id"].clone();
    let warlock = create_warlock(&shard, &account, "Healer");
    let ally = create_character(&shard, &account, "Patient", "1");
    shard.assert_call("debug_spawn_player_entity", &[&ally.to_string()]);

    let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    connection.call("native_world_open", json!([42])).unwrap();
    connection
        .call("debug_native_enter_world", json!([warlock]))
        .unwrap();
    soulstone_item(&shard, warlock);
    shard.assert_call(
        "debug_grant_item",
        &[&warlock.to_string(), &HEARTHSTONE.to_string(), "1"],
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell SET mechanic = {MECHANIC_BANDAGE} WHERE spell_id = {SOULSTONE_AURA}"
    ));
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &RECENTLY_BANDAGED_FIXTURE),
            ("name", &"Recently Bandaged fixture"),
            ("duration_ms", &60_000),
            ("is_negative", &true),
            ("spell_level", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(RECENTLY_BANDAGED_FIXTURE, 0)),
            ("spell_id", &RECENTLY_BANDAGED_FIXTURE),
            ("kind", &A_IMMUNITY),
            ("target", &T_SELF),
            ("p_0", &i32::from(MECHANIC_BANDAGE)),
            ("p_0_kind", &P_MECHANIC),
        ],
    );
    shard.assert_call(
        "debug_force_cast",
        &[&ally.to_string(), &RECENTLY_BANDAGED_FIXTURE.to_string()],
    );
    let slot: u8 = shard.query_rows(&format!(
        "SELECT slot FROM game_item_instance WHERE owner_guid = {warlock} AND entry = {HEARTHSTONE} LIMIT 1"
    ))[0]["slot"]
        .parse()
        .unwrap();
    let use_on_ally = |connection: &mut lyracore_test_support::ReducerConnection| {
        let mut frame = Vec::new();
        CMSG_USE_ITEM {
            bag_index: 255,
            bag_slot: slot,
            spell_index: 0,
            targets: SpellCastTargets {
                target_flags: SpellCastTargets_SpellCastTargetFlags::new_unit(
                    SpellCastTargets_SpellCastTargetFlags_Unit {
                        unit_target: Guid::new(ally),
                    },
                ),
            },
        }
        .write_unencrypted_client(&mut Cursor::new(&mut frame))
        .unwrap();
        connection.call("native_world_receive", json!([0x0abu32, &frame[6..]]))
    };
    let held = |shard: &Standalone| {
        shard
            .query_rows(&format!(
                "SELECT stack_count FROM game_item_instance WHERE owner_guid = {warlock} AND entry = {HEARTHSTONE}"
            ))
            .iter()
            .map(|row| row["stack_count"].parse::<u32>().unwrap())
            .sum::<u32>()
    };

    let before = held(&shard);
    let refused = use_on_ally(&mut connection).expect_err("the cast is refused");
    let replies: Vec<(u16, Vec<u8>)> =
        serde_json::from_str(refused.strip_prefix("native_reply:").unwrap()).unwrap();
    assert!(matches!(replies.as_slice(), [(0x112, _)]), "{refused}");
    assert_eq!(
        held(&shard),
        before,
        "vmangos Spell::CheckCast refuses the helpful spell, so the item is kept"
    );
    assert!(!has_aura(&shard, ally));

    // The same refusal must reach the client when binding commits the request.
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET bonding = 3 WHERE entry = {HEARTHSTONE}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_instance SET soulbound = false WHERE owner_guid = {warlock} AND slot = {slot}"
    ));
    connection.drain_packets();
    use_on_ally(&mut connection).unwrap();
    let delivered = connection
        .drain_packets()
        .into_iter()
        .filter(|packet| packet.opcode == Some(0x112))
        .map(|packet| (0x112, packet.body))
        .collect::<Vec<_>>();
    assert_eq!(delivered, replies);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT soulbound FROM game_item_instance WHERE owner_guid = {warlock} AND slot = {slot}"
        ))[0]["soulbound"],
        "true"
    );
    assert_eq!(held(&shard), before);
    assert!(!has_aura(&shard, ally));

    shard.assert_sql(&format!(
        "DELETE FROM game_aura WHERE spell_id = {RECENTLY_BANDAGED_FIXTURE}"
    ));
    use_on_ally(&mut connection).unwrap();
    assert_eq!(
        held(&shard),
        before - 1,
        "without the immunity the item is used up"
    );
    assert!(has_aura(&shard, ally));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refused_first_slot_still_ends_item_use_auras_and_runs_the_later_slot() {
    let mut shard = Standalone::start("item-use-refused-first-slot");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"SLOTS\"", &credentials, &credentials],
    );
    let account =
        shard.query_rows("SELECT id FROM game_account WHERE username = 'SLOTS'")[0]["id"].clone();
    let warlock = create_warlock(&shard, &account, "Slotter");
    let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    connection.call("native_world_open", json!([42])).unwrap();
    connection
        .call("debug_native_enter_world", json!([warlock]))
        .unwrap();
    // Slot one costs more mana than any level 1 Warlock has; slot two applies an Aura.
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &COSTLY_FIRST_SLOT),
            ("name", &"Unaffordable first slot"),
            ("power_type", &0),
            ("cost", &99_999),
            ("spell_level", &1),
        ],
    );
    for (spell, kind, aura_interrupt, dispel_type) in [
        (SECOND_SLOT_AURA, A_MOD_STAT, 0, 0),
        (
            ITEM_USE_STEALTH,
            A_STEALTH,
            BREAKS_ON_ITEM_USE,
            DISPEL_STEALTH,
        ),
    ] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &"Item use fixture aura"),
                ("duration_ms", &600_000),
                ("spell_level", &1),
                ("aura_interrupt", &aura_interrupt),
                ("dispel_type", &dispel_type),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell, 0)),
                ("spell_id", &spell),
                ("kind", &kind),
                ("target", &T_SELF),
            ],
        );
    }
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET spellid_1 = {COSTLY_FIRST_SLOT}, spelltrigger_1 = 0, \
         spellcharges_1 = -1, spellid_2 = {SECOND_SLOT_AURA}, spelltrigger_2 = 0, \
         spellcharges_2 = -1 WHERE entry = {HEARTHSTONE}"
    ));
    shard.assert_call(
        "debug_grant_item",
        &[&warlock.to_string(), &HEARTHSTONE.to_string(), "1"],
    );
    shard.assert_call(
        "debug_force_cast",
        &[&warlock.to_string(), &ITEM_USE_STEALTH.to_string()],
    );
    let aura = |spell: u32| {
        shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {warlock} AND spell_id = {spell}"
            ))
            .len()
    };
    assert_eq!(aura(ITEM_USE_STEALTH), 1, "the fixture stealth must land");
    let slot: u8 = shard.query_rows(&format!(
        "SELECT slot FROM game_item_instance WHERE owner_guid = {warlock} AND entry = {HEARTHSTONE} LIMIT 1"
    ))[0]["slot"]
        .parse()
        .unwrap();

    // CMSG_USE_ITEM in the backpack, spell index zero and an empty target mask.
    connection
        .call(
            "native_world_receive",
            json!([0x0abu32, [255, slot, 0, 0, 0]]),
        )
        .unwrap();

    assert_eq!(aura(ITEM_USE_STEALTH), 0, "the refused use still ended it");
    assert_eq!(aura(SECOND_SLOT_AURA), 1, "the second slot still cast");
}

fn create_warlock(shard: &Standalone, account: &str, name: &str) -> u64 {
    // The seed supplies only the warrior start. Both humans enter at Northshire.
    const WARLOCK: u8 = 9;
    shard.insert_row(
        "game_start_position",
        &[
            ("race_class", &packed_race_class_id(start::RACE, WARLOCK)),
            ("race", &start::RACE),
            ("class", &WARLOCK),
            ("map_id", &start::MAP_ID),
            ("zone_id", &start::ZONE_ID),
            ("x", &start::X),
            ("y", &start::Y),
            ("z", &start::Z),
            ("orientation", &start::ORIENTATION),
            ("display_id", &49),
        ],
    );
    create_character(shard, account, name, &WARLOCK.to_string())
}

fn create_character(shard: &Standalone, account: &str, name: &str, class: &str) -> u64 {
    shard.assert_call(
        "create_character",
        &[
            account,
            &format!("\"{name}\""),
            "1",
            class,
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    shard.query_rows(&format!(
        "SELECT guid FROM game_character WHERE name = '{name}'"
    ))[0]["guid"]
        .parse()
        .unwrap()
}

fn soulstone_item(shard: &Standalone, owner: u64) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &SOULSTONE_AURA),
            ("name", &"Soulstone Resurrection"),
            ("range_yd", &30),
            ("duration_ms", &1800000),
            ("school_mask", &32),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SOULSTONE_AURA, 0)),
            ("spell_id", &SOULSTONE_AURA),
            ("kind", &A_SELF_RESURRECT),
            ("die_sides", &1),
            ("target", &T_TARGET_ALLY),
            ("p_0", &SOULSTONE_SELF_RES),
            ("p_0_kind", &P_SPELL_ID),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET spellid_1 = {SOULSTONE_AURA}, spelltrigger_1 = 0, \
         spellcharges_1 = -1 WHERE entry = {HEARTHSTONE}"
    ));
    shard.assert_call(
        "debug_grant_item",
        &[&owner.to_string(), &HEARTHSTONE.to_string(), "1"],
    );
}

fn has_aura(shard: &Standalone, target: u64) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = {target} AND spell_id = {SOULSTONE_AURA}"
        ))
        .is_empty()
}
